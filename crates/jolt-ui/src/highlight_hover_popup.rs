// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/openapi/editor/HighlightHoverInfo.java
// - platform/lang-impl/src/com/intellij/openapi/editor/CombinedPopupLayout.java
// - platform/lang-impl/src/com/intellij/openapi/editor/EditorMouseHoverPopupManager.java (createHint)
// - platform/platform-impl/src/com/intellij/codeInsight/hint/LineTooltipRenderer.java
// - platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/DaemonTooltipWithActionRenderer.kt
// - platform/platform-impl/src/com/intellij/ui/popup/AbstractPopup.java (guessBestPopupLocation)

//! The popup with a problem's message over the editor, the documentation of what is there under it,
//! or that alone: a window that leaves the focus where it is until a press in it.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Bounds, Context, Entity, InteractiveElement as _, IntoElement, ParentElement, Pixels, Point, Render,
    SharedString, Styled, Window, WindowHandle, div, point, px, size,
};

use crate::documentation_font_size::{DocumentationFontSize, FontSizePopup};
use crate::documentation_pane::{
    self, CodeSpan, Documentation, DocumentationPane, MenuChoice, MenuState, OpenLink, OpenMenu, PaneState, PlacedPane,
};
use crate::html::{self, HtmlStyle};
use crate::hyperlink_label::HyperlinkLabel;
use crate::list_popup::{ListEntry, ListItem, ListPopup, ListPopupEvent, PopupWindow};
use crate::popup_menu::ActionShortcuts;
use crate::popup_window::{self, FocusedByPress, PopupCornerType};
use crate::wrapped_text::{self, Run, WrappedText};
use crate::{ActiveTheme, FontMetrics};

/// `UIUtil.BORDER_LINE`, between problems.
pub const BORDER_LINE: &str = "<hr size=1 noshade>";
/// IntelliJ lets a message grow to 950 (`CombinedPopupLayout.MAX_POPUP_WIDTH`), which makes long ones hard
/// to read. Jolt wraps them where its documentation popup wraps text
/// (`DocumentationHtmlUtil.docPopupPreferredMaxWidth`).
const MAX_WIDTH: f32 = 500.;
/// `LineTooltipRenderer.createLayoutingPanel`: `CONTENT_PADDING` at the left, the right side, and above
/// and below.
const LEFT: f32 = 20.;
const RIGHT: f32 = 12.;
const PADDING_Y: f32 = 10.;
/// Below a message whose quick fix shows without a background, and below several.
const BOTTOM_OVER_FIX: f32 = 3.;
const BOTTOM_OVER_FIX_SEPARATED: f32 = 8.;
/// `DaemonTooltipWithActionRenderer.addActionsRow`: the space above the quick fix, below it, and there
/// when it has a background; then after a link, around its shortcut, and before the second link and
/// after its shortcut.
const FIX_TOP: f32 = 5.;
const FIX_BOTTOM: f32 = 10.;
const FIX_BOTTOM_HIGHLIGHTED: f32 = 4.;
const LINK_RIGHT: f32 = 4.;
const SHORTCUT_LEFT: f32 = 4.;
const SHORTCUT_RIGHT: f32 = 12.;
const MORE_LEFT: f32 = 12.;
const MORE_SHORTCUT_RIGHT: f32 = 20.;
/// `CombinedPopupLayout.MAX_POPUP_WIDTH`, which a long quick fix can take.
const MAX_FIX_WIDTH: f32 = 950.;
/// `colorizeSeparators`: the margin and padding around a line between problems, and the line.
const SEPARATOR_GAP: f32 = 6.;
const SEPARATOR: f32 = 1.;
/// `DaemonTooltipWithActionRenderer`: a message with a link or a quick fix has a menu button beside it, its size and
/// the space left of it, and right of it and above (`settingsButtonPadding`).
const MENU_BUTTON: f32 = 20.;
const MENU_BUTTON_LEFT: f32 = 7.;
const MENU_BUTTON_PADDING: f32 = 9.;

struct Block {
    runs: Vec<Run>,
    links: Vec<Option<SharedString>>,
    top: f32,
}

/// A problem's message laid out.
struct Message {
    blocks: Vec<Block>,
    text_width: f32,
    height: f32,
    menu: bool,
    row: Option<FixRow>,
}

/// The row with a quick fix under a message, laid out.
struct FixRow {
    /// None while it is being looked for.
    fix: Option<SharedString>,
    fix_width: f32,
    shortcut: SharedString,
    more_shortcut: SharedString,
    /// Where the first shortcut, the second link and its shortcut are.
    places: [f32; 3],
    width: f32,
    height: f32,
    highlighted: bool,
    font_size: Pixels,
}

/// The quick fix of a problem.
#[derive(Clone, Debug, PartialEq)]
pub enum Fix {
    /// The server hasn't answered yet.
    Loading,
    Found(SharedString),
}

pub struct HighlightHoverPopup {
    message: Option<Message>,
    documentation: Option<(PlacedPane, PaneState)>,
    has_fix: bool,
    shows_fix: bool,
    documents_on_hover: bool,
    /// The menu of its button while it shows.
    menu: Option<(Entity<ListPopup>, PopupWindow)>,
    on_event: OnEvent,
    focused: FocusedByPress,
    /// The slider for the font's size while it shows.
    font_size: FontSizePopup,
    kept: Kept,
    slot: Rc<RefCell<Slot>>,
    _subscriptions: [gpui::Subscription; 2],
}

