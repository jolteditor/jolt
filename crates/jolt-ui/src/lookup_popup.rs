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

use crate::documentation_font_size::{DocumentationFontSize, FontSizePopup};
use crate::documentation_pane::{self, Documentation, DocumentationPane, MenuChoice, MenuState, OpenLink, PaneState, PlacedPane};
use crate::expandable_items::{ExpandableDetails, ExpandableItemsHandler, ExpandedItem, ItemPainter};
use crate::help_tooltip::HelpTooltip;
use crate::highlight_hover_popup::Highlight;
use crate::list_popup::{self, ListEntry, ListItem, ListPopup, ListPopupEvent, ListStyle, PopupWindow};
use crate::popup_menu::{ActionShortcuts, ContextMenu};
use crate::popup_window::{self, FocusedByPress, PopupHost, Side};
use crate::press::Click;
use crate::scrollbar::{self, Axis, ScrollRange, Scrollbar};
use crate::spinning_icon::SpinningIcon;
use crate::uniform_list::{ScrollStrategy, UniformListScrollHandle, uniform_list};
use crate::window_mouse::{WindowMouse, resize_zones};
use crate::{ActionButton, ActiveTheme, FontMetrics, Insets};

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

/// `Advertiser.Item` ends with these.
const TIP_END: &str = "  ";

/// `CodeInsightBundle`'s and `ActionsBundle`'s texts.
const NEXT_TIP: &str = "Next Tip";
const SORT_BY_NAME: &str = "Sort by Name";
const SETTINGS: &str = "Code Completion Settings";
const NEVER_SHOW_BULB: &str = "Never show intention icon";
const SHOW_BULB: &str = "Show intention icon";
const BULB_TEXT: &str = "Click or Press";

/// `updateHint`.
const BULB_DELAY: std::time::Duration = std::time::Duration::from_millis(500);

/// A row (`LookupElementPresentation`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LookupItem {
    pub text: SharedString,
    pub bold: bool,
    pub strikeout: bool,
    /// The characters of the text that match what is typed.
    pub matched: Vec<Range<usize>>,
    /// Those that are gray (`LookupItemDecoration.GRAY`).
    pub grayed: Range<usize>,
    pub tail: SharedString,
    pub type_text: SharedString,
    pub icon: Option<SharedString>,
    /// What else can be done with it (`LookupElementAction`).
    pub actions: Vec<LookupAction>,
}

/// `LookupElementAction`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LookupAction {
    pub text: SharedString,
    pub icon: SharedString,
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
    /// Whether documentation shows by itself, beside this list and under the mouse, from its menu.
    DocumentsByItself(bool),
    DocumentsOnHover(bool),
    /// The documentation beside it was closed: Escape was pressed there, or it has lost the focus it had.
    DocumentationClosed,
    /// "Code Completion Settings" of the menu.
    Settings,
    Resized(LookupLimits),
    /// One of a row's actions.
    Action(usize, usize),
    /// `ShowHideIntentionIconLookupAction`.
    ShowsBulb(bool),
}

/// What the list has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LookupKind {
    #[default]
    Suggestions,
    /// Other texts for a place of a template (`InteractiveTemplateStateProcessor.runLookup`).
    Choice,
    /// `ListTemplatesHandler`'s.
    Templates,
}

pub type OnLookupEvent = Rc<dyn Fn(LookupEvent, &mut App)>;

/// How large the list gets by itself. Resizing it changes this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LookupLimits {
    pub width: u32,
    pub rows: usize,
}

impl Default for LookupLimits {
    fn default() -> Self {
        Self { width: LEAST_LIMITS.width, rows: 11 }
    }
}

/// `LookupLayeredPane.layoutContainer` and `LookupPresentation.maxVisibleItemsProperty`: a smaller list is forgotten.
const LEAST_LIMITS: LookupLimits = LookupLimits { width: 500, rows: 5 };

/// What it shows.
#[derive(Clone, Default, PartialEq)]
pub struct LookupContents {
    pub items: Rc<Vec<LookupItem>>,
    /// The title of a group of items at the end, and its first (`SeparatorLookupElement`).
    pub header: Option<(usize, SharedString)>,
    pub selected: usize,
    /// Whether the keys that end a word choose the selected one (`LookupFocusDegree.FOCUSED`).
    pub focused: bool,
    pub by_name: bool,
    /// Whether documentation shows by itself (`AUTO_POPUP_JAVADOC_INFO`), so that the menu has no item for it.
    pub documents: bool,
    /// Whether it shows under the mouse, which the documentation's menu has an entry for.
    pub documents_on_hover: bool,
    /// More may come.
    pub calculating: bool,
    /// The most that it takes (`UISettings.maxLookupWidth`, `maxLookupListHeight`).
    pub limits: LookupLimits,
    pub kind: LookupKind,
    /// Whether a light bulb shows for a row with actions (`completion.show.intention.icon`).
    pub shows_bulb: bool,
    /// What the bottom line says besides which keys choose.
    pub tips: Rc<Vec<SharedString>>,
}

impl LookupContents {
    /// How many rows there are, with the header.
    fn rows(&self) -> usize {
        self.items.len() + usize::from(self.header.is_some())
    }

    fn row_of(&self, item: usize) -> usize {
        item + usize::from(self.header.as_ref().is_some_and(|(first, _)| item >= *first))
    }

