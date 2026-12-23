// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/lookup/impl/LookupUi.java
// - platform/lang-impl/src/com/intellij/codeInsight/lookup/impl/LookupCellRenderer.kt
// - platform/lang-impl/src/com/intellij/codeInsight/lookup/impl/LookupImpl.java
// - platform/platform-impl/src/com/intellij/util/ui/Advertiser.java
// - platform/lang-impl/src/com/intellij/lang/documentation/ide/impl/lookup.kt
// - platform/lang-impl/src/com/intellij/ui/popup/PopupPositionManager.java

//! The list of suggestions under the caret (`LookupUi`), and the documentation of the selected one
//! beside it. The editor keeps the focus; it says what the list shows and handles the keys.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    App, Bounds, Context, Edges, Entity, Font, FontWeight, Hsla, MouseButton, MouseDownEvent, Pixels, Point, Render, SharedString, Window,
    canvas, div, point, px, size,
};

use crate::documentation_pane::{self, Documentation, DocumentationPane, OpenLink, PaneScroll, PlacedPane};
use crate::highlight_hover_popup::Highlight;
use crate::list_popup::{ListEntry, ListItem, ListPopup, ListPopupEvent, PopupWindow};
use crate::popup_menu::ActionShortcuts;
use crate::popup_window::{self, PopupHost};
use crate::scrollbar::{self, Axis, ScrollRange, Scrollbar};
use crate::spinning_icon::SpinningIcon;
use crate::uniform_list::{ScrollStrategy, UniformListScrollHandle, uniform_list};
use crate::{ActionButton, ActiveTheme, FontMetrics, Insets};

/// `LookupPresentation`'s `maxVisibleItemsCount` (`UISettings.maxLookupListHeight`).
const MAX_VISIBLE_ITEMS: usize = 11;
/// `UISettings.maxLookupWidth`.
const MAX_LOOKUP_WIDTH: f32 = 500.;
/// `LookupCellRenderer.lookupTextWidth` before any item.
const LEAST_TEXT_WIDTH: f32 = 50.;
/// `nameComponent.iconTextGap`.
const ICON_TEXT_GAP: f32 = 4.;
/// `nameComponent.ipad.left`, without icons and with (`getIconInsets`).
const IPAD: f32 = 1.;
const ICON_IPAD: f32 = 6.;
/// The empty border right of the tail and of the type, and the one that `SimpleColoredComponent` has around
/// its text.
const LABEL_BORDER: f32 = 10.;
const TEXT_BORDER: f32 = 1.;
/// `calcSpacing` of the tail and of the type.
const LABEL_SPACING: f32 = LABEL_BORDER + 2. * TEXT_BORDER;
const ICON: f32 = 16.;
/// `ActionToolbar.NAVBAR_MINIMUM_BUTTON_SIZE`.
const BUTTON: f32 = 20.;
const ELLIPSIS: &str = "\u{2026}";
/// `DocumentationHtmlUtil.lookupDocPopupWidth` and `lookupDocPopupMinHeight`.
const DOCUMENTATION_WIDTH: f32 = 450.;
const DOCUMENTATION_MIN_HEIGHT: f32 = 300.;
/// `PositionAdjuster.DEFAULT_GAP`.
const POPUP_GAP: f32 = 5.;

/// `CodeInsightBundle`'s and `ActionsBundle`'s texts.
const NEXT_TIP: &str = "Next Tip";
const SORT_BY_NAME: &str = "Sort by Name";
const SETTINGS: &str = "Code Completion Settings";

/// A row (`LookupElementPresentation`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LookupItem {
    pub text: SharedString,
    pub bold: bool,
    pub strikeout: bool,
    /// The characters of the text that match what is typed.
    pub matched: Vec<Range<usize>>,
    pub tail: SharedString,
    pub type_text: SharedString,
    pub icon: Option<SharedString>,
}

/// What the user does in the popup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LookupEvent {
    /// A click selects a row.
    Selected(usize),
    /// A double click chooses it.
    Chosen(usize),
    SortByName(bool),
    /// "Quick Documentation" of the menu.
    Document,
    /// "Code Completion Settings" of the menu.
    Settings,
}

pub type OnLookupEvent = Rc<dyn Fn(LookupEvent, &mut App)>;

