// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ui/messages/AlertMessagesManager.kt.

//! A message dialog (`Messages.showDialog` as `AlertMessagesManager` shows it in the New UI): an
//! undecorated window with the 28 pixel icon at the left; the bold title, the message wrapped to
//! the window's width and the buttons at the right; placed a quarter of the way down the window it
//! belongs to. Escape cancels; Enter performs the default option.

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement, KeyBinding,
    ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled, Window, WindowBackgroundAppearance,
    WindowBounds, WindowOptions, actions, div, point, px, size,
};

use crate::button::Button;
use crate::checkbox::CheckBox;
use crate::html::{self, HtmlStyle};
use crate::scrollbar::{Scrollbar, vertical_pane};
use crate::selectable_text::{Selectable, SelectableKind};
use crate::text_metrics::java_string_width;
use crate::{ActiveTheme, FontMetrics, button, wrapped_text};

/// The content pane's border (`createContentPaneBorder`): 20 around, less the buttons' insets at
/// the bottom and right.
const TOP: f32 = 20.;
const LEFT: f32 = 20.;
const BOTTOM: f32 = 20. - button::INSETS;
const RIGHT: f32 = 20. - button::INSETS;
const ICON_SIZE: f32 = 28.;
/// The gap after the icon, and between the title, the message and the buttons.
const ICON_GAP: f32 = 12.;
const TEXT_GAP: f32 = 8.;
/// The buttons' top border (`emptyTop(14 - insets.top)`) and the gap between them.
const BUTTONS_TOP: f32 = 14. - button::INSETS;
const BUTTON_GAP: f32 = 12.;
/// A button's text padding (`createJButtonForAction`: at least 20 each side).
const BUTTON_TEXT_PADDING: f32 = 20.;
/// The "do not ask" check box: 4 below the text's gap (`emptyTop(4)`), its left inset taken from
/// the gap after the icon so the text keeps its place, and the buttons 22 below its body.
const CHECK_BOX_TOP: f32 = 4.;
const CHECK_BOX_BUTTONS_GAP: f32 = 22. - button::INSETS;

actions!(alert_dialog, [CancelAlert, FocusPreviousButton, FocusNextButton]);

pub const KEY_CONTEXT: &str = "AlertDialog";

/// `RootLayout.layoutContainer`: how far the close button starts from the right, and ends from the top.
const CLOSE_OFFSET: f32 = 24.;
/// The close button's size (`JBDimension(22, 22)`), and its icon's.
const CLOSE_SIZE: (f32, f32) = (22., 16.);

/// Escape and Enter, and Tab and Shift+Tab through the dialog's components (`DialogWrapper`'s
/// focus traversal, as [`crate::dialog`]'s).
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("escape", CancelAlert, Some(KEY_CONTEXT)),
        KeyBinding::new("enter", crate::dialog::ConfirmDialog, Some(KEY_CONTEXT)),
        // macOS (`RootPane.defaultButtonWindowKeyBindings`): Ctrl+Enter and Cmd+Enter too.
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-enter", crate::dialog::ConfirmDialog, Some(KEY_CONTEXT)),
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-enter", crate::dialog::ConfirmDialog, Some(KEY_CONTEXT)),
        // `DialogWrapper.registerKeyboardShortcuts`: Left and Right go round the buttons while one has the focus.
        KeyBinding::new("left", FocusPreviousButton, Some(KEY_CONTEXT)),
        KeyBinding::new("right", FocusNextButton, Some(KEY_CONTEXT)),
        KeyBinding::new("tab", crate::dialog::FocusNextComponent, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", crate::dialog::FocusPreviousComponent, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-tab", crate::dialog::FocusNextComponent, Some(KEY_CONTEXT)),
        KeyBinding::new("ctrl-shift-tab", crate::dialog::FocusPreviousComponent, Some(KEY_CONTEXT)),
    ]);
}

/// The option whose button has the focus when the dialog opens. On macOS
/// `AlertDialog.getPreferredFocusedComponent`: the first option, in the options' order, that isn't
/// the default one or, with three options or more, Cancel (`Messages.getCancelButton`); elsewhere
/// none, and the dialog focuses its default button (`DialogWrapperPeerImpl`).
fn preferred_focus(options: &[SharedString], default: usize) -> usize {
    if !cfg!(target_os = "macos") {
        return default;
    }
    // `sortActionsOnMac` reverses the buttons and the check reverses them back.
    (0..options.len())
        .find(|&index| index != default && (options.len() < 3 || crate::mnemonic::dialog_button_label(&options[index]) != "Cancel"))
        .unwrap_or(default)
}