    /// The item of a row, none for the header.
    fn item_of(&self, row: usize) -> Option<usize> {
        match &self.header {
            Some((first, _)) if row == *first => None,
            Some((first, _)) if row > *first => Some(row - 1),
            _ => Some(row),
        }
    }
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

/// How a row looks (`LookupCellRenderer`), which is all that drawing it needs.
#[derive(Clone)]
struct Row {
    style: Rc<Style>,
    item: LookupItem,
    has_icons: bool,
    is_current: bool,
    focused: bool,
    /// The list's width.
    width: f32,
}

/// The texts of a row as far as they show, each with its width.
struct RowTexts {
    name: (String, f32),
    tail: (String, f32),
    type_text: (String, f32),
}

impl Row {
    /// Without the focus the selected row is drawn as the others, but for its background.
    fn is_selected(&self) -> bool {
        self.is_current && self.focused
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

    fn font(&self) -> &Font {
        if self.item.bold { &self.style.bold } else { &self.style.font }
    }

    fn texts(&self, window: &Window) -> RowTexts {
        let (style, item, selected) = (&self.style, &self.item, self.is_selected());
        let mut allowed = self.width - (self.ipad() + self.icon_width() + ICON_TEXT_GAP) - 2. * LABEL_SPACING;
        let trim = |text: &str, allowed: f32, bold: bool| {
            if selected { text.to_owned() } else { style.trimmed(text, allowed, bold, window) }
        };
        let name = trim(&item.text, allowed, item.bold);
        allowed -= style.width(&name, item.bold, window);
        let type_text = match item.type_text.as_ref() {
            "" => String::new(),
            text if selected || allowed > 0. => trim(&format!(" {text}"), allowed, false),
            _ => String::new(),
        };
        allowed -= style.width(&type_text, false, window);
        let tail = if selected || allowed >= 0. { trim(&item.tail, allowed, false) } else { String::new() };
        // `SimpleColoredComponent.computePreferredSize`, unlike what the texts are trimmed by.
        let measured = |text: String, font: &Font| {
            let width = crate::text_metrics::java_text_width(&text, font, style.size, window).ceil();
            (text, width)
        };
        RowTexts { name: measured(name, self.font()), tail: measured(tail, &style.font), type_text: measured(type_text, &style.font) }
    }

    /// The renderer's preferred width.
    fn preferred_width(&self, window: &Window) -> f32 {
        let texts = self.texts(window);
        self.text_indent() + texts.name.1 + texts.tail.1 + texts.type_text.1 + 2. * LABEL_SPACING + self.style.right()
    }

    /// `getListCellRendererComponent`, laid out `width` wide.
    fn render(&self, width: f32, window: &Window, cx: &App) -> gpui::Div {
        let (theme, style, item) = (cx.theme(), &self.style, &self.item);
        let (is_current, selected) = (self.is_current, self.is_selected());
        let height = style.row_height(cx);
        let foreground = theme.color_chain(&["CompletionPopup.foreground", "Label.foreground"], 0xBBBBBB);
        let matching = theme.color_chain(&["CompletionPopup.matchForeground", "Link.activeForeground"], 0x589DF6);
        // `UIUtil.getContextHelpForeground`.
        let grayed = theme.color_or("Label.infoForeground", if theme.is_dark() { 0x919191 } else { 0x808080 });
        let RowTexts { name: (name, name_width), tail: (tail, tail_width), type_text: (type_text, type_width) } = self.texts(window);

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
        let font = self.font();
        let name_x = self.text_indent();
        let mut names = Vec::new();
        // `SpeedSearchUtil.appendColoredFragments`, and `renderItemNameDecoration` over that.
        let color_of = |at: usize| match at {
            _ if item.grayed.contains(&at) => grayed,
            _ if item.matched.iter().any(|range| range.contains(&at)) => matching,
            _ => foreground,
        };
        let mut x = name_x;
        let characters: Vec<(char, Hsla)> = name.chars().enumerate().map(|(at, character)| (character, color_of(at))).collect();
        for part in characters.chunk_by(|a, b| a.1 == b.1) {
            let text: String = part.iter().map(|(character, _)| character).collect();
            let width = crate::text_metrics::java_text_width(&text, font, style.size, window);
            names.push(label(text, x, font, part[0].1));
            x += width;
        }
        let strikeout = item.strikeout.then(|| {
            let (offset, thickness) = style.metrics.strikeout(&style.font.family, style.size, window.scale_factor());
            let line = |x: f32, width: f32, color: Hsla| {
                div().absolute().left(px(x)).top(px(baseline as f32 - offset)).w(px(width)).h(px(thickness)).bg(color)
            };
            [line(name_x, name_width, foreground), line(name_x + name_width + TEXT_BORDER, tail_width, grayed)]
        });
        let tail_x = name_x + name_width + TEXT_BORDER;
        // A selected row too wide for the list has its parts one after the other (`BoxLayout`).
        let overflows = selected && name_x - style.left() + name_width + tail_width + type_width + 2. * LABEL_SPACING > width;
        let type_x =
            if overflows { tail_x + tail_width + LABEL_SPACING } else { width - style.right() - LABEL_BORDER - TEXT_BORDER - type_width };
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
                .rounded(selection_radius(cx))
                .bg(color)
        });
        let icon = item.icon.clone().map(|path| {
            let place =
                |element: gpui::Div| element.absolute().left(px(style.left() + self.ipad())).top(px(((height - ICON) / 2.).floor()));
            place(div()).size(px(ICON)).child(crate::icon(path))
        });
        div()
            .relative()
            .w(px(width))
            .h(px(height))
            .children(selection)
            .children(icon)
            .children(names)
            .child(label(tail, tail_x, &style.font, grayed))
            .child(label(type_text, type_x, &style.font, grayed))
            .children(strikeout.into_iter().flatten())
    }
}

/// What the hint of the selected row depends on.
#[derive(PartialEq)]
struct Seen {
    contents: LookupContents,
    offset: Pixels,
    bounds: Bounds<Pixels>,
    beside: Option<Bounds<Pixels>>,
}

struct LookupView {
    contents: LookupContents,
    style: Rc<Style>,
    /// The list's width at its last paint.
    row_width: f32,
    expandable: ExpandableItemsHandler<usize>,
    seen: Option<Seen>,
    mouse: Entity<WindowMouse>,
    /// The size it was dragged to, and what that made the limits.
    dragged: Option<gpui::Size<f32>>,
    limits: Option<LookupLimits>,
    on_dragged: Rc<dyn Fn(Bounds<Pixels>)>,
    /// Where the documentation is on the screen.
    beside: Option<Bounds<Pixels>>,
    /// The bottom panel's preferred width.
    panel_width: f32,
    /// The widest item seen (`lookupTextWidth`), and whether any had an icon (`emptyIcon`).
    text_width: f32,
    has_icons: bool,
    scroll: UniformListScrollHandle,
    scrollbar: Entity<Scrollbar>,
    range: Rc<Cell<ScrollRange>>,
    spinner: Entity<SpinningIcon>,
    /// The bottom line's texts (`Advertiser.myTexts`), and which of them shows.
    advertisements: Vec<SharedString>,
    advertisement: usize,
    menu: Option<(Entity<ListPopup>, PopupWindow)>,
    /// The left button is down since a press on the list.
    press: Option<Click>,
    /// The row that the light bulb is for, and the wait for it, until it shows.
    bulb: Option<(usize, Option<gpui::Task<()>>)>,
    on_event: OnLookupEvent,
    /// Makes the window follow the size.
    on_wider: Rc<dyn Fn(&mut App)>,
}

/// The list while it shows.
pub struct Lookup {
    view: Entity<LookupView>,
    host: Rc<PopupHost>,
    place: Rc<Place>,
    documentation: Rc<Beside>,
}