/// What it shows.
#[derive(Clone, Default)]
pub struct LookupContents {
    pub items: Rc<Vec<LookupItem>>,
    pub selected: usize,
    /// Whether the keys that end a word choose the selected one (`LookupFocusDegree.FOCUSED`).
    pub focused: bool,
    pub by_name: bool,
    /// Whether documentation shows by itself (`AUTO_POPUP_JAVADOC_INFO`), so that the menu has no item for it.
    pub documents: bool,
    /// More may come.
    pub calculating: bool,
    /// These are other texts for a place of a template (`InteractiveTemplateStateProcessor.runLookup`), not suggestions.
    pub is_choice: bool,
}

/// The line that the list is for: where the text that is being completed starts, at the line's bottom,
/// in the window, and the line's height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Anchor {
    pub at: Point<Pixels>,
    pub line_height: Pixels,
}

/// The fonts, metrics and insets of the list.
struct Style {
    font: Font,
    bold: Font,
    size: Pixels,
    metrics: FontMetrics,
    /// `selectionInnerInsets`, `bodyInsets` and `bodyInsetsWithAdvertiser`.
    inner: Edges<f32>,
    body: Edges<f32>,
    list: Edges<f32>,
    advertiser: Edges<f32>,
    advertiser_font: Font,
    advertiser_font_size: Pixels,
}

impl Style {
    fn new(font: Font, size: Pixels, cx: &App) -> Self {
        let theme = cx.theme();
        let insets =
            |key: &str, top, left, bottom, right| theme.insets(key, Insets { top, left, bottom, right }).map(|side| f32::from(*side));
        Self {
            bold: Font { weight: FontWeight::BOLD, ..font.clone() },
            metrics: FontMetrics::new(&font.family, size, font.weight, cx),
            font,
            size,
            inner: insets("CompletionPopup.selectionInnerInsets", 2, 2, 2, 2),
            body: insets("CompletionPopup.Body.insets", 4, 4, 4, 4),
            list: insets("CompletionPopup.BodyWithAdvertiser.insets", 4, 4, 3, 4),
            advertiser: insets("CompletionPopup.Advertiser.borderInsets", 4, 12, 3, 8),
            advertiser_font: crate::fonts::ui_font(&theme.ui_font_family),
            // `CompletionPopup.Advertiser.fontSizeOffset`, else `Popup.Advertiser`'s.
            advertiser_font_size: crate::fonts::relative_size(
                theme.ui_font_size,
                theme.int("CompletionPopup.Advertiser.fontSizeOffset", theme.int("Popup.Advertiser.fontSizeOffset", -2)),
            ),
        }
    }

    /// The renderer's border (`selectionInsets`), left and right.
    fn left(&self) -> f32 {
        self.inner.left + self.body.left
    }

    fn right(&self) -> f32 {
        self.inner.right + self.body.right
    }

    fn row_height(&self, cx: &App) -> f32 {
        let text = self.metrics.height as f32 + self.inner.top + self.inner.bottom;
        let icon = ICON + self.inner.top + self.inner.bottom;
        text.max(icon).max(f32::from(crate::current_theme::list::row_height(cx.theme())))
    }

    fn width(&self, text: &str, bold: bool, window: &Window) -> f32 {
        let font = if bold { &self.bold } else { &self.font };
        f32::from(crate::text_metrics::java_string_width(text, font, self.size, window))
    }

    /// `calculateWidth`, with the borders of the labels.
    fn item_width(&self, item: &LookupItem, window: &Window) -> f32 {
        let mut width = self.left() + self.right() + self.width(&item.text, item.bold, window) + self.width(&item.tail, false, window);
        if !item.type_text.is_empty() {
            width += self.width("W", false, window) + self.width(&item.type_text, false, window);
        }
        width + self.width("W", true, window) + 2. * LABEL_SPACING
    }

    /// `trimLabelText`.
    fn trimmed(&self, text: &str, most: f32, bold: bool, window: &Window) -> String {
        if self.width(text, bold, window) <= most {
            return text.to_owned();
        }
        if self.width(ELLIPSIS, bold, window) > most {
            return String::new();
        }
        let ends: Vec<usize> = text.char_indices().map(|(index, _)| index).collect();
        let fits = ends.partition_point(|end| self.width(&format!("{}{ELLIPSIS}", &text[..*end]), bold, window) <= most);
        format!("{}{ELLIPSIS}", &text[..fits.checked_sub(1).map_or(0, |last| ends[last])])
    }
}