/// `DialogWrapper.focusButton`: from the button of `buttons`, in the order they show, that has the
/// focus to the next one or the one before, round the ends; nothing when none has it.
pub fn focus_button(buttons: &[FocusHandle], next: bool, window: &mut Window, cx: &mut App) {
    let Some(focused) = buttons.iter().position(|button| button.is_focused(window)) else { return };
    let step = if next { 1 } else { buttons.len() - 1 };
    window.focus(&buttons[(focused + step) % buttons.len()], cx);
}

/// Where an alert goes (`setInitialLocationCallback`): on macOS centered across `parent`, the
/// window's root pane, the widths' difference halved in whole pixels, and a quarter of the way down
/// it, truncated; without a parent centered on the screen (`setLocationRelativeTo`).
fn initial_bounds(size: gpui::Size<gpui::Pixels>, parent: Option<Bounds<gpui::Pixels>>, cx: &App) -> Bounds<gpui::Pixels> {
    let halved = |from: gpui::Pixels, outer: gpui::Pixels, inner: gpui::Pixels| {
        px((f32::from(from) as i32 + (f32::from(outer) as i32 - f32::from(inner) as i32) / 2) as f32)
    };
    let origin = match parent {
        Some(parent) => {
            let quarter = (f32::from(parent.origin.y) + f32::from(parent.size.height) * 0.25).trunc();
            point(halved(parent.origin.x, parent.size.width, size.width), px(quarter))
        }
        None => {
            let screen = cx.primary_display().map(|display| display.visible_bounds()).unwrap_or_default();
            point(halved(screen.origin.x, screen.size.width, size.width), halved(screen.origin.y, screen.size.height, size.height))
        }
    };
    Bounds::new(origin, size)
}

/// Opens an alert's window (`AlertDialog`, `TrustAlertDialog.installAlertChrome`): modal,
/// undecorated, rounded and shadowed, over `parent` or on the screen. `build` makes its content,
/// which draws [`window_border`] over itself and has [`drag_area`] under it.
pub fn open_window<V: Render + 'static>(
    size: gpui::Size<gpui::Pixels>,
    parent: Option<Bounds<gpui::Pixels>>,
    focus: bool,
    build: impl FnOnce(&mut Window, &mut App) -> gpui::Entity<V> + 'static,
    cx: &mut App,
) -> gpui::Task<anyhow::Result<gpui::WindowHandle<V>>> {
    // `WindowRoundedCornersManager.configure`: rounded and shadowed by the runtime, the root pane's border on the window in a
    // dark theme.
    let corners = (crate::popup_window::PopupCornerType::RoundedWindow, Some(crate::popup_window::default_border(cx)));
    open_undecorated(initial_bounds(size, parent, cx), corners, focus, build, cx)
}

/// Opens the window of a modal dialog without a title bar (`DialogWrapper.setUndecorated`), with these corners and this border of the
/// window's.
pub(crate) fn open_undecorated<V: Render + 'static>(
    bounds: Bounds<gpui::Pixels>,
    (corner, border): (crate::popup_window::PopupCornerType, Option<gpui::Hsla>),
    focus: bool,
    build: impl FnOnce(&mut Window, &mut App) -> gpui::Entity<V> + 'static,
    cx: &mut App,
) -> gpui::Task<anyhow::Result<gpui::WindowHandle<V>>> {
    let window_options = WindowOptions {
        focus,
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        // Undecorated, with a popup's border (`setUndecorated`, `PopupBorder`).
        titlebar: None,
        window_decorations: Some(gpui::WindowDecorations::Client),
        // `MyDialog` is a modal `JDialog`: a normal window, above the windows it blocks.
        kind: crate::owned_window::kind(),
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let modal = crate::dialog::ModalGuard::new();
    cx.open_window(window_options, move |window, cx| {
        crate::owned_window::decorate_window_header(window, cx);
        crate::popup_window::configure(window, corner, border, cx);
        let dialog = build(window, cx);
        modal.hold_for(&dialog, cx);
        crate::dialog::enter_modal(window, &dialog, cx);
        dialog
    })
}

/// The root pane's border (`PopupBorder.Factory.create(true, true)`, none on macOS), a rectangle a
/// pixel wide inside the content, over it, where `WindowRoundedCornersManager.configure` doesn't
/// move it to the window (`popup_window`).
pub fn window_border(cx: &App) -> Option<impl IntoElement + use<>> {
    let border = crate::popup_window::default_content_border(cx)?;
    Some(div().absolute().inset_0().border_1().border_color(border))
}

/// The panels of an alert, by which it is dragged (its `MouseDragHelper`): what is over them and
/// isn't a panel keeps the press to itself ([`not_draggable`]).
pub fn drag_area() -> impl IntoElement {
    crate::window_header::drag_area().absolute().inset_0().on_mouse_down(gpui::MouseButton::Left, |_, window, _| window.start_window_move())
}

/// Keeps a press on `element` from dragging the alert.
pub fn not_draggable<E: InteractiveElement>(element: E) -> E {
    element.occlude()
}

/// The icon at the dialog's left (`getIcon`: `General.*Dialog`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertIcon {
    Information,
    Question,
    Warning,
    Error,
}