/// Where the documentation goes beside the list, and its window and height while it shows.
struct Beside {
    view: Entity<LookupView>,
    host: Rc<PopupHost>,
    place: Rc<Place>,
    shown: RefCell<Option<(PopupHost, f32)>>,
    documentation: RefCell<Option<Entity<BesideLookup>>>,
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
            screen: popup_window::allowed_bounds(parent, cx),
            above: Cell::new(false),
        });
        let shortcut = |id: &str, cx: &App| ActionShortcuts::text(id, cx).unwrap_or_default();
        // `completion.ad.press.0.to.insert.1.to.replace`.
        let keys = (shortcut("EditorChooseLookupItem", cx), shortcut("EditorChooseLookupItemReplace", cx));
        let advertisement = match contents.kind {
            LookupKind::Suggestions => Some(format!("Press {} to insert, {} to replace", keys.0, keys.1)),
            // `popup.advertisement.press.or.to.replace`.
            LookupKind::Choice => Some(format!("Press {} or {} to replace", keys.0, keys.1)),
            LookupKind::Templates => None,
        };
        let tips = contents.tips.iter().map(|tip| format!("{tip}{TIP_END}").into());
        let advertisement = advertisement.map(|text| format!("{text}{TIP_END}").into());
        let advertisements: Vec<SharedString> = advertisement.into_iter().chain(tips).collect();
        // `Advertiser.showRandomText`.
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.subsec_micros());
        let advertisement = time as usize % advertisements.len().max(1);
        let host: Rc<RefCell<Option<Rc<PopupHost>>>> = Rc::default();
        let view = cx.new(|cx: &mut Context<LookupView>| {
            let scroll = UniformListScrollHandle::new();
            let scrollbar = scrollbar::for_handle(&scroll.0.borrow().base_handle.clone(), cx);
            let range = scrollbar.read(cx).range();
            let (this, host, place) = (cx.weak_entity(), host.clone(), place.clone());
            let shown = host.clone();
            let on_dragged = Rc::new(move |bounds| {
                if let Some(host) = &*shown.borrow() {
                    host.moved(bounds);
                }
            });
            let on_wider = Rc::new(move |cx: &mut App| {
                let Some((view, host)) = this.upgrade().zip(host.borrow().clone()) else { return };
                let bounds = view.read(cx).bounds(&place, cx);
                host.place(bounds, cx);
            });
            cx.on_release(|this: &mut LookupView, cx| this.close_menu(cx)).detach();
            LookupView {
                contents: LookupContents::default(),
                style: Rc::new(Style::new(font, font_size, cx)),
                row_width: 0.,
                expandable: ExpandableItemsHandler::ignoring_focus(),
                seen: None,
                mouse: cx.new(|_| WindowMouse::default()),
                dragged: None,
                limits: None,
                on_dragged,
                beside: None,
                panel_width: 0.,
                text_width: LEAST_TEXT_WIDTH,
                has_icons: false,
                scroll,
                scrollbar,
                range,
                spinner: cx.new(|_| SpinningIcon::default()),
                advertisements,
                advertisement,
                menu: None,
                press: None,
                bulb: None,
                on_event,
                on_wider,
            }
        });
        view.update(cx, |view, cx| view.set_contents(contents, true, parent, cx));
        let bounds = view.read(cx).bounds(&place, cx);
        let shown = Rc::new(PopupHost::open(view.clone(), bounds, Some(parent.window_handle()), cx));
        *host.borrow_mut() = Some(shown.clone());
        let documentation = Beside {
            view: view.clone(),
            host: shown.clone(),
            place: place.clone(),
            shown: RefCell::default(),
            documentation: RefCell::default(),
        };
        Self { view, host: shown, place, documentation: Rc::new(documentation) }
    }

    /// Shows other contents. `from_top` scrolls the selected item to the top, with one above it
    /// (`ensureSelectionVisible`).
    pub fn update(&self, contents: LookupContents, from_top: bool, anchor: Anchor, parent: &Window, cx: &mut App) {
        self.place.anchor.set(anchor);
        self.place.owner.set(parent.bounds().origin);
        self.view.update(cx, |view, cx| view.set_contents(contents, from_top, parent, cx));
        let bounds = self.view.read(cx).bounds(&self.place, cx);
        self.host.place(bounds, cx);
        self.documentation.follow(cx);
    }

    pub fn tips(&self, cx: &App) -> Rc<Vec<SharedString>> {
        self.view.read(cx).contents.tips.clone()
    }

    /// Selects an item.
    pub fn select(&self, index: usize, cx: &mut App) {
        self.view.update(cx, |view, cx| {
            (view.contents.selected, view.contents.focused) = (index, true);
            view.scroll.scroll_to_item(view.contents.row_of(index), ScrollStrategy::Nearest);
            view.update_bulb(true, cx);
            cx.notify();
        });
    }

    /// How many items a page has (`LookupActionHandler.PageDownHandler`).
    pub fn page(&self, cx: &App) -> usize {
        self.view.read(cx).visible_rows().max(1)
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

    /// `showElementActions`: a list of the selected item's actions.
    pub fn show_actions(&self, cx: &mut App) {
        if let Some(window) = self.host.window() {
            window.update(cx, |_, window, cx| self.view.update(cx, |view, cx| view.show_actions(None, window, cx))).ok();
        }
    }

    /// Shows documentation beside the list, or none.
    pub fn show_documentation(&self, documentation: Option<(&Documentation, Highlight)>, parent: &Window, cx: &mut App) {
        let beside = &self.documentation;
        let shown = beside.shown.borrow_mut().take();
        if let Some((documentation, highlight)) = documentation.filter(|(documentation, _)| !documentation.is_empty()) {
            let on_event = self.view.read(cx).on_event.clone();
            // Its window's content has this, which `Beside` has.
            let own = Rc::downgrade(beside);
            let on_height = Rc::new(move |height, cx: &mut App| {
                let Some(beside) = own.upgrade() else { return };
                if let Some((_, shown)) = &mut *beside.shown.borrow_mut() {
                    *shown = height;
                }
                beside.follow(cx);
            });
            let documentation = (documentation.clone(), highlight);
            let view = cx.new(|cx| BesideLookup::new(documentation, beside.view.clone(), parent, on_event, on_height, cx));
            let height = view.read(cx).pane.height;
            *beside.documentation.borrow_mut() = Some(view.clone());
            let host = PopupHost::open_focusable(view, beside.bounds(height, cx), Some(parent.window_handle()), cx);
            *beside.shown.borrow_mut() = Some((host, height));
        }
        beside.placed(cx);
        // The new one shows before the old one goes.
        if let Some((host, _)) = shown {
            host.close(cx);
        }
    }

    /// Whether a press has brought the documentation the focus, or a popup of its own.
    pub fn documentation_has_focus(&self, cx: &mut App) -> bool {
        if !self.shows_documentation() {
            return false;
        }
        if self.documentation.documentation.borrow().as_ref().is_some_and(|view| view.read(cx).has_popup(cx)) {
            return true;
        }
        let window = self.documentation.shown.borrow().as_ref().and_then(|(host, _)| host.window());
        window.is_some_and(|window| window.update(cx, |_, window, _| window.is_window_active()).unwrap_or(false))
    }

    pub fn shows_documentation(&self) -> bool {
        self.documentation.shown.borrow().is_some()
    }

    pub fn close(self, cx: &mut App) {
        self.view.update(cx, |view, cx| {
            view.close_menu(cx);
            view.expandable.set_enabled(false, cx);
        });
        if let Some((host, _)) = self.documentation.shown.take() {
            host.close(cx);
        }
        self.host.close(cx);
    }
}