/// What it shows and where, for when the font's size changes.
struct Kept {
    message: Option<String>,
    fix: Option<Fix>,
    documentation: Option<(Documentation, Highlight)>,
    place: Place,
    parent: gpui::AnyWindowHandle,
}

/// Colors code in a language that a text names.
pub type Highlight = fn(Option<&str>, &str, &App) -> Vec<CodeSpan>;

/// What the popup shows.
#[derive(Default)]
pub struct Contents<'a> {
    /// A problem's message, HTML.
    pub message: Option<&'a str>,
    /// The message's first quick fix, and whether to show it.
    pub fix: Option<&'a Fix>,
    pub shows_fix: bool,
    /// Documentation, and what colors its code.
    pub documentation: Option<(&'a Documentation, Highlight)>,
    /// Whether documentation shows for what the mouse is over.
    pub documents_on_hover: bool,
}

/// What the user did in the popup.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PopupEvent {
    Pressed,
    LinkOpened,
    /// Escape was pressed in it, or it has lost the focus it had.
    Closed,
    /// Runs the quick fix (`TooltipAction.execute`).
    RunFix,
    /// Shows all actions there (`TooltipAction.showAllActions`).
    ShowActions,
    /// Shows quick fixes from now on, or doesn't.
    ShowFixes(bool),
    /// Shows documentation for what the mouse is over from now on, or doesn't.
    ShowOnHover(bool),
}

pub type OnEvent = Rc<dyn Fn(PopupEvent, &mut App)>;

struct Slot {
    window: Option<WindowHandle<HighlightHoverPopup>>,
    closed: bool,
    /// It gets the focus as it opens, in place of one that had it.
    focused: bool,
    /// Where it is on the screen.
    bounds: Bounds<Pixels>,
}

/// A popup that shows until it is dropped.
pub struct ShownPopup {
    slot: Rc<RefCell<Slot>>,
}

impl ShownPopup {
    /// Where it is on the screen.
    pub fn bounds(&self) -> Bounds<Pixels> {
        self.slot.borrow().bounds
    }

    /// Gives a key to the popup's menu if it shows (`IdePopupManager`); whether it took it.
    pub fn key(&self, keystroke: &gpui::Keystroke, cx: &mut App) -> bool {
        let window = self.slot.borrow().window;
        let taken = window.map(|window| {
            window.update(cx, |this, window, cx| {
                let list = this.menu.as_ref().map(|(list, _)| list.clone());
                list.is_some_and(|list| list.update(cx, |list, cx| list.key(keystroke, window, cx)))
            })
        });
        taken.is_some_and(|taken| taken.unwrap_or(false))
    }

    /// Whether `window` is its window or that of its slider, whose keys are its own.
    pub fn is_in(&self, window: gpui::AnyWindowHandle, cx: &App) -> bool {
        self.slot
            .borrow()
            .window
            .is_some_and(|own| gpui::AnyWindowHandle::from(own) == window || own.read(cx).is_ok_and(|this| this.font_size.is_in(window)))
    }

    /// Whether a press has brought it the focus.
    pub fn has_focus(&self, cx: &mut App) -> bool {
        let window = self.slot.borrow().window;
        let has_focus = |this: &mut HighlightHoverPopup, window: &mut Window, cx: &mut Context<HighlightHoverPopup>| {
            window.is_window_active() || this.font_size.has_focus(cx)
        };
        window.is_some_and(|own| own.update(cx, has_focus).unwrap_or(false))
    }

    /// Gives it the focus that the one it replaces had.
    pub fn focus(&self, cx: &mut App) {
        self.slot.borrow_mut().focused = true;
        let window = self.slot.borrow().window;
        if let Some(window) = window {
            window.update(cx, |this, window, cx| this.take_focus(window, cx)).ok();
        }
    }

    pub fn close(self, cx: &mut App) {
        let window = {
            let mut slot = self.slot.borrow_mut();
            slot.closed = true;
            slot.window.take()
        };
        if let Some(window) = window {
            cx.defer(move |cx| drop(window.update(cx, |_, window, _| window.remove_window())));
        }
    }
}

/// `getActionFont`: a tooltip's, smaller on macOS and Linux.
fn fix_font_size(cx: &App) -> Pixels {
    cx.theme().ui_font_size - if cfg!(target_os = "windows") { px(0.) } else { px(1.) }
}