impl AlertIcon {
    pub fn path(self) -> &'static str {
        match self {
            Self::Information => "expui/general/informationDialog.svg",
            Self::Question => "expui/general/questionDialog.svg",
            Self::Warning => "expui/general/warningDialog.svg",
            Self::Error => "expui/general/errorDialog.svg",
        }
    }
}

/// What a message dialog shows (`Messages.showDialog`'s arguments).
pub struct AlertOptions {
    pub title: SharedString,
    pub message: SharedString,
    /// The options, as `Messages` orders them, in their bundles' texts with the mnemonic (`&Cancel`,
    /// `_Yes`), which sizes the button; macOS shows them reversed (`sortActionsOnMac`).
    pub options: Vec<SharedString>,
    pub default: usize,
    pub icon: AlertIcon,
    /// The "do not ask" check box's text (`setDoNotAskOption`), if any; HTML if it says so, of which only a `<br/>` at its end is
    /// known.
    pub do_not_ask: Option<SharedString>,
    /// The topic of its help (`getHelpId`); with one it has a help button.
    pub help: Option<&'static str>,
}

type CloseHandler = Box<dyn FnOnce(Option<usize>, bool, &mut App)>;

pub struct AlertDialog {
    title: SharedString,
    message: Message,
    options: Vec<SharedString>,
    default: usize,
    icon: AlertIcon,
    do_not_ask: Option<DoNotAskBox>,
    /// Whether it is checked.
    checked: bool,
    help: Option<&'static str>,
    on_close: Option<CloseHandler>,
    focus_handle: FocusHandle,
    /// The options' buttons' focus handles.
    button_focus: Vec<FocusHandle>,
    /// The title's and the message's.
    text_focus: [FocusHandle; 2],
}

impl Focusable for AlertDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn title_metrics(cx: &App) -> FontMetrics {
    let theme = cx.theme();
    // `JBFont.h4`: the label font a pixel bigger, bold.
    FontMetrics::new(&theme.ui_font_family, theme.ui_font_size + px(1.), FontWeight::BOLD, cx)
}

fn message_metrics(cx: &App) -> FontMetrics {
    let theme = cx.theme();
    FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx)
}

/// An option's button width (`AlertDialog.createJButtonForAction`), measured with the button's
/// text as it is then, the mnemonic marker still in it (`mnemonic::dialog_button_text`; Cancel's
/// `&Cancel` is 4 pixels wider for it): at least 72 plus the insets, and past that its text at least
/// 20 pixels from the button's left edge, grown evenly on both sides. The text's offset is
/// `UIUtil.getButtonTextHorizontalOffset`'s: `layoutCompoundLabel` centers it in the width less the
/// right inset, halving the width and the text's width each in whole pixels.
fn button_width(option: &str, cx: &App) -> f32 {
    let theme = cx.theme();
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let label = crate::mnemonic::dialog_button_text(option);
    let text = f32::from(java_string_width(&label, &font, theme.ui_font_size, cx)) as i32;
    let width = Button::width_around(text as f32) as i32;
    let minimum = 72 + 2 * button::INSETS as i32;
    if width < minimum {
        return minimum as f32;
    }
    let offset = (width - button::INSETS as i32) / 2 - text / 2;
    let grow = (BUTTON_TEXT_PADDING as i32 - offset).max(0);
    (width + 2 * grow) as f32
}

/// The "do not ask" check box: its text in lines, and whether it is laid out as text of several.
struct DoNotAskBox {
    lines: Vec<SharedString>,
    multi_line_html: bool,
}

impl DoNotAskBox {
    /// The text without its tags, and whether it has a `<br/>` (`DarculaUIUtil.isMultiLineHTML`).
    fn parse(text: &str) -> (&str, bool) {
        match text.strip_prefix("<html>") {
            Some(html) => html.strip_suffix("<br/>").map_or((html, false), |text| (text, true)),
            None => (text, false),
        }
    }