impl LookupView {
    fn set_contents(&mut self, contents: LookupContents, from_top: bool, window: &Window, cx: &mut Context<Self>) {
        self.has_icons |= contents.items.iter().any(|item| item.icon.is_some());
        let selected = contents.selected;
        let is_other = contents.items.get(selected) != self.contents.items.get(self.contents.selected)
            || contents.calculating != self.contents.calculating
            || contents.shows_bulb != self.contents.shows_bulb;
        self.contents = contents;
        self.update_bulb(is_other, cx);
        (self.dragged, self.limits) = (None, None);
        let top = if from_top {
            let top = self.contents.row_of(selected).saturating_sub(1);
            self.scroll.scroll_to_item(top, ScrollStrategy::Top);
            top
        } else {
            let selected = self.contents.row_of(selected);
            self.scroll.scroll_to_item(selected, ScrollStrategy::Nearest);
            selected.saturating_sub(self.contents.limits.rows - 1)
        };
        self.panel_width = self.preferred_panel_width(window);
        let end = (top + self.contents.limits.rows).min(self.contents.rows());
        self.widen(top..end, window);
        cx.notify();
    }

    /// `updateHint`: the light bulb shows some time after a row with actions is selected.
    fn update_bulb(&mut self, is_other: bool, cx: &mut Context<Self>) {
        let selected = self.contents.selected;
        if !is_other {
            self.bulb = self.bulb.take().map(|(_, wait)| (selected, wait));
            return;
        }
        let has_actions = self.contents.items.get(selected).is_some_and(|item| !item.actions.is_empty());
        self.bulb = (has_actions && self.contents.shows_bulb && !self.contents.calculating).then(|| {
            let wait = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(BULB_DELAY).await;
                this.update(cx, |this, cx| {
                    // Not while the rest of a cut off row shows.
                    this.bulb = this.bulb.take().filter(|_| this.expandable.expanded().is_none()).map(|(row, _)| (row, None));
                    cx.notify();
                })
                .ok();
            });
            (selected, Some(wait))
        });
    }

    /// `updateLookupWidthFromVisibleItems`; whether it is wider now.
    fn widen(&mut self, shown: Range<usize>, window: &Window) -> bool {
        let start = shown.end.saturating_sub(self.contents.limits.rows).min(shown.start);
        let items = (start..shown.end).filter_map(|row| self.contents.items.get(self.contents.item_of(row)?));
        let widest = items.map(|item| self.style.item_width(item, window)).fold(0., f32::max);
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
        self.contents.rows().min(self.contents.limits.rows)
    }

    /// `LookupBottomLayout.preferredLayoutSize`: the longest text, "Next Tip" (also when hidden), the light bulb's
    /// button and the menu's.
    fn preferred_panel_width(&self, window: &Window) -> f32 {
        let (font, size, insets) = (&self.style.advertiser_font, self.style.advertiser_font_size, &self.style.advertiser);
        let width = |text: &str| f32::from(crate::text_metrics::java_string_width(text, font, size, window));
        let texts = self.advertisements.iter().map(|text| width(text)).fold(0., f32::max);
        texts + width(NEXT_TIP) + 2. * BUTTON + insets.left + insets.right
    }

    fn bounds(&self, place: &Place, cx: &App) -> Bounds<Pixels> {
        place.bounds(self.preferred_size(cx), self.text_indent(), cx)
    }

    /// `LookupLayeredPane.preferredLayoutSize`.
    fn preferred_size(&self, cx: &App) -> gpui::Size<f32> {
        let style = &self.style;
        let scrollbar = if self.contents.rows() > self.contents.limits.rows { f32::from(scrollbar::THICKNESS) } else { 0. };
        let list = (scrollbar + self.text_width + self.text_indent()).min(self.contents.limits.width as f32);
        let width = list.max(self.panel_width);
        // `JBViewport.getPreferredScrollableViewportSize`: half a row more to show that there are others.
        let row = style.row_height(cx);
        let half = if self.contents.rows() > self.contents.limits.rows { (row / 2.).floor() } else { 0. };
        let rows = self.visible_rows() as f32 * row + half + style.list.top + style.list.bottom;
        size(width.ceil(), rows + self.panel_height())
    }

    /// `LookupLayeredPane.layoutContainer`: what the user drags the list to is how large it gets from then on.
    fn follow_mouse(&mut self, content: gpui::Size<f32>, window: &Window, cx: &mut Context<Self>) {
        if !self.mouse.read(cx).is_busy() || self.dragged == Some(content) {
            return;
        }
        self.dragged = Some(content);
        (self.on_dragged.clone())(window.bounds());
        let preferred = self.preferred_size(cx);
        let mut limits = self.limits.unwrap_or(self.contents.limits);
        if preferred.width != content.width {
            limits.width = LEAST_LIMITS.width.max(content.width as u32);
        }
        let row = self.style.row_height(cx);
        let top = -f32::from(self.scroll.0.borrow().base_handle.offset().y);
        let height = content.height - self.panel_height() - self.style.list.top - self.style.list.bottom;
        let count = self.contents.rows();
        let rows = (((top + height) / row).ceil().max(0.) as usize).min(count).saturating_sub((top / row).floor() as usize);
        if rows != count && rows != self.visible_rows() && preferred.height != content.height {
            limits.rows = LEAST_LIMITS.rows.max(rows);
        }
        self.contents.limits.width = limits.width;
        if self.limits.replace(limits) != Some(limits) {
            let on_event = self.on_event.clone();
            cx.defer(move |cx| on_event(LookupEvent::Resized(limits), cx));
        }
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
        let list = cx.new(|cx| ListPopup::new(None, entries, cx).with_style(ListStyle::actions()));
        let event = |this: &Self, chosen: &str| match chosen {
            "ChangeSortingAction" => Some(LookupEvent::SortByName(!this.contents.by_name)),
            "QuickJavaDoc" => Some(LookupEvent::Document),
            "settings" => Some(LookupEvent::Settings),
            _ => None,
        };
        self.show_list(list, at, event, window, cx);
    }

    /// `showElementActions`: beside the selected row, or under the button at `button` when the row is scrolled away.
    fn show_actions(&mut self, button: Option<Bounds<Pixels>>, window: &mut Window, cx: &mut Context<Self>) {
        let row = self.contents.selected;
        let Some(item) = self.contents.items.get(row).filter(|item| !item.actions.is_empty()) else { return };
        let bulb = LookupAction {
            text: if self.contents.shows_bulb { NEVER_SHOW_BULB } else { SHOW_BULB }.into(),
            icon: jolt_icons::action_icon("AllIcons.Actions.IntentionBulb").unwrap_or_default().into(),
        };
        let entries = item.actions.iter().chain([&bulb]).enumerate();
        let entries = entries.map(|(index, action)| {
            let item = ListItem::new(index.to_string(), action.text.clone()).icon(action.icon.clone());
            ListEntry::Item(item)
        });
        let count = item.actions.len();
        let entries = entries.collect();
        // `ClosableByLeftArrow`.
        let list = cx.new(|cx| ListPopup::new(None, entries, cx).with_style(ListStyle { nested: true, ..ListStyle::default() }));
        let base = self.scroll.0.borrow().base_handle.clone();
        let (view, height) = (base.bounds(), px(self.style.row_height(cx)));
        let top = view.top() + base.offset().y + height * self.contents.row_of(row) as f32;
        let at = match button.filter(|_| top + height <= view.top() || top >= view.bottom()) {
            Some(button) => point(button.left(), button.bottom() + px(2.)),
            None => point(view.right(), top),
        };
        let event = move |this: &Self, chosen: &str| {
            let action = chosen.parse().ok()?;
            Some(if action < count { LookupEvent::Action(row, action) } else { LookupEvent::ShowsBulb(!this.contents.shows_bulb) })
        };
        self.show_list(list, at, event, window, cx);
    }

    /// Shows a list with its top left at `at`; `event` is what a choice there is.
    fn show_list(
        &mut self,
        list: Entity<ListPopup>,
        at: Point<Pixels>,
        event: impl Fn(&Self, &str) -> Option<LookupEvent> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.weak_entity();
        let on_close = move |chosen: Option<SharedString>, cx: &mut App| {
            let update = this.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
                Some((this.on_event.clone(), event(this, chosen.as_deref()?)?))
            });
            if let Ok(Some((on_event, event))) = update {
                on_event(event, cx);
            }
        };
        let shown = PopupWindow::open_unfocused(list.clone(), window.bounds().origin + at, window, on_close, cx);
        self.menu = Some((list, shown));
    }

    fn row(&self, index: usize) -> Row {
        let contents = &self.contents;
        Row {
            style: self.style.clone(),
            item: contents.items[index].clone(),
            has_icons: self.has_icons,
            is_current: index == contents.selected,
            focused: contents.focused,
            width: self.row_width,
        }
    }

    /// `ListExpandableItemsHandler.getCellRendererAndBounds`, for `CompletionExtender`.
    fn expanded_details(
        &mut self,
        index: &usize,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<ExpandableDetails> {
        let list = self.scroll.0.borrow().base_handle.bounds();
        if *index >= self.contents.items.len() || bounds.top() < list.top() || bounds.bottom() > list.bottom() {
            return None;
        }
        let row = self.row(*index);
        let width = row.preferred_width(window);
        let item = ExpandedItem {
            cell: Bounds::new(bounds.origin, size(px(width), bounds.size.height)),
            visible_right: bounds.right(),
            arc: 2. * f32::from(selection_radius(cx)),
            inset_right: self.style.body.right,
            border: 0.,
        };
        // `noIntersections`: the documentation is in the way.
        let start = window.bounds().origin + point(item.visible_right, bounds.top());
        let end = px(width - self.style.body.right) - bounds.size.width;
        let hint = Bounds::new(start, size(end, bounds.size.height));
        if self.beside.is_some_and(|beside| start.x + px(10.) >= beside.left() && hint.intersects(&beside)) {
            return None;
        }
        let painter: ItemPainter = Rc::new(move |window, cx| row.render(width, window, cx).into_any_element());
        Some(ExpandableDetails { item, background: background(cx), painter })
    }

    /// `CompletionExtender`: the selected row shows whole, wherever the mouse is.
    fn expand_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.expandable.follow_owner(|this| &mut this.expandable, Self::expanded_details, window, cx);
        let offset = self.scroll.0.borrow().base_handle.offset().y;
        let seen = Seen { contents: self.contents.clone(), offset, bounds: window.bounds(), beside: self.beside };
        if self.seen.as_ref() == Some(&seen) {
            return;
        }
        let selected = (seen.contents.selected < seen.contents.items.len()).then_some(seen.contents.selected);
        self.seen = Some(seen);
        self.expandable.selection_change(selected, true, false, |this| &mut this.expandable, Self::expanded_details, window, cx);
    }

    fn render_row(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let row = self.row(index);
        // Its other part shows past the edge (`ExpandedItemRendererComponentWrapper`).
        let is_expanded = self.expandable.expanded() == Some(&index);
        let width = if is_expanded { row.preferred_width(window).max(row.width) } else { row.width };
        div()
            .id(index)
            .relative()
            .w_full()
            .h(px(row.style.row_height(cx)))
            .overflow_hidden()
            .child(row.render(width, window, cx))
            .children(self.expandable.bounds_recorder(&index))
    }

    /// `tryToCreateSeparator`: the title of a group, without its line at the top of the list. It can't be selected
    /// (`NonSelectableListSelectionModel`).
    fn render_header(&self, is_first: bool, cx: &mut Context<Self>) -> gpui::Div {
        let (style, height) = (&self.style, self.style.row_height(cx));
        let Some((_, title)) = self.contents.header.clone() else { return div() };
        let size = size(self.row_width - style.left() - style.right(), height - style.inner.top - style.inner.bottom);
        div()
            .h(px(height))
            .w_full()
            .pt(px(style.inner.top))
            .pl(px(style.left()))
            .child(list_popup::header_in(title, is_first, size, ICON_IPAD, cx))
    }

    /// `JList.locationToIndex`: the item at `y` in the window, or the closest one. A header belongs to the item below it.
    fn item_at(&self, y: Pixels, cx: &App) -> Option<usize> {
        let base = self.scroll.0.borrow().base_handle.clone();
        let down = f32::from(y - base.bounds().top() - base.offset().y) / self.style.row_height(cx);
        let row = (down.max(0.) as usize).min(self.contents.rows().checked_sub(1)?);
        self.contents.item_of(row).or_else(|| self.contents.header.as_ref().map(|(first, _)| *first))
    }

    /// `BasicListUI`'s listener: the row that the left button is pressed on or dragged to is selected.
    fn select_at(&self, y: Pixels, cx: &mut Context<Self>) {
        if let Some(item) = self.item_at(y, cx) {
            (self.on_event.clone())(LookupEvent::Selected(item), cx);
        }
    }

    /// The mouse in the list, wherever it is dragged to.
    fn list_listener(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.weak_entity();
        let listen = move |_: Bounds<Pixels>, hitbox: gpui::Hitbox, window: &mut Window, _: &mut App| {
            let list = this.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase == gpui::DispatchPhase::Bubble && event.button == MouseButton::Left && hitbox.is_hovered(window) {
                    let press = |list: &mut Self, cx: &mut Context<Self>| {
                        list.press = Some(Click::default());
                        list.press.iter_mut().for_each(|press| press.press(event));
                        list.select_at(event.position.y, cx);
                    };
                    list.update(cx, press).ok();
                }
            });
            let list = this.clone();
            window.on_mouse_event(move |event: &gpui::MouseMoveEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Bubble && event.pressed_button == Some(MouseButton::Left) {
                    let drag = |list: &mut Self, cx: &mut Context<Self>| {
                        if list.press.is_some() {
                            list.select_at(event.position.y, cx);
                        }
                    };
                    list.update(cx, drag).ok();
                }
            });
            let list = this;
            window.on_mouse_event(move |event: &gpui::MouseUpEvent, phase, _, cx| {
                if phase == gpui::DispatchPhase::Bubble && event.button == MouseButton::Left {
                    let release = |list: &mut Self, cx: &mut Context<Self>| {
                        // The `ClickListener` of `LookupImpl.addListeners`: a double click chooses the selected item.
                        if list.press.take().is_some_and(|mut press| press.release(event)) && event.click_count == 2 {
                            (list.on_event.clone())(LookupEvent::Chosen(list.contents.selected), cx);
                        }
                    };
                    list.update(cx, release).ok();
                }
            });
        };
        canvas(|bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal), listen).absolute().size_full()
    }

    fn render_panel(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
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
        let label = |left: f32, color: Hsla| {
            div()
                .absolute()
                .left(px(left))
                .top(px(top) + metrics.top_for_baseline(metrics.ascent))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .font(style.advertiser_font.clone())
                .text_size(style.advertiser_font_size)
                .text_color(color)
        };
        let (font, font_size) = (&style.advertiser_font, style.advertiser_font_size);
        let width = |text: &str| f32::from(crate::text_metrics::java_string_width(text, font, font_size, window));
        // `AdvertiserLayout.layoutContainer`: "Next Tip" follows the text, which gives way.
        let end = self.row_width - style.advertiser.right - BUTTON - if self.contents.calculating { ICON } else { BUTTON };
        let room = end - style.advertiser.left - width(NEXT_TIP);
        let text = self.advertisements.get(self.advertisement).cloned().unwrap_or_default();
        let text_width = width(&text).min(room);
        let shown = crate::text_metrics::clip_string(&text, room, font, font_size, window);
        let next = (self.advertisements.len() > 1).then(|| {
            label(style.advertiser.left + text_width, theme.color_or("Link.activeForeground", 0x589DF6))
                .id("next-tip")
                .cursor(gpui::CursorStyle::PointingHand)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.advertisement = (this.advertisement + 1) % this.advertisements.len();
                    cx.notify();
                }))
                .child(NEXT_TIP)
        });
        let text = label(style.advertiser.left, foreground).child(shown);
        let this = cx.weak_entity();
        let menu = ActionButton::new("lookup-menu", crate::icons::general::MORE_VERTICAL).size(px(BUTTON)).on_click_bounds(
            move |bounds, window, cx| {
                // `AbstractPopup.defaultPointUnderneathOf`.
                let at = point(bounds.left() + px(2.), bounds.bottom());
                this.update(cx, |this, cx| this.show_menu(at, window, cx)).ok();
            },
        );
        let this = cx.weak_entity();
        let bulb = matches!(self.bulb, Some((_, None))).then(|| {
            let shortcut = ActionShortcuts::text("ShowIntentionActions", cx);
            ActionButton::new("lookup-bulb", jolt_icons::action_icon("AllIcons.Actions.IntentionBulb").unwrap_or_default())
                .size(px(BUTTON))
                .help(HelpTooltip::new(BULB_TEXT).shortcut(shortcut))
                .on_click_bounds(move |bounds, window, cx| {
                    let bounds = *bounds;
                    this.update(cx, |this, cx| this.show_actions(Some(bounds), window, cx)).ok();
                })
        });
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
            .children(next)
            .children(self.contents.calculating.then(|| place(BUTTON, ICON).child(self.spinner.clone())))
            .children(bulb.map(|bulb| place(BUTTON, BUTTON).child(bulb)))
            .child(place(0., BUTTON).child(menu))
    }
}