struct LookupView {
    contents: LookupContents,
    style: Style,
    /// The bottom panel's preferred width.
    panel_width: f32,
    /// The widest item seen (`lookupTextWidth`), and whether any had an icon (`emptyIcon`).
    text_width: f32,
    has_icons: bool,
    scroll: UniformListScrollHandle,
    scrollbar: Entity<Scrollbar>,
    range: Rc<Cell<ScrollRange>>,
    spinner: Entity<SpinningIcon>,
    advertisement: SharedString,
    menu: Option<(Entity<ListPopup>, PopupWindow)>,
    on_event: OnLookupEvent,
    /// Makes the window follow the size.
    on_wider: Rc<dyn Fn(&mut App)>,
}

/// The list while it shows.
pub struct Lookup {
    view: Entity<LookupView>,
    host: Rc<PopupHost>,
    place: Rc<Place>,
    documentation: RefCell<Option<(PopupHost, f32)>>,
}

/// Where the list goes (`LookupUi.calculatePosition`).
struct Place {
    anchor: Cell<Anchor>,
    /// The owner's place on the screen, and what of the screen can be used.
    owner: Cell<Point<Pixels>>,
    screen: Option<Bounds<Pixels>>,
    /// `myPositionedAbove`: it stays above.
    above: Cell<bool>,
}

impl Place {
    /// Its bounds with a content of this size.
    fn bounds(&self, content: gpui::Size<f32>, text_indent: f32, cx: &App) -> Bounds<Pixels> {
        let border = popup_window::border_inset(popup_window::default_content_border(cx));
        let mut size = size(content.width + 2. * border, content.height + 2. * border);
        let Anchor { at, line_height } = self.anchor.get();
        let mut origin = self.owner.get() + at - point(px(text_indent), px(0.));
        let line_top = origin.y - line_height;
        let Some(screen) = self.screen else { return Bounds::new(origin - point(px(border), px(0.)), size.map(px)) };
        let (above, below) = ((line_top - screen.top()).max(px(0.)), (screen.bottom() - origin.y).max(px(0.)));
        if origin.y + px(size.height) > screen.bottom() && above > below {
            self.above.set(true);
        }
        if self.above.get() {
            size.height = size.height.min(f32::from(above));
            origin.y = line_top - px(size.height);
        } else {
            size.height = size.height.min(f32::from(below));
        }
        origin.x = origin.x.min(screen.right() - px(size.width)).max(screen.left());
        Bounds::new(origin - point(px(border), px(0.)), size.map(px))
    }
}

impl Lookup {
    /// Shows it under `anchor` in `parent`, with the editor's font.
    pub fn open(
        contents: LookupContents,
        anchor: Anchor,
        font: Font,
        font_size: Pixels,
        on_event: OnLookupEvent,
        parent: &Window,
        cx: &mut App,
    ) -> Self {
        let place = Rc::new(Place {
            anchor: Cell::new(anchor),
            owner: Cell::new(parent.bounds().origin),
            screen: parent.display(cx).map(|display| display.visible_bounds()),
            above: Cell::new(false),
        });
        let shortcut = |id: &str, cx: &App| ActionShortcuts::text(id, cx).unwrap_or_default();
        // `completion.ad.press.0.to.insert.1.to.replace`; `Advertiser.Item` ends with two spaces.
        let keys = (shortcut("EditorChooseLookupItem", cx), shortcut("EditorChooseLookupItemReplace", cx));
        let advertisement = match contents.is_choice {
            // `popup.advertisement.press.or.to.replace`.
            true => format!("Press {} or {} to replace  ", keys.0, keys.1),
            false => format!("Press {} to insert, {} to replace  ", keys.0, keys.1),
        };
        let host: Rc<RefCell<Option<Rc<PopupHost>>>> = Rc::default();
        let view = cx.new(|cx: &mut Context<LookupView>| {
            let scroll = UniformListScrollHandle::new();
            let scrollbar = scrollbar::for_handle(&scroll.0.borrow().base_handle.clone(), cx);
            let range = scrollbar.read(cx).range();
            let (this, host, place) = (cx.weak_entity(), host.clone(), place.clone());
            let on_wider = Rc::new(move |cx: &mut App| {
                let Some((view, host)) = this.upgrade().zip(host.borrow().clone()) else { return };
                let bounds = view.read(cx).bounds(&place, cx);
                host.place(bounds, cx);
            });
            cx.on_release(|this: &mut LookupView, cx| this.close_menu(cx)).detach();
            LookupView {
                contents: LookupContents::default(),
                style: Style::new(font, font_size, cx),
                panel_width: 0.,
                text_width: LEAST_TEXT_WIDTH,
                has_icons: false,
                scroll,
                scrollbar,
                range,
                spinner: cx.new(|_| SpinningIcon::default()),
                advertisement: advertisement.into(),
                menu: None,
                on_event,
                on_wider,
            }
        });
        view.update(cx, |view, cx| view.set_contents(contents, true, parent, cx));
        let bounds = view.read(cx).bounds(&place, cx);
        let shown = Rc::new(PopupHost::open(view.clone(), bounds, cx));
        *host.borrow_mut() = Some(shown.clone());
        Self { view, host: shown, place, documentation: RefCell::default() }
    }