    /// `text` wrapped to `width`.
    fn new(text: &str, width: f32, cx: &App) -> Self {
        let (text, multi_line_html) = Self::parse(text);
        let theme = cx.theme();
        let run = wrapped_text::Run::new(text.to_owned(), crate::fonts::ui_font(&theme.ui_font_family), gpui::transparent_black());
        let lines = wrapped_text::layout(&[run], width, theme.ui_font_size, true, cx, cx);
        let text = |line: &wrapped_text::Line| line.pieces.iter().map(|piece| piece.text.as_ref()).collect::<String>();
        Self { lines: lines.iter().map(|line| text(line).trim_end().to_owned().into()).collect(), multi_line_html }
    }

    fn height(&self, cx: &App) -> f32 {
        match self.multi_line_html {
            true => CheckBox::multi_line_html_height(self.lines.len(), cx),
            false => CheckBox::height(self.lines.len(), cx),
        }
    }
}

/// How wide the dialog's content is right of the icon, and how wide the message in it, where the buttons need more than 348
/// (`calculateInitialSize`): the message is as wide as they are, up to 450, and the dialog takes its preferred size, that of its
/// widest part. The check box counts with its text unwrapped; it starts at the text's left less its own inset.
fn preferred_widths(buttons_width: f32, options: &AlertOptions, cx: &App) -> (f32, f32) {
    let theme = cx.theme();
    let message = buttons_width.min(MAX_MESSAGE_WIDTH);
    let title_font = crate::fonts::ui_font(&theme.ui_font_family).bold();
    let title = f32::from(java_string_width(&options.title, &title_font, theme.ui_font_size + px(1.), cx));
    let title = (title + crate::text_metrics::TEXT_PANE_CARET_WIDTH).min(MAX_MESSAGE_WIDTH);
    let below = match &options.do_not_ask {
        Some(text) => buttons_width.max(CheckBox::width(DoNotAskBox::parse(text).0, cx, cx)) - crate::checkbox::INSETS.1,
        None => buttons_width,
    };
    (message.max(title).max(below), message)
}

/// The message's text pane (`createTextComponent`), in one that scrolls when it is long.
struct Message {
    runs: Vec<wrapped_text::Run>,
    links: Vec<Option<SharedString>>,
    width: f32,
    height: f32,
    text_height: f32,
    /// The items of a numbered list below the text.
    list: Vec<Item>,
    scroll: ScrollHandle,
    scrollbar: Entity<Scrollbar>,
}

struct Item {
    number: wrapped_text::Run,
    number_width: f32,
    text: Vec<wrapped_text::Run>,
    height: f32,
}

/// The margins of `ol` in `LafCssProvider`, 10 and 22 `px`, which Swing takes for 1.3 pixels each (`CSS.LengthUnit`).
const LIST_MARGIN: f32 = 13.;
const LIST_INDENT: f32 = 28.;

/// `StyleSheet.ListPainter.bulletgap`.
const NUMBER_GAP: f32 = 5.;

/// The most that the message's preferred width is (`wrapToScrollPaneIfNeeded`'s `width450`).
const MAX_MESSAGE_WIDTH: f32 = 450.;

impl Message {
    /// `width` is the text pane's. The message is HTML if it says so.
    fn new(message: &str, width: f32, cx: &mut App) -> Self {
        // IntelliJ takes the text's height for the whole width, and cuts its last line off where the lines need more
        // (`AlertDialog`'s `getPreferredSize`).
        let width = width - crate::text_metrics::TEXT_PANE_CARET_WIDTH;
        let theme = cx.theme();
        let (family, size) = (&theme.ui_font_family, theme.ui_font_size);
        let font = crate::fonts::ui_font(family);
        let style = HtmlStyle {
            bold: font.clone().bold(),
            font: font.clone(),
            color: theme.color_or("Label.foreground", 0xD1D3D9),
            link: theme.color_or("Link.activeForeground", 0x548AF7),
        };
        let (message, items) = message.split_once("<ol>").unwrap_or((message, ""));
        let (runs, links): (Vec<_>, Vec<_>) = if message.starts_with("<html>") {
            html::runs(&message.replace('\n', "<br/>"), &style).into_iter().map(|run| (run.run, run.link)).unzip()
        } else {
            (vec![wrapped_text::Run::new(message.replace("\r\n", "\n"), font.clone(), style.color)], vec![None])
        };
        let height_of = |runs: &[wrapped_text::Run], width| wrapped_text::height(&wrapped_text::layout(runs, width, size, true, cx, cx));
        let items = items.split("</ol>").next().unwrap_or_default().split("<li>").skip(1).enumerate();
        let list: Vec<_> = items
            .map(|(index, item)| {
                let number = wrapped_text::Run::new(format!("{}.", index + 1), font.clone(), style.color);
                let number_width = wrapped_text::natural_width(std::slice::from_ref(&number), size, cx, cx).round();
                let text: Vec<_> = html::runs(item, &style).into_iter().map(|run| run.run).collect();
                Item { number, number_width, height: height_of(&text, width - LIST_INDENT), text }
            })
            .collect();
        let list_height = if list.is_empty() { 0. } else { 2. * LIST_MARGIN + list.iter().map(|item| item.height).sum::<f32>() };
        let text_height = height_of(&runs, width) + list_height;
        // `wrapToScrollPaneIfNeeded` looks at the text without its lines wrapped, and at how long the document is, which has a line
        // break before it.
        let lines = runs.iter().map(|run| run.text.matches('\n').count()).sum::<usize>() + 1 + list.len();
        let length = runs.iter().map(|run| run.text.encode_utf16().count()).sum::<usize>() + 1;
        let max_height = (f32::from(size) * 9.45).trunc();
        let column = (1.2 * MAX_MESSAGE_WIDTH / f32::from(size)).trunc() as usize;
        let scrolls = lines as f32 * message_metrics(cx).height as f32 >= max_height || length >= column * 8;
        let scroll = ScrollHandle::new();
        Self {
            runs,
            links,
            width,
            height: if scrolls { max_height + crate::scrollbar::LAF_WIDTH } else { text_height },
            text_height,
            list,
            scrollbar: crate::scrollbar::for_handle(&scroll, cx),
            scroll,
        }
    }