fn selection_radius(cx: &App) -> Pixels {
    crate::current_theme::radius(cx.theme().int("Popup.Selection.arc", 8))
}

/// The scheme's `LOOKUP_COLOR`, else the theme's.
fn background(cx: &App) -> Hsla {
    let theme = cx.theme();
    let color = theme.popup_scheme().color("LOOKUP_COLOR").map(crate::hsla);
    color.unwrap_or_else(|| theme.color_or("CompletionPopup.background", if theme.is_dark() { 0x3C3F41 } else { 0xEBF4FE }))
}

impl Render for LookupView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = popup_window::default_content_border(cx);
        let width = f32::from(window.viewport_size().width) - 2. * popup_window::border_inset(border);
        self.row_width = width;
        let height = f32::from(window.viewport_size().height) - 2. * popup_window::border_inset(border);
        self.follow_mouse(size(width, height), window, cx);
        self.expand_selected(window, cx);
        let base = self.scroll.0.borrow().base_handle.clone();
        let (range, this) = (self.range.clone(), cx.weak_entity());
        let bar = self.scrollbar.clone();
        let rows = uniform_list(
            "lookup-items",
            self.contents.rows(),
            cx.processor(move |this, range: Range<usize>, window, cx| {
                // The list measures its first row too.
                if range.len() > 1 && this.widen(range.clone(), window) {
                    let on_wider = this.on_wider.clone();
                    cx.defer(move |cx| on_wider(cx));
                }
                let row = |row| match this.contents.item_of(row) {
                    Some(index) => this.render_row(index, window, cx).into_any_element(),
                    None => this.render_header(row == 0, cx).into_any_element(),
                };
                range.map(row).collect::<Vec<_>>()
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
                    .child(self.list_listener(cx))
                    .child(rows)
                    .child(watch)
                    .child(scrollbar::overlay(&self.scrollbar, Axis::Vertical, false)),
            );
        let content = div().size_full().flex().flex_col().bg(background(cx)).child(list).child(self.render_panel(window, cx));
        div()
            .size_full()
            .capture_any_mouse_down(move |_, _, cx| drop(this.update(cx, |this, cx| this.close_menu(cx))))
            .relative()
            .child(popup_window::bordered(border, content))
            .child(resize_zones(&self.mouse, size(1., 1.)))
    }
}