    /// Shows other contents. `from_top` scrolls the selected item to the top, with one above it
    /// (`ensureSelectionVisible`).
    pub fn update(&self, contents: LookupContents, from_top: bool, anchor: Anchor, parent: &Window, cx: &mut App) {
        self.place.anchor.set(anchor);
        self.place.owner.set(parent.bounds().origin);
        self.view.update(cx, |view, cx| view.set_contents(contents, from_top, parent, cx));
        let bounds = self.view.read(cx).bounds(&self.place, cx);
        self.host.place(bounds, cx);
        self.place_documentation(cx);
    }

    /// Selects an item.
    pub fn select(&self, index: usize, cx: &mut App) {
        self.view.update(cx, |view, cx| {
            (view.contents.selected, view.contents.focused) = (index, true);
            view.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            cx.notify();
        });
    }

    /// How many items a page has (`LookupActionHandler.PageDownHandler`).
    pub fn page(&self, cx: &App) -> usize {
        self.view.read(cx).contents.items.len().clamp(1, MAX_VISIBLE_ITEMS)
    }

    /// Whether it is over its line.
    pub fn is_above(&self) -> bool {
        self.place.above.get()
    }

    /// Where it is on the screen.
    pub fn bounds(&self) -> Bounds<Pixels> {
        self.host.bounds()
    }

    /// Gives a key to its menu, if that shows; whether it took it.
    pub fn key(&self, keystroke: &gpui::Keystroke, cx: &mut App) -> bool {
        let list = self.view.read(cx).menu.as_ref().map(|(list, _)| list.clone());
        let (Some(list), Some(window)) = (list, self.host.window()) else { return false };
        window.update(cx, |_, window, cx| list.update(cx, |list, cx| list.key(keystroke, window, cx))).unwrap_or(false)
    }

    /// Shows documentation beside the list, or none.
    pub fn show_documentation(&self, documentation: Option<(&Documentation, Highlight)>, parent: &Window, cx: &mut App) {
        let shown = self.documentation.borrow_mut().take();
        if let Some((documentation, highlight)) = documentation.filter(|(documentation, _)| !documentation.is_empty()) {
            let background = documentation_pane::background(cx);
            let pane = DocumentationPane::new(documentation, background, &|language, code| highlight(language, code, cx), parent, cx);
            let pane = pane.place(DOCUMENTATION_WIDTH, parent, cx);
            let height = pane.height;
            let view = cx.new(|cx| BesideLookup { pane, scroll: PaneScroll::new(cx) });
            let host = PopupHost::open(view, self.documentation_bounds(height, cx), cx);
            *self.documentation.borrow_mut() = Some((host, height));
        }
        // The new one shows before the old one goes.
        if let Some((host, _)) = shown {
            host.close(cx);
        }
    }

    pub fn shows_documentation(&self) -> bool {
        self.documentation.borrow().is_some()
    }

    fn place_documentation(&self, cx: &mut App) {
        if let Some((host, height)) = &*self.documentation.borrow() {
            host.place(self.documentation_bounds(*height, cx), cx);
        }
    }