    fn render(&self, focus_handle: &FocusHandle, one_of: &[FocusHandle], cx: &App) -> gpui::Div {
        // `BrowserHyperlinkListener`.
        let open = std::rc::Rc::new(|url: &SharedString, _: &mut Window, cx: &mut App| cx.open_url(url));
        let text = wrapped_text::WrappedText::new(self.runs.clone(), self.width, cx.theme().ui_font_size);
        let text = text.break_words().links(self.links.clone(), open).selectable(Selectable {
            scroll: Some(self.scroll.clone()),
            focus_handle: Some(focus_handle.clone()),
            one_of: one_of.to_vec(),
            ..Selectable::new("alert-message-text", SelectableKind::EditorPane)
        });
        let size = cx.theme().ui_font_size;
        let line = |item: &Item| {
            let number = wrapped_text::WrappedText::new(vec![item.number.clone()], self.width, size);
            let text = wrapped_text::WrappedText::new(item.text.clone(), self.width - LIST_INDENT, size).break_words();
            let number = div().absolute().left(px(LIST_INDENT - NUMBER_GAP - item.number_width)).child(number);
            div().relative().h(px(item.height)).pl(px(LIST_INDENT)).child(number).child(text)
        };
        let list = (!self.list.is_empty()).then(|| div().py(px(LIST_MARGIN)).children(self.list.iter().map(line)));
        let text = div().child(text).children(list);
        let place = div().w(px(self.width)).h(px(self.height));
        if self.text_height <= self.height {
            return place.child(text);
        }
        let text = div().id("alert-message").size_full().overflow_y_scroll().track_scroll(&self.scroll).child(text);
        place.child(vertical_pane(text, &self.scroll, &self.scrollbar, cx).size_full())
    }
}

impl AlertDialog {
    /// Shows a message dialog over `parent` (`AlertDialog.show`); `on_close` runs with the chosen
    /// option, or none when it was cancelled.
    pub fn show(options: AlertOptions, parent: &Window, on_close: impl FnOnce(Option<usize>, &mut App) + 'static, cx: &mut App) {
        Self::show_checked(options, parent, move |choice, _, cx| on_close(choice, cx), cx);
    }

    /// Shows a message dialog with a "do not ask" check box; `on_close` gets whether it was checked.
    pub fn show_checked(
        options: AlertOptions,
        parent: &Window,
        on_close: impl FnOnce(Option<usize>, bool, &mut App) + 'static,
        cx: &mut App,
    ) {
        Self::show_over(options, Some(parent.bounds()), on_close, cx);
    }

    /// The same with the option whose button has the focus on macOS (`focusedOptionIndex`).
    pub fn show_focused(
        options: AlertOptions,
        focused: usize,
        parent: &Window,
        on_close: impl FnOnce(Option<usize>, bool, &mut App) + 'static,
        cx: &mut App,
    ) {
        Self::open(options, Some(focused).filter(|_| cfg!(target_os = "macos")), false, Some(parent.bounds()), on_close, cx);
    }

    /// The same with the check box checked at first (a `DoNotAskOption` that is not `isToBeShown`).
    pub fn show_already_checked(
        options: AlertOptions,
        parent: &Window,
        on_close: impl FnOnce(Option<usize>, bool, &mut App) + 'static,
        cx: &mut App,
    ) {
        Self::open(options, None, true, Some(parent.bounds()), on_close, cx);
    }