/// `addActionsRow`.
fn layout_row(fix: &Fix, highlighted: bool, window: &Window, cx: &App) -> FixRow {
    let theme = cx.theme();
    let font_size = fix_font_size(cx);
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let label = |text: &str| f32::from(crate::text_metrics::java_string_width(text, &font, font_size, window));
    let line = FontMetrics::new(&theme.ui_font_family, font_size, gpui::FontWeight::NORMAL, cx).height as f32;
    let height = FIX_TOP + line + if highlighted { FIX_BOTTOM_HIGHLIGHTED } else { FIX_BOTTOM };
    let row = FixRow {
        fix: None,
        fix_width: 0.,
        shortcut: crate::keymap_text::shortcut_text(&[(false, true, true, false, "enter")]).into(),
        more_shortcut: ActionShortcuts::text(SHOW_ACTIONS, cx).unwrap_or_default(),
        places: [0.; 3],
        width: LEFT + label(LOADING) + LINK_RIGHT,
        height,
        highlighted,
        font_size,
    };
    let Fix::Found(text) = fix else { return row };
    let link = |text: &str| HyperlinkLabel::width_with(text, font_size, 0., window, cx);
    let after_fix = LINK_RIGHT + SHORTCUT_LEFT;
    let rest = [label(&row.shortcut) + SHORTCUT_RIGHT + MORE_LEFT, link(MORE_ACTIONS) + LINK_RIGHT + SHORTCUT_LEFT];
    let end = label(&row.more_shortcut) + MORE_SHORTCUT_RIGHT;
    let fix_width = link(text).min(MAX_FIX_WIDTH - LEFT - after_fix - rest[0] - rest[1] - end);
    let shortcut = LEFT + fix_width + after_fix;
    let places = [shortcut, shortcut + rest[0], shortcut + rest[0] + rest[1]];
    FixRow { fix: Some(text.clone()), fix_width, places, width: places[2] + end, ..row }
}

fn layout(message: &str, fix: Option<&Fix>, shows_fix: bool, highlighted: bool, window: &Window, cx: &App) -> Message {
    let theme = cx.theme();
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let style = HtmlStyle {
        bold: font.clone().bold(),
        font,
        color: theme.color_chain(&["Editor.ToolTip.foreground", "ToolTip.foreground"], 0xBFBFBF),
        link: theme.color_or("Link.activeForeground", 0x548AF7),
    };
    let font_size = theme.ui_font_size;
    let parts: Vec<_> = message.split(BORDER_LINE).map(|part| html::runs(part, &style)).collect();
    let mut blocks: Vec<Block> = parts
        .into_iter()
        .map(|part| {
            let marked = |run: Run| Run { text: wrapped_text::soft_breaks(&run.text).into(), ..run };
            let (runs, links) = part.into_iter().map(|run| (marked(run.run), run.link)).unzip();
            Block { runs, links, top: 0. }
        })
        .collect();
    // They are one document.
    let wide = blocks.iter().flat_map(|block| &block.runs).any(|run| wrapped_text::is_wide(&run.text));
    blocks.iter_mut().flat_map(|block| &mut block.runs).for_each(|run| run.wide = wide);
    let widest = blocks.iter().map(|block| wrapped_text::natural_width(&block.runs, font_size, window, cx)).fold(0., f32::max);
    let menu = fix.is_some() || blocks.iter().any(|block| block.links.iter().any(Option::is_some));
    let row = fix.filter(|_| shows_fix).map(|fix| layout_row(fix, highlighted, window, cx));
    let bottom = match &row {
        Some(row) if !row.highlighted && blocks.len() > 1 => BOTTOM_OVER_FIX_SEPARATED,
        Some(row) if !row.highlighted => BOTTOM_OVER_FIX,
        _ => PADDING_Y,
    };
    let text_width = widest.min(MAX_WIDTH - LEFT - RIGHT - side_width(menu));
    let mut y = 0.;
    for (index, block) in blocks.iter_mut().enumerate() {
        if index > 0 {
            y += 2. * SEPARATOR_GAP + SEPARATOR;
        }
        block.top = y;
        y += wrapped_text::height(&wrapped_text::layout(&block.runs, text_width, font_size, true, window, cx));
    }
    let line = FontMetrics::new(&theme.ui_font_family, font_size, gpui::FontWeight::NORMAL, cx).glyph_height();
    Message { blocks, text_width, height: PADDING_Y + y.max(f32::from(line)) + bottom, menu, row }
}

impl Message {
    fn width(&self) -> f32 {
        let row = self.row.as_ref().map_or(0., |row| row.width);
        (self.text_width + LEFT + RIGHT + side_width(self.menu)).max(row)
    }

    /// With its quick fix.
    fn full_height(&self) -> f32 {
        self.height + self.row.as_ref().map_or(0., |row| row.height)
    }
}

/// The texts and the shortcut of `DaemonBundle` and `IdeActions`.
const MORE_ACTIONS: &str = "More actions\u{2026}";
const LOADING: &str = "Loading actions\u{2026}";
const SHOW_FIXES: &str = "Show Quick-Fixes";
const SHOW_DESCRIPTION: &str = "Show Inspection Description";
pub const SHOW_ACTIONS: &str = "ShowIntentionActions";
const SHOW_ERROR_DESCRIPTION: &str = "ShowErrorDescription";

/// `UIUtil.getToolTipActionBackground`.
fn action_background(cx: &App) -> gpui::Hsla {
    let theme = cx.theme();
    theme.color_or("ToolTip.Actions.background", if theme.is_dark() { 0x43474A } else { 0xEBEBEB })
}

/// The line over documentation under a message (`DocumentationPopupUI.jointHover`).
const JOINT_BORDER: f32 = 1.;