impl Beside {
    /// Moves it to where it goes beside the list now.
    fn follow(&self, cx: &mut App) {
        if let Some((host, height)) = &*self.shown.borrow() {
            host.place(self.bounds(*height, cx), cx);
        }
        self.placed(cx);
    }

    fn placed(&self, cx: &mut App) {
        let beside = self.shown.borrow().as_ref().map(|(host, _)| host.bounds());
        self.view.update(cx, |view, cx| {
            if std::mem::replace(&mut view.beside, beside) != beside {
                cx.notify();
            }
        });
    }

    /// `LookupPopupBoundsHandler.popupBounds`: right of the list, or left where there is no room.
    fn bounds(&self, height: f32, cx: &App) -> Bounds<Pixels> {
        let list = self.host.bounds();
        let border = 2. * popup_window::border_inset(popup_window::default_content_border(cx));
        let height = px(height + border).min(px(DOCUMENTATION_MIN_HEIGHT).max(list.size.height));
        let size = size(px(DOCUMENTATION_WIDTH + border), height);
        // Anywhere, where the screen isn't known.
        let screen = self.place.screen.unwrap_or_else(|| list.dilate(px(DOCUMENTATION_WIDTH * 2.)));
        let mut bounds = popup_window::beside(list, &[Side::Right, Side::Left], size, screen);
        if self.place.above.get() {
            bounds.origin.y = list.bottom() - bounds.size.height;
        }
        bounds
    }
}