    /// The same over a window with the bounds `parent`, or in the middle of the screen.
    pub fn show_over(
        options: AlertOptions,
        parent: Option<Bounds<gpui::Pixels>>,
        on_close: impl FnOnce(Option<usize>, bool, &mut App) + 'static,
        cx: &mut App,
    ) {
        Self::open(options, None, false, parent, on_close, cx);
    }

    fn open(
        options: AlertOptions,
        focused: Option<usize>,
        checked: bool,
        parent: Option<Bounds<gpui::Pixels>>,
        on_close: impl FnOnce(Option<usize>, bool, &mut App) + 'static,
        cx: &mut App,
    ) {
        let buttons_width: f32 = options.options.iter().map(|option| button_width(option, cx)).sum::<f32>()
            + BUTTON_GAP * options.options.len().saturating_sub(1) as f32;
        // `calculateInitialSize`: 370 wide for a short message, its tags counted, and few buttons, else 440, or as
        // wide as many buttons need.
        let side = LEFT + ICON_SIZE + ICON_GAP + RIGHT;
        let (column_width, message_width) = if buttons_width > 348. {
            preferred_widths(buttons_width, &options, cx)
        } else {
            let width = if buttons_width <= 278. && options.message.encode_utf16().count() <= 130 { 370. } else { 440. };
            (width - side, width - side)
        };
        let width = side + column_width;
        let message = Message::new(&options.message, message_width, cx);
        let title = title_metrics(cx);
        // The check box's text wraps in the column past its box (its `<html>` text).
        let check_box_text_x = crate::checkbox::ICON_SIZE + crate::checkbox::TEXT_GAP;
        let check_box_width = column_width + crate::checkbox::INSETS.1 - check_box_text_x;
        let do_not_ask = options.do_not_ask.as_ref().map(|text| DoNotAskBox::new(text, check_box_width, cx));
        let below_text = match &do_not_ask {
            Some(check_box) => CHECK_BOX_TOP + check_box.height(cx) + CHECK_BOX_BUTTONS_GAP,
            None => BUTTONS_TOP,
        };
        let height = TOP + title.height as f32 + TEXT_GAP + message.height + TEXT_GAP + below_text + button::height(cx) + BOTTOM;
        let window_size = size(px(width), px(height));
        let AlertOptions { title, options, default, icon, help, .. } = options;
        let on_close: CloseHandler = Box::new(on_close);
        let (option_count, preferred) = (options.len(), focused.unwrap_or_else(|| preferred_focus(&options, default)));
        let build = move |window: &mut Window, cx: &mut App| {
            let dialog = cx.new(|cx| Self {
                title,
                message,
                options,
                default,
                icon,
                do_not_ask,
                checked,
                help,
                on_close: Some(on_close),
                focus_handle: cx.focus_handle(),
                button_focus: (0..option_count).map(|_| cx.focus_handle()).collect(),
                text_focus: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
            });
            let focus = dialog.read(cx).button_focus.get(preferred).cloned().unwrap_or_else(|| dialog.focus_handle(cx));
            window.focus(&focus, cx);
            dialog
        };
        open_window(window_size, parent, true, build, cx).detach();
    }

    /// What it says.
    pub fn message(&self) -> String {
        self.message.runs.iter().map(|run| run.text.as_ref()).collect()
    }

    fn close(&mut self, choice: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(on_close) = self.on_close.take() {
            on_close(choice, self.checked, cx);
        }
        window.remove_window();
    }

    /// [`focus_button`] in the order the buttons show (`myButtonMap`, made in that order).
    fn focus_button(&mut self, next: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut buttons = self.button_focus.clone();
        if cfg!(target_os = "macos") {
            buttons.reverse();
        }
        focus_button(&buttons, next, window, cx);
    }

    fn cancel(&mut self, _: &CancelAlert, window: &mut Window, cx: &mut Context<Self>) {
        self.close(None, window, cx);
    }

    fn confirm(&mut self, _: &crate::dialog::ConfirmDialog, window: &mut Window, cx: &mut Context<Self>) {
        self.close(Some(self.default), window, cx);
    }
}