    /// `LookupPopupBoundsHandler.popupBounds`: right of the list, or left where there is no room.
    fn documentation_bounds(&self, height: f32, cx: &App) -> Bounds<Pixels> {
        let list = self.host.bounds();
        let border = 2. * popup_window::border_inset(popup_window::default_content_border(cx));
        let height = px(height + border).min(px(DOCUMENTATION_MIN_HEIGHT).max(list.size.height));
        let size = size(px(DOCUMENTATION_WIDTH + border), height);
        let right = list.right() + px(POPUP_GAP);
        let left = list.left() - px(POPUP_GAP) - size.width;
        let fits_right = self.place.screen.is_none_or(|screen| right + size.width <= screen.right());
        let x = match self.place.screen {
            Some(screen) if !fits_right && list.left() - screen.left() > screen.right() - list.right() => left.max(screen.left()),
            _ => right,
        };
        let mut y = if self.place.above.get() { list.bottom() - height } else { list.top() };
        if let Some(screen) = self.place.screen {
            y = y.min(screen.bottom() - height).max(screen.top());
        }
        Bounds::new(point(x, y), size)
    }

    pub fn close(self, cx: &mut App) {
        self.view.update(cx, |view, cx| view.close_menu(cx));
        if let Some((host, _)) = self.documentation.into_inner() {
            host.close(cx);
        }
        self.host.close(cx);
    }
}

impl LookupView {
    fn set_contents(&mut self, contents: LookupContents, from_top: bool, window: &Window, cx: &mut Context<Self>) {
        self.has_icons |= contents.items.iter().any(|item| item.icon.is_some());
        let selected = contents.selected;
        self.contents = contents;
        let top = if from_top {
            let top = selected.saturating_sub(1);
            self.scroll.scroll_to_item(top, ScrollStrategy::Top);
            top
        } else {
            self.scroll.scroll_to_item(selected, ScrollStrategy::Nearest);
            selected.saturating_sub(MAX_VISIBLE_ITEMS - 1)
        };
        self.panel_width = self.preferred_panel_width(window);
        let end = (top + MAX_VISIBLE_ITEMS).min(self.contents.items.len());
        self.widen(top..end, window);
        cx.notify();
    }

    /// `updateLookupWidthFromVisibleItems`; whether it is wider now.
    fn widen(&mut self, shown: Range<usize>, window: &Window) -> bool {
        let start = shown.end.saturating_sub(MAX_VISIBLE_ITEMS).min(shown.start);
        let widest = self.contents.items[start..shown.end].iter().map(|item| self.style.item_width(item, window)).fold(0., f32::max);
        let wider = widest > self.text_width;
        self.text_width = self.text_width.max(widest);
        wider
    }

    fn icon_width(&self) -> f32 {
        if self.has_icons { ICON } else { 0. }
    }

    fn ipad(&self) -> f32 {
        if self.has_icons { ICON_IPAD } else { IPAD }
    }

    /// `getTextIndent`: how far the texts are from the left.
    fn text_indent(&self) -> f32 {
        self.style.left() + self.ipad() + self.icon_width() + ICON_TEXT_GAP
    }

    fn visible_rows(&self) -> usize {
        self.contents.items.len().min(MAX_VISIBLE_ITEMS)
    }

    /// `LookupBottomLayout.preferredLayoutSize`: the text, the hidden "Next Tip", the light bulb's
    /// button and the menu's.
    fn preferred_panel_width(&self, window: &Window) -> f32 {
        let (font, size, insets) = (&self.style.advertiser_font, self.style.advertiser_font_size, &self.style.advertiser);
        let width = |text: &str| f32::from(crate::text_metrics::java_string_width(text, font, size, window));
        width(&self.advertisement) + width(NEXT_TIP) + 2. * BUTTON + insets.left + insets.right
    }

    /// `LookupLayeredPane.preferredLayoutSize`.
    fn bounds(&self, place: &Place, cx: &App) -> Bounds<Pixels> {
        let style = &self.style;
        let scrollbar = if self.contents.items.len() > MAX_VISIBLE_ITEMS { f32::from(scrollbar::THICKNESS) } else { 0. };
        let list = (scrollbar + self.text_width + self.text_indent()).min(MAX_LOOKUP_WIDTH);
        let width = list.max(self.panel_width);
        // `JBViewport.getPreferredScrollableViewportSize`: half a row more to show that there are others.
        let row = style.row_height(cx);
        let half = if self.contents.items.len() > MAX_VISIBLE_ITEMS { (row / 2.).floor() } else { 0. };
        let rows = self.visible_rows() as f32 * row + half + style.list.top + style.list.bottom;
        place.bounds(size(width.ceil(), rows + self.panel_height()), self.text_indent(), cx)
    }