/// The documentation beside the list.
struct BesideLookup {
    pane: PlacedPane,
    scroll: PaneState,
    focused: FocusedByPress,
    list: Entity<LookupView>,
    menu: ContextMenu,
    font_size: FontSizePopup,
    on_event: OnLookupEvent,
    _subscriptions: [gpui::Subscription; 2],
}

impl BesideLookup {
    /// `on_height` gets the height it takes when that changes.
    fn new(
        documentation: (Documentation, Highlight),
        list: Entity<LookupView>,
        owner: &Window,
        on_event: OnLookupEvent,
        on_height: Rc<dyn Fn(f32, &mut App)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let laid_out = move |window: &Window, cx: &App| {
            let (documentation, highlight) = &documentation;
            let background = documentation_pane::background(cx);
            let pane = DocumentationPane::new(documentation, background, &|language, code| highlight(language, code, cx), window, cx);
            pane.place(DOCUMENTATION_WIDTH, window, cx)
        };
        let pane = laid_out(owner, cx);
        let window = owner.window_handle();
        // `PopupUpdateEvent.FontChanged`.
        let font = cx.observe_global::<DocumentationFontSize>(move |_, cx| {
            let (this, laid_out, on_height) = (cx.weak_entity(), laid_out.clone(), on_height.clone());
            cx.defer(move |cx| {
                let Ok(pane) = window.update(cx, |_, window, cx| laid_out(window, cx)) else { return };
                let height = pane.height;
                let shown = this.update(cx, |this, cx| {
                    this.pane = pane;
                    cx.notify();
                });
                if shown.is_ok() {
                    on_height(height, cx);
                }
            });
        });
        let focused = FocusedByPress::new(owner.window_handle().window_id(), cx);
        let this = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            let taken = this.update(cx, |this, cx| {
                // Only this popup has it focused.
                this.focused.focus.is_focused(window) && this.key(&event.keystroke, window, cx)
            });
            if taken.unwrap_or(false) {
                cx.stop_propagation();
            }
        });
        let scroll = PaneState::new(cx).focused_by(focused.focus.clone());
        let (menu, font_size) = (ContextMenu::default(), FontSizePopup::default());
        Self { pane, scroll, focused, list, menu, font_size, on_event, _subscriptions: [keys, font] }
    }

    /// Whether a popup of its own shows, which has the focus then.
    fn has_popup(&self, cx: &App) -> bool {
        self.menu.is_open() || self.scroll.menu_is_open(cx) || self.font_size.has_focus(cx)
    }

    /// The menu under the button in the corner.
    fn show_menu(&mut self, button: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let entries = |this: &Self, cx: &App| {
            let contents = &this.list.read(cx).contents;
            let (shows_on_hover, shows_in_completion) = (contents.documents_on_hover, Some(contents.documents));
            documentation_pane::menu(
                MenuState { shows_on_hover, shows_in_completion, resized: false, selected: this.scroll.has_selection(cx) },
                cx,
            )
        };
        let shown = entries(self, cx);
        // `AbstractPopup.defaultPointUnderneathOf`.
        let at = point(button.left() + px(2.), button.bottom());
        let chosen = |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| match MenuChoice::of(&id) {
            Some(MenuChoice::ShowOnHover) => {
                let shows = !this.list.read(cx).contents.documents_on_hover;
                this.list.update(cx, |list, _| list.contents.documents_on_hover = shows);
                (this.on_event.clone())(LookupEvent::DocumentsOnHover(shows), cx);
            }
            Some(MenuChoice::ShowInCompletion) => {
                let shows = !this.list.read(cx).contents.documents;
                this.list.update(cx, |list, _| list.contents.documents = shows);
                (this.on_event.clone())(LookupEvent::DocumentsByItself(shows), cx);
            }
            Some(MenuChoice::AdjustFontSize) => FontSizePopup::show(this, |this| &mut this.font_size, Self::closed, window, cx),
            Some(MenuChoice::Copy) => this.scroll.copy(cx),
            Some(MenuChoice::RestoreSize) | None => {}
        };
        ContextMenu::show_list(self, |this| &mut this.menu, None, shown, at, chosen, window, cx);
        ContextMenu::keep_list_for_toggles(self, |this| &mut this.menu, move |this, _, cx| entries(this, cx), window, cx);
    }

    fn key(&mut self, stroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.menu.is_open() || self.scroll.menu_is_open(cx) {
            return false;
        }
        if stroke.key == "escape" && !stroke.modifiers.modified() {
            if !self.font_size.close(cx) {
                self.closed(cx);
            }
            return true;
        }
        let taken = self.pane.key(&self.scroll, stroke, &Self::open_link(), window, cx);
        if taken {
            cx.notify();
        }
        taken
    }

    fn closed(&mut self, cx: &mut Context<Self>) {
        self.font_size.close(cx);
        (self.on_event.clone())(LookupEvent::DocumentationClosed, cx);
    }

    fn open_link() -> OpenLink {
        Rc::new(|link, _, cx| {
            if documentation_pane::is_absolute(link) {
                cx.open_url(link);
            }
        })
    }
}