impl Render for AlertDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let background = theme.color_chain(&["AlertDialog.background", "Panel.background"], 0x26282C);
        let foreground = theme.color_or("Label.foreground", 0xD1D3D9);
        let font = crate::fonts::ui_font(&theme.ui_font_family);
        let title = title_metrics(cx);
        let text_x = LEFT + ICON_SIZE + ICON_GAP;
        let message_top = TOP + title.height as f32 + TEXT_GAP;
        let text_bottom = message_top + self.message.height + TEXT_GAP;
        let check_box_top = text_bottom + CHECK_BOX_TOP;
        let buttons_top = match &self.do_not_ask {
            Some(check_box) => check_box_top + check_box.height(cx) + CHECK_BOX_BUTTONS_GAP,
            None => text_bottom + BUTTONS_TOP,
        };
        // The check box: its box at the left inset's room before the text, its lines past it.
        let check_box = self.do_not_ask.as_ref().map(|DoNotAskBox { lines, multi_line_html }| {
            let left = text_x - crate::checkbox::INSETS.1;
            let this = cx.weak_entity();
            let first = lines.first().cloned().unwrap_or_default();
            let rest: Vec<SharedString> = lines.iter().skip(1).cloned().collect();
            not_draggable(div()).absolute().left(px(left)).top(px(check_box_top)).child(
                CheckBox::new("alert-do-not-ask", first, self.checked).more_lines(rest).multi_line_html(*multi_line_html).on_toggle(
                    move |checked, _, cx| {
                        this.update(cx, |this, cx| {
                            this.checked = checked;
                            cx.notify();
                        })
                        .ok();
                    },
                ),
            )
        });
        // `AlertDialog`'s layout: the help button under the icon, centered on the buttons' row.
        let help = self.help.map(|topic| {
            let help_size = crate::button::HELP_SIZE;
            not_draggable(div())
                .absolute()
                .left(px(LEFT + (ICON_SIZE - help_size) / 2.))
                .top(px(buttons_top + ((button::height(cx) - help_size) / 2.).trunc()))
                .child(crate::help_topics::HelpTopics::button("alert-help", topic, cx))
        });
        // `sortActionsOnMac` reverses the options; the buttons sit at the right.
        let mut order: Vec<usize> = (0..self.options.len()).collect();
        if cfg!(target_os = "macos") {
            order.reverse();
        }
        let buttons = order.into_iter().enumerate().flat_map(|(position, index)| {
            let gap = (position > 0).then(|| div().w(px(BUTTON_GAP)).flex_none().into_any_element());
            let width = button_width(&self.options[index], cx);
            let label = crate::mnemonic::dialog_button_text(&self.options[index]);
            let element = not_draggable(div())
                .w(px(width))
                .flex_none()
                .flex()
                .justify_center()
                .child(
                    Button::new(("alert-button", index), label)
                        .focus_handle(self.button_focus[index].clone())
                        .default_button(index == self.default)
                        .min_width(width)
                        .on_click(cx.listener(move |this, _, window, cx| this.close(Some(index), window, cx))),
                )
                .into_any_element();
            gap.into_iter().chain(std::iter::once(element))
        });
        // `myCloseButton`, everywhere but on macOS.
        let close = (cfg!(not(target_os = "macos")) || crate::window_header::imitates(cx)).then(|| {
            let hover = theme.color_or("ActionButton.hoverBorderColor", 0xDFDFDF);
            not_draggable(div())
                .id("alert-close")
                .absolute()
                .right(px(CLOSE_OFFSET - CLOSE_SIZE.0))
                .top(px(CLOSE_OFFSET - CLOSE_SIZE.0))
                .size(px(CLOSE_SIZE.0))
                .rounded(px(theme.int("Button.arc", 6) as f32 / 2.))
                .hover(move |style| style.bg(hover))
                // `InplaceButton.paintComponent`: at the corner, however large the button is.
                .child(crate::icon("expui/windows/closeActive.svg").size(px(CLOSE_SIZE.1)))
                .on_click(cx.listener(|this, event, window, cx| {
                    if !crate::press::is_close_click(event) {
                        this.close(None, window, cx)
                    }
                }))
        });
        // A text pane too, though of one line.
        let title_size = theme.ui_font_size + px(1.);
        let run = wrapped_text::Run::new(self.title.clone(), font.clone().bold(), foreground);
        let title_width = java_string_width(&run.text, &run.font, title_size, window);
        let title_text = wrapped_text::WrappedText::new(vec![run], f32::from(title_width) + 1., title_size);
        let title = not_draggable(div())
            .absolute()
            .left(px(text_x))
            .top(px((title.label_baseline(TOP as i32, title.height) - title.ascent) as f32))
            .child(title_text.selectable(Selectable {
                focus_handle: Some(self.text_focus[0].clone()),
                one_of: self.text_focus.to_vec(),
                ..Selectable::new("alert-title", SelectableKind::EditorPane)
            }));
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(|this, _: &FocusPreviousButton, window, cx| this.focus_button(false, window, cx)))
            .on_action(cx.listener(|this, _: &FocusNextButton, window, cx| this.focus_button(true, window, cx)))
            .on_action(|_: &crate::dialog::FocusNextComponent, window, cx| window.focus_next(cx))
            .on_action(|_: &crate::dialog::FocusPreviousComponent, window, cx| window.focus_prev(cx))
            .on_modifiers_changed(|_, window, cx| crate::mnemonic::keys_changed(window, cx))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                crate::help_topics::HelpTopics::key(this.help, event, cx);
                if crate::dialog::closes_window(&event.keystroke, cx) {
                    cx.stop_propagation();
                    this.close(None, window, cx);
                }
            }))
            .size_full()
            .relative()
            .bg(background)
            .font(font)
            .text_color(foreground)
            .child(drag_area())
            .child(not_draggable(div()).absolute().left(px(LEFT)).top(px(TOP)).child(crate::icon(self.icon.path()).size(px(ICON_SIZE))))
            .child(title)
            // The message's text pane, over the panel.
            .child(
                not_draggable(self.message.render(&self.text_focus[1], &self.text_focus, cx))
                    .absolute()
                    .left(px(text_x))
                    .top(px(message_top)),
            )
            .children(check_box)
            .child(div().absolute().right(px(RIGHT)).top(px(buttons_top)).flex().children(buttons))
            .children(help)
            .children(close)
            .children(window_border(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn a_wide_dialog_goes_by_its_widest_part(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let widths = |buttons: f32, title: &str, do_not_ask: Option<&str>| {
            let options = AlertOptions {
                title: title.to_owned().into(),
                message: "Message".into(),
                options: vec!["OK".into()],
                default: 0,
                icon: AlertIcon::Question,
                do_not_ask: do_not_ask.map(|text| text.to_owned().into()),
                help: None,
            };
            cx.update(|cx| preferred_widths(buttons, &options, cx))
        };
        assert_eq!(widths(400., "Title", None), (400., 400.));
        // The message stops at 450, a long title as well.
        assert_eq!(widths(500., "Title", None), (500., 450.));
        assert_eq!(widths(400., &"Title ".repeat(40), None), (450., 400.));
        // The check box starts a little further left, and isn't wrapped.
        let text = "Remember the answer. ".repeat(10);
        let check_box = cx.update(|cx| CheckBox::width(&text, cx, cx));
        assert_eq!(widths(400., "Title", Some(&text)), (check_box - 4., 400.));
        assert_eq!(widths(400., "Title", Some(&format!("<html>{text}<br/>"))), (check_box - 4., 400.));
        assert_eq!(widths(400., "Title", Some("Remember")), (400., 400.));
        // One line of a text with a `<br/>` is laid out as several are.
        let heights = |text: &str, width: f32| cx.update(|cx| DoNotAskBox::new(text, width, cx).height(cx));
        assert_eq!(heights("Remember", 400.), 25.);
        assert_eq!(heights("<html>Remember", 400.), 25.);
        assert_eq!(heights("<html>Remember<br/>", 400.), 28.);
        assert_eq!(heights("<html>Remember the answer<br/>", 80.), heights("<html>Remember the answer", 80.));
    }

    #[gpui::test]
    fn long_messages_scroll(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| crate::init("Islands Dark", cx).expect("the theme"));
        let mut cx = cx.add_empty_window();
        let mut heights = |message: String| {
            cx.update(|_, cx| {
                let message = Message::new(&message, 4000., cx);
                (message.height, message.text_height)
            })
        };
        let lines = |count: usize| vec!["Line"; count].join("\n");
        let line = heights(lines(1)).0;
        // Seven of them with the real font.
        let most = (122. / line).ceil() as usize - 1;
        assert_eq!(heights(lines(most)), (most as f32 * line, most as f32 * line));
        // IntelliJ's is 138 high on macOS, whatever the text needs.
        let pane = 122. + crate::scrollbar::LAF_WIDTH;
        assert_eq!(heights(lines(30)), (pane, 30. * line));
        assert_eq!(heights(lines(most + 1)).0, pane);
        assert_eq!(heights(lines(30).replace('\n', "\r\n")), (pane, 30. * line));
        // By its length: 326 letters are shown whole.
        assert!(heights("long ".repeat(65) + ".").0 < pane);
        assert_eq!(heights("long ".repeat(65) + "..").0, pane);
        // Tags don't count.
        let html = format!("<html>{}<b>Line</b></html>", "Line<br>".repeat(most - 1));
        assert_eq!(heights(html), (most as f32 * line, most as f32 * line));
    }
}