    fn panel_height(&self) -> f32 {
        BUTTON + self.style.advertiser.top + self.style.advertiser.bottom
    }

    fn close_menu(&mut self, cx: &mut App) {
        if let Some((list, _)) = self.menu.take() {
            list.update(cx, |_, cx| cx.emit(ListPopupEvent::Dismissed));
        }
    }

    /// `MenuAction`'s popup, under its button.
    fn show_menu(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let sort = ListItem::new("ChangeSortingAction", SORT_BY_NAME);
        let definition = ListItem::new("QuickImplementations", "Quick Definition");
        let definition = ListItem { shortcut: ActionShortcuts::text("QuickImplementations", cx), ..definition };
        let documentation = ListItem::new("QuickJavaDoc", "Quick Documentation");
        let documentation = ListItem { shortcut: ActionShortcuts::text("QuickJavaDoc", cx), ..documentation };
        let mut entries = vec![
            ListEntry::Item(sort.toggle(self.contents.by_name)),
            ListEntry::Item(definition.unported()),
            ListEntry::Separator,
            ListEntry::Item(ListItem::new("settings", SETTINGS).icon(crate::icons::general::SETTINGS)),
        ];
        if !self.contents.documents {
            entries.insert(1, ListEntry::Item(documentation));
        }
        let list = cx.new(|cx| ListPopup::new(None, entries, cx));
        let this = cx.weak_entity();
        let on_close = move |chosen: Option<SharedString>, cx: &mut App| {
            let update = this.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
                let event = match chosen.as_deref()? {
                    "ChangeSortingAction" => LookupEvent::SortByName(!this.contents.by_name),
                    "QuickJavaDoc" => LookupEvent::Document,
                    "settings" => LookupEvent::Settings,
                    _ => return None,
                };
                Some((this.on_event.clone(), event))
            });
            if let Ok(Some((on_event, event))) = update {
                on_event(event, cx);
            }
        };
        let shown = PopupWindow::open_unfocused(list.clone(), window.bounds().origin + at, window, on_close, cx);
        self.menu = Some((list, shown));
    }

    /// `getListCellRendererComponent`.
    fn render_row(&self, index: usize, width: f32, window: &Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let (theme, style, item) = (cx.theme(), &self.style, &self.contents.items[index]);
        // Without the focus the selected row is drawn as the others, but for its background.
        let is_current = index == self.contents.selected;
        let selected = is_current && self.contents.focused;
        let height = style.row_height(cx);
        let foreground = theme.color_chain(&["CompletionPopup.foreground", "Label.foreground"], 0xBBBBBB);
        let matching = theme.color_chain(&["CompletionPopup.matchForeground", "Link.activeForeground"], 0x589DF6);
        // `UIUtil.getContextHelpForeground`.
        let grayed = theme.color_or("Label.infoForeground", if theme.is_dark() { 0x919191 } else { 0x808080 });
        let mut allowed = width - (self.ipad() + self.icon_width() + ICON_TEXT_GAP) - 2. * LABEL_SPACING;
        let trim = |text: &str, allowed: f32, bold: bool| {
            if selected { text.to_owned() } else { style.trimmed(text, allowed, bold, window) }
        };
        let name = trim(&item.text, allowed, item.bold);
        let name_width = style.width(&name, item.bold, window);
        allowed -= name_width;
        let type_text = match item.type_text.as_ref() {
            "" => String::new(),
            text if selected || allowed > 0. => trim(&format!(" {text}"), allowed, false),
            _ => String::new(),
        };
        let type_width = style.width(&type_text, false, window);
        allowed -= type_width;
        let tail = if selected || allowed >= 0. { trim(&item.tail, allowed, false) } else { String::new() };
        let tail_width = style.width(&tail, false, window);

        let baseline =
            style.metrics.colored_component_baseline((height - style.inner.top - style.inner.bottom) as i32) + style.inner.top as i32;
        let (top, line_height) = style.metrics.whole_line(baseline);
        let label = |text: String, x: f32, font: &Font, color: Hsla| {
            div()
                .absolute()
                .left(px(x))
                .top(top)
                .line_height(line_height)
                .whitespace_nowrap()
                .font(font.clone())
                .text_size(style.size)
                .text_color(color)
                .child(text)
        };
        let font = if item.bold { &style.bold } else { &style.font };
        let name_x = self.text_indent();
        let mut names = Vec::new();
        // `SpeedSearchUtil.appendColoredFragments`.
        let mut x = name_x;
        let mut add = |text: String, color: Hsla| {
            let width = crate::text_metrics::java_text_width(&text, font, style.size, window);
            names.push(label(text, x, font, color));
            x += width;
        };
        let characters: Vec<char> = name.chars().collect();
        let mut from = 0;
        for range in &item.matched {
            let (start, end) = (range.start.min(characters.len()), range.end.min(characters.len()));
            for (part, color) in [(from..start, foreground), (start..end, matching)] {
                if part.start < part.end {
                    add(characters[part].iter().collect(), color);
                }
            }
            from = end.max(from);
        }
        if from < characters.len() {
            add(characters[from..].iter().collect(), foreground);
        }
        let strikeout = item.strikeout.then(|| {
            let (offset, thickness) = style.metrics.strikeout(&style.font.family, style.size, window.scale_factor());
            let line = |x: f32, width: f32, color: Hsla| {
                div().absolute().left(px(x)).top(px(baseline as f32 - offset)).w(px(width)).h(px(thickness)).bg(color)
            };
            [line(name_x, name_width, foreground), line(name_x + name_width + TEXT_BORDER, tail_width, grayed)]
        });
        // `SimpleColoredComponent.computePreferredSize`, unlike what the texts are trimmed by.
        let preferred = |text: &str, font: &Font| crate::text_metrics::java_text_width(text, font, style.size, window).ceil();
        let (type_width, name_width) = (preferred(&type_text, &style.font), preferred(&name, font));
        let tail_x = name_x + name_width + TEXT_BORDER;
        // A selected row too wide for the list has its parts one after the other (`BoxLayout`).
        let overflows = selected && name_x - style.left() + name_width + tail_width + type_width + 2. * LABEL_SPACING > width;
        let type_x = if overflows {
            tail_x + preferred(&tail, &style.font) + LABEL_SPACING
        } else {
            width - style.right() - LABEL_BORDER - TEXT_BORDER - type_width
        };
        let selection = is_current.then(|| {
            let color = match (selected, theme.is_dark()) {
                (true, dark) => theme.color_or("CompletionPopup.selectionBackground", if dark { 0x113A5C } else { 0xC5DFFC }),
                (false, dark) => theme.color_or("CompletionPopup.selectionInactiveBackground", if dark { 0x515457 } else { 0xE0E0E0 }),
            };
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(style.body.left))
                .right(px(style.body.right))
                .rounded(crate::current_theme::radius(theme.int("Popup.Selection.arc", 8)))
                .bg(color)
        });
        let icon = item.icon.clone().map(|path| {
            let place =
                |element: gpui::Div| element.absolute().left(px(style.left() + self.ipad())).top(px(((height - ICON) / 2.).floor()));
            place(div()).size(px(ICON)).child(crate::icon(path))
        });
        div()
            .id(index)
            .relative()
            .w_full()
            .h(px(height))
            .overflow_hidden()
            .children(selection)
            .children(icon)
            .children(names)
            .child(label(tail, tail_x, &style.font, grayed))
            .child(label(type_text, type_x, &style.font, grayed))
            .children(strikeout.into_iter().flatten())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let event = if event.click_count == 2 { LookupEvent::Chosen(index) } else { LookupEvent::Selected(index) };
                    (this.on_event.clone())(event, cx);
                }),
            )
    }

    fn render_panel(&self, cx: &mut Context<Self>) -> gpui::Div {
        let (theme, style) = (cx.theme(), &self.style);
        let foreground = theme.color_chain(
            &["CompletionPopup.Advertiser.foreground", "Popup.Advertiser.foreground"],
            if theme.is_dark() { 0x808080 } else { 0x7F7F7F },
        );
        let background = theme.color_chain(
            &["CompletionPopup.Advertiser.background", "Popup.Advertiser.background"],
            if theme.is_dark() { 0x3C3F41 } else { 0xF2F2F2 },
        );
        let metrics = FontMetrics::new(&theme.ui_font_family, style.advertiser_font_size, FontWeight::NORMAL, cx);
        // Each is centered in whole pixels in what holds it: the label in its line, that in the panel.
        let top = style.advertiser.top + ((BUTTON - metrics.height as f32) / 2.).floor();
        let text = div()
            .absolute()
            .left(px(style.advertiser.left))
            .top(px(top) + metrics.top_for_baseline(metrics.ascent))
            .line_height(metrics.line_height())
            .whitespace_nowrap()
            .font(style.advertiser_font.clone())
            .text_size(style.advertiser_font_size)
            .text_color(foreground)
            .child(self.advertisement.clone());
        let this = cx.weak_entity();
        let menu = ActionButton::new("lookup-menu", crate::icons::general::MORE_VERTICAL).size(px(BUTTON)).on_click_bounds(
            move |bounds, window, cx| {
                // `AbstractPopup.defaultPointUnderneathOf`.
                let at = point(bounds.left() + px(2.), bounds.bottom());
                this.update(cx, |this, cx| this.show_menu(at, window, cx)).ok();
            },
        );
        let place = |right: f32, side: f32| {
            let top = style.advertiser.top + ((BUTTON - side) / 2.).floor();
            div().absolute().right(px(style.advertiser.right + right)).top(px(top)).size(px(side))
        };
        div()
            .relative()
            .w_full()
            .h(px(self.panel_height()))
            .bg(background)
            .child(text)
            .children(self.contents.calculating.then(|| place(BUTTON, ICON).child(self.spinner.clone())))
            .child(place(0., BUTTON).child(menu))
    }
}