/// Lays out the parts one over the other, as wide as the wider (`CombinedPopupLayout`).
fn combined(contents: &Contents, window: &Window, cx: &App) -> (Option<Message>, Option<PlacedPane>, gpui::Size<f32>) {
    let message = contents.message.map(|message| {
        // `EditorHoverInfo`: the quick fix has a background where no documentation follows.
        layout(message, contents.fix, contents.shows_fix, contents.documentation.is_none(), window, cx)
    });
    let background = match message {
        Some(_) => action_background(cx),
        None => documentation_pane::background(cx),
    };
    let pane = contents.documentation.map(|(documentation, highlighter)| {
        DocumentationPane::new(documentation, background, &|language, code| highlighter(language, code, cx), window, cx)
    });
    let width = message.as_ref().map_or(0., Message::width).max(pane.as_ref().map_or(0., DocumentationPane::preferred_width));
    let pane = pane.map(|pane| pane.place(width, window, cx));
    let message_height = message.as_ref().map_or(0., Message::full_height);
    let joint = if message.is_some() && pane.is_some() { JOINT_BORDER } else { 0. };
    let height = message_height + joint + pane.as_ref().map_or(0., |pane| pane.height);
    (message, pane, size(width, height))
}

/// `TooltipLayoutingPanel.getSideComponentWidth`.
fn side_width(menu: bool) -> f32 {
    if menu { MENU_BUTTON_LEFT + MENU_BUTTON + MENU_BUTTON_PADDING } else { 0. }
}

/// Where a popup goes in the window it is for.
#[derive(Clone, Copy)]
pub enum Place {
    /// Under the line `line_height` high whose bottom is at `at`, or over it where the popup would
    /// leave the screen (`getLocationAboveEditorLineIfPopupIsClippedAtTheBottom`).
    Under { at: Point<Pixels>, line_height: Pixels },
    /// Left of a place, down from it (`Balloon.Position.atLeft` of a hint that is a real popup).
    LeftOf(Point<Pixels>),
}

/// Where a popup with a content of that size is on the screen.
fn placed(content: gpui::Size<f32>, place: Place, parent: &Window, cx: &App) -> Bounds<Pixels> {
    let border = popup_window::default_content_border(cx);
    let inset = 2. * popup_window::border_inset(border);
    let window_size = size(content.width + inset, content.height + inset);
    let mut origin = parent.bounds().origin
        + match place {
            Place::Under { at, .. } => at,
            Place::LeftOf(at) => at - gpui::point(px(content.width), px(0.)),
        };
    if let (Place::Under { line_height, .. }, Some(allowed)) = (place, popup_window::allowed_bounds(parent, cx)) {
        let above = origin.y - line_height - px(window_size.height);
        if origin.y + px(window_size.height) > allowed.bottom() && above >= px(0.) {
            origin.y = above;
        }
    }
    let origin = popup_window::fitted(popup_window::shown_at(origin, border), window_size, parent, cx);
    Bounds::new(origin, window_size.map(px))
}

/// Shows `contents` for a place in `parent`.
/// `on_event` is told what the user does in it.
pub fn show(contents: &Contents, place: Place, on_event: OnEvent, parent: &mut Window, cx: &mut App) -> ShownPopup {
    let (message, pane, content) = combined(contents, parent, cx);
    let bounds = placed(content, place, parent, cx);
    let options = gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: false,
        kind: popup_window::kind(parent),
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: gpui::WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let (has_fix, shows_fix, documents_on_hover) = (contents.fix.is_some(), contents.shows_fix, contents.documents_on_hover);
    let slot = Rc::new(RefCell::new(Slot { window: None, closed: false, focused: false, bounds }));
    let owner = parent.window_handle().window_id();
    let kept = Kept {
        message: contents.message.map(str::to_owned),
        fix: contents.fix.cloned(),
        documentation: contents.documentation.map(|(documentation, highlight)| (documentation.clone(), highlight)),
        place,
        parent: parent.window_handle(),
    };
    let own_slot = slot.clone();
    let task = cx.open_window(options, move |window, cx| {
        popup_window::configure(window, PopupCornerType::RoundedWindow, popup_window::root_border(cx), cx);
        let own = window.window_handle();
        cx.new(|cx| {
            cx.on_release(|this: &mut HighlightHoverPopup, cx| {
                this.close_menu(cx);
                this.font_size.close(cx);
            })
            .detach();
            // `PopupUpdateEvent.FontChanged`.
            let font = cx.observe_global_in::<DocumentationFontSize>(window, |this, window, cx| this.lay_out(window, cx));
            let this = cx.weak_entity();
            let keys = cx.intercept_keystrokes(move |event, window, cx| {
                let taken =
                    window.window_handle() == own && this.update(cx, |this, cx| this.key(&event.keystroke, window, cx)).unwrap_or(false);
                if taken {
                    cx.stop_propagation();
                }
            });
            let focused = FocusedByPress::new(owner, cx);
            let documentation = pane.map(|pane| (pane, PaneState::new(cx).focused_by(focused.focus.clone())));
            HighlightHoverPopup {
                message,
                documentation,
                has_fix,
                shows_fix,
                documents_on_hover,
                menu: None,
                on_event,
                focused,
                font_size: FontSizePopup::default(),
                kept,
                slot: own_slot,
                _subscriptions: [keys, font],
            }
        })
    });
    let shown = slot.clone();
    cx.spawn(async move |cx| {
        let Ok(window) = task.await else { return };
        if shown.borrow().closed {
            cx.update(|cx| drop(window.update(cx, |_, window, _| window.remove_window())));
        } else {
            shown.borrow_mut().window = Some(window);
            if shown.borrow().focused {
                window.update(cx, |this, window, cx| this.take_focus(window, cx)).ok();
            }
        }
    })
    .detach();
    ShownPopup { slot }
}