impl Render for BesideLookup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = popup_window::default_content_border(cx);
        self.pane.height = f32::from(window.viewport_size().height) - 2. * popup_window::border_inset(border);
        let this = cx.weak_entity();
        let menu: documentation_pane::OpenMenu =
            Rc::new(move |button, window, cx| drop(this.update(cx, |this, cx| this.show_menu(button, window, cx))));
        let content = self.pane.render(&self.scroll, &Self::open_link(), Some(&menu), window, cx);
        let pressed = cx.listener(|this, _: &MouseDownEvent, window, cx| {
            this.font_size.close(cx);
            this.focused.press(window, cx, Self::has_popup, Self::closed)
        });
        div().size_full().track_focus(&self.focused.focus).capture_any_mouse_down(pressed).child(popup_window::bordered(border, content))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    use super::*;

    struct Empty;

    impl Render for Empty {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    /// `BasicListUI` selects a pressed row and those dragged over; a double click chooses once the button is let go.
    #[gpui::test]
    fn the_mouse_selects_and_chooses(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let owner = cx.add_window(|_, _| Empty);
        let (log, lookup) = (Rc::new(RefCell::new(Vec::new())), Rc::new(RefCell::new(None::<Lookup>)));
        let items: Vec<_> = (0..5).map(|at| LookupItem { text: format!("item {at}").into(), ..Default::default() }).collect();
        // Rows: 0, 1, 2, the header, 3, 4.
        let contents = LookupContents { items: Rc::new(items), header: Some((3, "Header".into())), ..Default::default() };
        let anchor = Anchor { at: point(px(20.), px(40.)), line_height: px(20.) };
        let (events, shown) = (log.clone(), lookup.clone());
        let on_event: OnLookupEvent = Rc::new(move |event, cx| {
            events.borrow_mut().push(event);
            let shown = shown.clone();
            if let LookupEvent::Selected(item) = event {
                cx.defer(move |cx| shown.borrow().iter().for_each(|lookup| lookup.select(item, cx)));
            }
        });
        let open = |_: &mut Empty, window: &mut Window, cx: &mut Context<Empty>| {
            let font = crate::fonts::ui_font(&cx.theme().ui_font_family);
            Lookup::open(contents, anchor, font, px(13.), on_event, window, cx)
        };
        *lookup.borrow_mut() = Some(owner.update(cx, open).expect("the window"));
        cx.run_until_parked();
        let view = lookup.borrow().as_ref().expect("the list").view.clone();
        let window = cx.windows().into_iter().find(|window| *window != owner.into()).expect("the list's window");
        let mut cx = VisualTestContext::from_window(window, cx);
        cx.run_until_parked();
        let row = |row: f32, cx: &mut VisualTestContext| {
            view.read_with(cx, |view, cx| {
                let bounds = view.scroll.0.borrow().base_handle.bounds();
                bounds.origin + point(px(30.), px((row + 0.5) * view.style.row_height(cx)))
            })
        };
        let took = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            log.borrow_mut().drain(..).collect::<Vec<_>>()
        };
        let none = Modifiers::none();
        let press = |at, count, cx: &mut VisualTestContext| {
            cx.simulate_event(MouseDownEvent { position: at, button: MouseButton::Left, click_count: count, ..Default::default() });
        };
        let release = |at, count, cx: &mut VisualTestContext| {
            cx.simulate_event(gpui::MouseUpEvent { position: at, button: MouseButton::Left, click_count: count, modifiers: none });
        };
        let (one, header, far) = (row(1., &mut cx), row(3., &mut cx), row(40., &mut cx));
        press(one, 1, &mut cx);
        assert_eq!(took(&mut cx), [LookupEvent::Selected(1)]);
        cx.simulate_mouse_move(header, MouseButton::Left, none);
        assert_eq!(took(&mut cx), [LookupEvent::Selected(3)]);
        cx.simulate_mouse_move(far, MouseButton::Left, none);
        assert_eq!(took(&mut cx), [LookupEvent::Selected(4)]);
        release(far, 1, &mut cx);
        cx.simulate_mouse_move(one, None, none);
        assert_eq!(took(&mut cx), []);
        press(one, 2, &mut cx);
        assert_eq!(took(&mut cx), [LookupEvent::Selected(1)]);
        release(one, 2, &mut cx);
        assert_eq!(took(&mut cx), [LookupEvent::Chosen(1)]);
    }

    /// Its menu sets both ways that documentation shows by itself, stays for that and keeps the list open.
    #[gpui::test]
    fn the_menu_beside_the_list_switches_the_documentation(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let owner = cx.add_window(|_, _| Empty);
        let log = Rc::new(RefCell::new(Vec::new()));
        let events = log.clone();
        let open = |_: &mut Empty, window: &mut Window, cx: &mut Context<Empty>| {
            let items = Rc::new(vec![LookupItem { text: "item".into(), ..Default::default() }]);
            let contents = LookupContents { items, documents_on_hover: true, ..Default::default() };
            let font = crate::fonts::ui_font(&cx.theme().ui_font_family);
            let anchor = Anchor { at: point(px(20.), px(40.)), line_height: px(20.) };
            let on_event: OnLookupEvent = Rc::new(move |event, _| events.borrow_mut().push(event));
            let lookup = Lookup::open(contents, anchor, font, px(13.), on_event, window, cx);
            let documentation = Documentation { description: "What it is.".into(), ..Default::default() };
            lookup.show_documentation(Some((&documentation, |_, _, _| Vec::new())), window, cx);
            lookup
        };
        let lookup = owner.update(cx, open).expect("the window");
        cx.run_until_parked();
        let before = cx.windows();
        let beside = lookup.documentation.documentation.borrow().clone().expect("the documentation");
        let window = lookup.documentation.shown.borrow().as_ref().and_then(|(host, _)| host.window());
        let mut cx = VisualTestContext::from_window(window.expect("its window"), cx);
        assert!(!cx.update(|_, cx| lookup.documentation_has_focus(cx)));
        cx.update(|window, cx| beside.update(cx, |beside, cx| beside.show_menu(Bounds::default(), window, cx)));
        cx.run_until_parked();
        assert!(cx.update(|_, cx| lookup.documentation_has_focus(cx)));
        let menu = cx.windows().into_iter().find(|window| !before.contains(window)).expect("the menu");
        let mut menu = VisualTestContext::from_window(menu, &cx);
        menu.run_until_parked();
        for keys in ["down down enter", "down enter", "enter"] {
            menu.simulate_keystrokes(keys);
        }
        let by_itself = LookupEvent::DocumentsByItself;
        assert_eq!(*log.borrow(), [LookupEvent::DocumentsOnHover(false), by_itself(true), by_itself(false)]);
        menu.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert_eq!(cx.windows(), before);
        assert!(lookup.shows_documentation());
    }
}