/// The scheme's `LOOKUP_COLOR`, else the theme's.
fn background(cx: &App) -> Hsla {
    let theme = cx.theme();
    theme
        .scheme_color("LOOKUP_COLOR")
        .unwrap_or_else(|| theme.color_or("CompletionPopup.background", if theme.is_dark() { 0x3C3F41 } else { 0xEBF4FE }))
}

impl Render for LookupView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = popup_window::default_content_border(cx);
        let width = f32::from(window.viewport_size().width) - 2. * popup_window::border_inset(border);
        let base = self.scroll.0.borrow().base_handle.clone();
        let (range, this) = (self.range.clone(), cx.weak_entity());
        let bar = self.scrollbar.clone();
        let rows = uniform_list(
            "lookup-items",
            self.contents.items.len(),
            cx.processor(move |this, range: Range<usize>, window, cx| {
                // The list measures its first row too.
                if range.len() > 1 && this.widen(range.clone(), window) {
                    let on_wider = this.on_wider.clone();
                    cx.defer(move |cx| on_wider(cx));
                }
                range.map(|index| this.render_row(index, width, window, cx)).collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .size_full();
        let watch = canvas(
            |_, _, _| {},
            move |bounds, _, _, _| {
                let viewport = bounds.size.height;
                range.set(ScrollRange { content: viewport + base.max_offset().y, viewport, offset: -base.offset().y });
            },
        )
        .absolute()
        .size_full();
        let list = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .on_mouse_move(move |_, _, cx| bar.update(cx, |bar, cx| bar.pane_mouse_moved(cx)))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(self.style.list.top))
                    .bottom(px(self.style.list.bottom))
                    .child(rows)
                    .child(watch)
                    .child(scrollbar::overlay(&self.scrollbar, Axis::Vertical, false)),
            );
        let content = div().size_full().flex().flex_col().bg(background(cx)).child(list).child(self.render_panel(cx));
        div()
            .size_full()
            .capture_any_mouse_down(move |_, _, cx| drop(this.update(cx, |this, cx| this.close_menu(cx))))
            .child(popup_window::bordered(border, content))
    }
}

/// The documentation beside the list.
struct BesideLookup {
    pane: PlacedPane,
    scroll: PaneScroll,
}

impl Render for BesideLookup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = popup_window::default_content_border(cx);
        self.pane.height = f32::from(window.viewport_size().height) - 2. * popup_window::border_inset(border);
        let open: OpenLink = Rc::new(|link, _, cx| {
            if documentation_pane::is_absolute(link) {
                cx.open_url(link);
            }
        });
        let content = self.pane.render(&self.scroll, &open, None, cx);
        div().size_full().child(popup_window::bordered(border, content))
    }
}