impl HighlightHoverPopup {
    /// Shows the documentation in the font's new size, in a window of the size for it (`updatePopup`).
    fn lay_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, state)) = self.documentation.take() else { return };
        let Kept { message, fix, documentation, place, parent } = &self.kept;
        let contents = Contents {
            message: message.as_deref(),
            fix: fix.as_ref(),
            shows_fix: self.shows_fix,
            documentation: documentation.as_ref().map(|(documentation, highlight)| (documentation, *highlight)),
            documents_on_hover: self.documents_on_hover,
        };
        let (message, pane, content) = combined(&contents, window, cx);
        self.message = message;
        self.documentation = pane.map(|pane| (pane, state));
        cx.notify();
        let (own, slot, place, parent) = (window.window_handle(), self.slot.clone(), *place, *parent);
        cx.defer(move |cx| {
            let Ok(to) = parent.update(cx, |_, parent, cx| placed(content, place, parent, cx)) else { return };
            let from = std::mem::replace(&mut slot.borrow_mut().bounds, to);
            own.update(cx, |_, window, cx| crate::window_mouse::move_window(window, from, to, cx)).ok();
        });
    }

    fn take_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focused.press(
            window,
            cx,
            |_, _| false,
            |this, cx| {
                if !this.font_size.has_focus(cx) {
                    (this.on_event.clone())(PopupEvent::Closed, cx);
                }
            },
        );
    }

    /// What it does with a key while it has the focus; whether it is one of its own.
    fn key(&mut self, stroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some((list, _)) = &self.menu {
            return list.update(cx, |list, cx| list.key(stroke, window, cx));
        }
        if self.documentation.as_ref().is_some_and(|(_, state)| state.menu_is_open(cx)) {
            return false;
        }
        if stroke.key == "escape" && !stroke.modifiers.modified() {
            if !self.font_size.close(cx) {
                (self.on_event.clone())(PopupEvent::Closed, cx);
            }
            return true;
        }
        let open = self.open_link();
        let taken = self.documentation.as_ref().is_some_and(|(pane, state)| pane.key(state, stroke, &open, window, cx));
        if taken {
            cx.notify();
        }
        taken
    }

    /// What following a link does.
    fn open_link(&self) -> OpenLink {
        let on_event = self.on_event.clone();
        Rc::new(move |link, _, cx| {
            // The others lead to places in the documentation.
            if documentation_pane::is_absolute(link) {
                cx.open_url(link);
                on_event(PopupEvent::LinkOpened, cx);
            }
        })
    }

    fn close_menu(&mut self, cx: &mut App) {
        if let Some((list, _)) = self.menu.take() {
            list.update(cx, |_, cx| cx.emit(ListPopupEvent::Dismissed));
        }
    }

    /// `SettingsActionGroup`'s popup, under its button. The focus stays
    /// where it is, and the keys come through [`ShownPopup::key`].
    fn show_menu(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let toggle = |id: &'static str, text, on, enabled| ListItem::new(id, text).enabled(enabled).toggle(on);
        // Servers have no inspection descriptions.
        let description = toggle(SHOW_ERROR_DESCRIPTION, SHOW_DESCRIPTION, false, false);
        let entries = vec![
            ListEntry::Item(toggle(SHOW_FIXES, SHOW_FIXES, self.shows_fix, self.has_fix)),
            ListEntry::Item(ListItem { shortcut: ActionShortcuts::text(SHOW_ERROR_DESCRIPTION, cx), ..description }),
        ];
        self.show_list(entries, at, |this, id| (id == SHOW_FIXES).then_some(PopupEvent::ShowFixes(!this.shows_fix)), window, cx);
    }

    /// The menu of the documentation, under its button.
    fn show_documentation_menu(&mut self, button: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.documentation.as_ref().is_some_and(|(_, state)| state.has_selection(cx));
        let state = move |this: &Self| MenuState { shows_on_hover: this.documents_on_hover, selected, ..MenuState::default() };
        let entries = documentation_pane::menu(state(self), cx);
        let event = |this: &Self, id: &str| match MenuChoice::of(id)? {
            MenuChoice::ShowOnHover => Some(PopupEvent::ShowOnHover(!this.documents_on_hover)),
            // The popup does those itself.
            MenuChoice::AdjustFontSize | MenuChoice::RestoreSize | MenuChoice::Copy => None,
            // Only beside a list of suggestions.
            MenuChoice::ShowInCompletion => None,
        };
        self.show_list(entries, point(button.left() + px(2.), button.bottom()), event, window, cx);
        let (this, shown) = (cx.weak_entity(), cx.weak_entity());
        let toggles = crate::keep_popup::Toggles::new(
            move |id, cx| {
                let change = this.update(cx, |this, _| {
                    let event = event(this, &id)?;
                    if let PopupEvent::ShowOnHover(shown) = event {
                        this.documents_on_hover = shown;
                    }
                    Some((this.on_event.clone(), event))
                });
                if let Ok(Some((on_event, event))) = change {
                    on_event(event, cx);
                }
            },
            move |cx| shown.read_with(cx, |this, cx| documentation_pane::menu(state(this), cx)).ok(),
        );
        if let Some((list, _)) = &self.menu {
            list.update(cx, |list, _| list.set_toggles(toggles));
        }
    }

    /// Shows `entries`, and tells of the `event` of what is chosen.
    fn show_list(
        &mut self,
        entries: Vec<ListEntry>,
        at: Point<Pixels>,
        event: impl Fn(&Self, &str) -> Option<PopupEvent> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let list = cx.new(|cx| ListPopup::new(None, entries, cx).with_style(crate::list_popup::ListStyle::actions()));
        let (this, own) = (cx.weak_entity(), window.window_handle());
        let on_close = move |chosen: Option<SharedString>, cx: &mut App| {
            if let Some(MenuChoice::AdjustFontSize) = chosen.as_deref().and_then(MenuChoice::of) {
                let this = this.clone();
                cx.defer(move |cx| {
                    own.update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| {
                            let close = |this: &mut Self, cx: &mut Context<Self>| (this.on_event.clone())(PopupEvent::Closed, cx);
                            FontSizePopup::show(this, |this| &mut this.font_size, close, window, cx);
                        })
                        .ok()
                    })
                    .ok();
                });
            }
            let update = this.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
                if let (Some(MenuChoice::Copy), Some((_, state))) = (chosen.as_deref().and_then(MenuChoice::of), &this.documentation) {
                    state.copy(cx);
                }
                Some((this.on_event.clone(), event(this, chosen.as_deref()?)?))
            });
            if let Ok(Some((on_event, event))) = update {
                on_event(event, cx);
            }
        };
        let shown = PopupWindow::open_unfocused(list.clone(), window.bounds().origin + at, window, on_close, cx);
        self.menu = Some((list, shown));
    }

    fn render_row(&self, row: &FixRow, cx: &App) -> gpui::Div {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, row.font_size, gpui::FontWeight::NORMAL, cx);
        let hint_color = theme.color_or("ToolTip.Actions.infoForeground", if theme.is_dark() { 0x919191 } else { 0x99A4AD });
        let label = |text: SharedString, x: f32| {
            div()
                .absolute()
                .left(px(x))
                .top(px(FIX_TOP) + metrics.top_for_baseline(metrics.label_baseline(0, metrics.height)))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .font(crate::fonts::ui_font(&theme.ui_font_family))
                .text_size(row.font_size)
                .text_color(hint_color)
                .child(text)
        };
        let link = |id: &'static str, text: SharedString, x: f32, event: PopupEvent| {
            let on_event = self.on_event.clone();
            let link = HyperlinkLabel::new(id, text).font_size(row.font_size).text_offset(0.);
            div().absolute().left(px(x)).top(px(FIX_TOP)).child(link.on_click(move |_, _, cx| on_event(event, cx)))
        };
        let content = div().relative().w_full().h(px(row.height)).when(row.highlighted, |content| content.bg(action_background(cx)));
        let Some(fix) = row.fix.clone() else { return content.child(label(LOADING.into(), LEFT)) };
        let [shortcut, more, more_shortcut] = row.places;
        content
            .child(link("fix", fix, LEFT, PopupEvent::RunFix).w(px(row.fix_width)).overflow_hidden())
            .child(label(row.shortcut.clone(), shortcut))
            .child(link("more-actions", MORE_ACTIONS.into(), more, PopupEvent::ShowActions))
            .child(label(row.more_shortcut.clone(), more_shortcut))
    }

    fn render_message(&self, message: &Message, open: &OpenLink, cx: &Context<Self>) -> gpui::Div {
        let theme = cx.theme();
        let (font_size, separator) =
            (theme.ui_font_size, theme.color_or("ToolTip.separatorColor", if theme.is_dark() { 0x545658 } else { 0xD1D1D1 }));
        let content =
            div().absolute().left(px(LEFT)).top(px(PADDING_Y)).children(message.blocks.iter().enumerate().map(|(index, block)| {
                let text = WrappedText::new(block.runs.clone(), message.text_width, font_size)
                    .break_words()
                    .links(block.links.clone(), open.clone());
                div().absolute().left_0().top(px(block.top)).child(text).when(index > 0, |block| {
                    let line = div()
                        .absolute()
                        .left_0()
                        .top(px(-SEPARATOR_GAP - SEPARATOR))
                        .w(px(message.text_width))
                        .h(px(SEPARATOR))
                        .bg(separator);
                    block.child(line)
                })
            }));
        let menu = message.menu.then(|| {
            let button = crate::ActionButton::new("tooltip-settings", "expui/general/moreVertical.svg").size(px(MENU_BUTTON));
            let this = cx.weak_entity();
            let button = button.on_click_bounds(move |bounds, window, cx| {
                // `AbstractPopup.defaultPointUnderneathOf`.
                let at = point(bounds.left() + px(2.), bounds.bottom());
                this.update(cx, |this, cx| this.show_menu(at, window, cx)).ok();
            });
            div().absolute().top(px(MENU_BUTTON_PADDING)).right(px(MENU_BUTTON_PADDING)).size(px(MENU_BUTTON)).child(button)
        });
        // `HintHint.Status.Info`.
        let background =
            theme.color_chain(&["Editor.ToolTip.background", "ToolTip.background"], if theme.is_dark() { 0x3C3F41 } else { 0xF2F2F2 });
        let row =
            message.row.as_ref().map(|row| div().absolute().left_0().top(px(message.height)).w_full().child(self.render_row(row, cx)));
        div().relative().w_full().h(px(message.full_height())).bg(background).child(content).children(row).children(menu)
    }
}

impl Render for HighlightHoverPopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let open_in_browser = self.open_link();
        let message = self.message.as_ref().map(|message| self.render_message(message, &open_in_browser, cx));
        let separator = cx.theme().color_or("ToolTip.separatorColor", if cx.theme().is_dark() { 0x545658 } else { 0xD1D1D1 });
        let line = (message.is_some() && self.documentation.is_some()).then(|| div().w_full().h(px(JOINT_BORDER)).bg(separator));
        let this = cx.weak_entity();
        let menu: OpenMenu =
            Rc::new(move |button, window, cx| drop(this.update(cx, |this, cx| this.show_documentation_menu(button, window, cx))));
        let documentation =
            self.documentation.as_ref().map(|(pane, scroll)| pane.render(scroll, &open_in_browser, Some(&menu), window, cx));
        let content = div().relative().size_full().flex().flex_col().children(message).children(line).children(documentation);
        let pressed = cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
            this.close_menu(cx);
            this.font_size.close(cx);
            this.take_focus(window, cx);
            (this.on_event.clone())(PopupEvent::Pressed, cx);
        });
        div()
            .track_focus(&self.focused.focus)
            .size_full()
            .relative()
            .capture_any_mouse_down(pressed)
            .child(popup_window::bordered(popup_window::default_content_border(cx), content))
    }
}

/// `MouseMovementTracker`: whether the mouse is on its way to a rectangle.
#[derive(Default)]
pub struct MouseMovementTracker {
    /// The last places, the newest last.
    history: Vec<Point<f32>>,
}

const HISTORY_SIZE: usize = 4;
const MOVEMENT_MARGIN: f32 = 2.;

impl MouseMovementTracker {
    pub fn reset(&mut self) {
        self.history.clear();
    }

    pub fn is_moving_towards(&mut self, location: Point<Pixels>, target: Option<Bounds<Pixels>>) -> bool {
        let location = location.map(f32::from);
        let far = |from: &Point<f32>| (from.x - location.x).hypot(from.y - location.y) >= MOVEMENT_MARGIN;
        let previous = self.history.iter().rev().find(|from| far(from)).copied();
        if self.history.last().is_none_or(far) {
            self.history.push(location);
            if self.history.len() > HISTORY_SIZE {
                self.history.remove(0);
            }
        }
        target.is_some_and(|target| is_movement_towards(previous, location, target.map(f32::from)))
    }
}

/// `ScreenUtil.isMovementTowards`.
pub fn is_movement_towards(previous: Option<Point<f32>>, location: Point<f32>, target: Bounds<f32>) -> bool {
    let Some(previous) = previous.filter(|previous| *previous != location) else { return true };
    let (left, top) = (target.origin.x, target.origin.y);
    let (right, bottom) = (left + target.size.width, top + target.size.height);
    let across = |x: f32| x >= left && x < right;
    let along = |y: f32| y >= top && y < bottom;
    if across(location.x) && along(location.y) {
        return true;
    }
    let step = point(previous.x - location.x, previous.y - location.y);
    if step.x > 0. && left >= previous.x
        || step.x < 0. && right <= previous.x
        || step.y < 0. && bottom <= previous.y
        || step.y > 0. && top >= previous.y
    {
        return false;
    }
    if step.x == 0. {
        return across(location.x) && ((step.y > 0.) ^ (top > location.y));
    }
    if step.y == 0. {
        return along(location.y) && ((step.x > 0.) ^ (left > location.x));
    }
    // Where its line crosses the sides.
    let slope = step.y / step.x;
    let offset = location.y - slope * location.x;
    along(slope * left + offset) || along(slope * right + offset) || across((top - offset) / slope) || across((bottom - offset) / slope)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};

    use super::*;

    struct Empty;

    impl Render for Empty {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    /// It shows without the focus, has it from a press on, and is closed by Escape or another window taking it.
    #[gpui::test]
    fn a_press_brings_the_focus(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::text_field::bind_keys(cx);
            crate::clipboard::keep_private(None, cx);
        });
        let owner = cx.add_window(|_, _| Empty);
        let log = Rc::new(RefCell::new(Vec::new()));
        let documentation = Documentation {
            path: None,
            definition: None,
            language: None,
            description: "Some [words](https://example.com)".into(),
            markdown: true,
            ..Documentation::default()
        };
        let open = |cx: &mut TestAppContext| {
            let events = log.clone();
            let contents = Contents { documentation: Some((&documentation, |_, _, _| Vec::new())), ..Default::default() };
            let show = |_: &mut Empty, window: &mut Window, cx: &mut Context<Empty>| {
                window.activate_window();
                let place = Place::Under { at: point(px(20.), px(20.)), line_height: px(20.) };
                show(&contents, place, Rc::new(move |event, _| events.borrow_mut().push(event)), window, cx)
            };
            let popup = owner.update(cx, show).expect("the window");
            cx.run_until_parked();
            let window = popup.slot.borrow().window.expect("the popup's window");
            (popup, VisualTestContext::from_window(window.into(), cx))
        };
        let (popup, mut popup_cx) = open(cx);
        assert!(!popup_cx.update(|_, cx| popup.has_focus(cx)));
        popup_cx.simulate_mouse_down(point(px(30.), px(18.)), MouseButton::Left, Modifiers::none());
        popup_cx.simulate_mouse_up(point(px(30.), px(18.)), MouseButton::Left, Modifiers::none());
        assert!(popup.slot.borrow().window.is_some_and(|window| cx.update(|cx| cx.active_window() == Some(window.into()))));
        assert_eq!(log.borrow_mut().drain(..).collect::<Vec<_>>(), [PopupEvent::Pressed]);
        popup_cx.simulate_keystrokes("secondary-a secondary-c");
        assert_eq!(popup_cx.update(|_, cx| crate::clipboard::read(cx)).as_deref(), Some("Some words"));
        popup_cx.simulate_keystrokes("tab enter");
        popup_cx.simulate_keystrokes("escape");
        assert_eq!(log.borrow_mut().drain(..).collect::<Vec<_>>(), [PopupEvent::LinkOpened, PopupEvent::Closed]);
        owner.update(cx, |_, window, _| window.activate_window()).expect("the window");
        cx.run_until_parked();
        cx.advance_clock(Duration::from_millis(60));
        cx.run_until_parked();
        assert_eq!(log.borrow_mut().drain(..).collect::<Vec<_>>(), [PopupEvent::Closed]);
    }

    /// `PopupUpdateEvent.FontChanged`: another font size makes it as large as its text is then, and it keeps its place.
    #[gpui::test]
    fn it_follows_the_font_size(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::text_field::bind_keys(cx);
        });
        let owner = cx.add_window(|_, _| Empty);
        let documentation = Documentation { description: "Some words".into(), markdown: true, ..Default::default() };
        let contents = Contents { documentation: Some((&documentation, |_, _, _| Vec::new())), ..Default::default() };
        let place = Place::Under { at: point(px(20.), px(20.)), line_height: px(20.) };
        let popup = owner.update(cx, |_, window, cx| show(&contents, place, Rc::new(|_, _| {}), window, cx)).expect("the window");
        cx.run_until_parked();
        let before = popup.bounds();
        cx.update(|cx| crate::documentation_font_size::DocumentationFontSize::named("XX_LARGE").expect("a size").set(cx));
        cx.run_until_parked();
        let after = popup.bounds();
        assert_eq!(after.origin, before.origin);
        // The width is the least one still.
        assert!(after.size.width == before.size.width && after.size.height > before.size.height, "{before:?} {after:?}");
        let window = popup.slot.borrow().window.expect("the popup's window");
        assert_eq!(window.update(cx, |_, window, _| window.viewport_size()).expect("the window"), after.size);
    }

    /// The keys in the slider for the font's size are the popup's own: they don't close it from the editor.
    #[gpui::test]
    fn its_slider_belongs_to_it(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::init("Islands Dark", cx).expect("the theme");
            crate::text_field::bind_keys(cx);
        });
        let owner = cx.add_window(|_, _| Empty);
        let documentation = Documentation { description: "Some words".into(), markdown: true, ..Default::default() };
        let contents = Contents { documentation: Some((&documentation, |_, _, _| Vec::new())), ..Default::default() };
        let place = Place::Under { at: point(px(20.), px(20.)), line_height: px(20.) };
        let popup = owner.update(cx, |_, window, cx| show(&contents, place, Rc::new(|_, _| {}), window, cx)).expect("the window");
        cx.run_until_parked();
        let own = popup.slot.borrow().window.expect("the popup's window");
        let before = cx.windows();
        own.update(cx, |this, window, cx| FontSizePopup::show(this, |this| &mut this.font_size, |_, _| {}, window, cx))
            .expect("the window");
        cx.run_until_parked();
        let slider = cx.windows().into_iter().find(|window| !before.contains(window)).expect("the slider's window");
        assert!(cx.update(|cx| popup.is_in(slider, cx) && popup.is_in(own.into(), cx) && !popup.is_in(owner.into(), cx)));
    }

    #[test]
    fn the_mouse_may_cross_to_the_popup() {
        let target = Bounds::new(point(px(100.), px(100.)), size(px(200.), px(40.)));
        let mut tracker = MouseMovementTracker::default();
        assert!(!tracker.is_moving_towards(point(px(120.), px(60.)), None));
        assert!(tracker.is_moving_towards(point(px(124.), px(70.)), Some(target)));
        // On, down to its left end, then back up.
        assert!(tracker.is_moving_towards(point(px(120.), px(80.)), Some(target)));
        assert!(!tracker.is_moving_towards(point(px(120.), px(60.)), Some(target)));
        assert!(tracker.is_moving_towards(point(px(150.), px(110.)), Some(target)));
    }
}
