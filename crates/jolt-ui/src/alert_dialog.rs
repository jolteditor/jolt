// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ui/messages/AlertMessagesManager.kt.

//! A message dialog (`Messages.showDialog` as `AlertMessagesManager` shows it in the New UI): an
//! undecorated window with the 28 pixel icon at the left; the bold title, the message wrapped to
//! the window's width and the buttons at the right; placed a quarter of the way down the window it
//! belongs to. Escape cancels; Enter performs the default option.

use gpui::{
    App, AppContext as _, Bounds, Context, FocusHandle, Focusable, FontWeight, InteractiveElement, IntoElement, KeyBinding, ParentElement,
    Render, SharedString, StatefulInteractiveElement as _, Styled, Window, WindowBackgroundAppearance, WindowBounds, WindowKind,
    WindowOptions, actions, div, point, px, size,
};

use crate::button::Button;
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
        // `DialogWrapper.registerKeyboardShortcuts`: Close Active Window's shortcut cancels too, and
        // Left and Right go round the buttons while one has the focus.
        #[cfg(target_os = "macos")]
        KeyBinding::new("cmd-w", CancelAlert, Some(KEY_CONTEXT)),
        KeyBinding::new("left", FocusPreviousButton, Some(KEY_CONTEXT)),
        KeyBinding::new("right", FocusNextButton, Some(KEY_CONTEXT)),
        KeyBinding::new("tab", crate::dialog::FocusNextComponent, Some(KEY_CONTEXT)),
        KeyBinding::new("shift-tab", crate::dialog::FocusPreviousComponent, Some(KEY_CONTEXT)),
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
    let window_options = WindowOptions {
        focus,
        window_bounds: Some(WindowBounds::Windowed(initial_bounds(size, parent, cx))),
        // Undecorated, with a popup's border (`setUndecorated`, `PopupBorder`).
        titlebar: None,
        // `MyDialog` is a modal `JDialog`: a normal window, above the windows it blocks.
        kind: WindowKind::Normal,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let modal = crate::dialog::ModalGuard::new();
    cx.open_window(window_options, move |window, cx| {
        crate::owned_window::decorate_window_header(window, cx);
        // `WindowRoundedCornersManager.configure`: rounded and shadowed by the runtime, the
        // root pane's border on the window in a dark theme.
        let border = crate::popup_window::default_border(cx);
        crate::popup_window::configure(window, crate::popup_window::PopupCornerType::RoundedWindow, Some(border), cx);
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
    /// The "do not ask" check box's text (`setDoNotAskOption`), if any.
    pub do_not_ask: Option<SharedString>,
    /// The topic of its help (`getHelpId`); with one it has a help button.
    pub help: Option<&'static str>,
}

type CloseHandler = Box<dyn FnOnce(Option<usize>, bool, &mut App)>;

pub struct AlertDialog {
    title: SharedString,
    lines: Vec<SharedString>,
    options: Vec<SharedString>,
    default: usize,
    icon: AlertIcon,
    /// The check box's text in lines, and whether it is checked.
    do_not_ask: Option<Vec<SharedString>>,
    checked: bool,
    help: Option<&'static str>,
    on_close: Option<CloseHandler>,
    focus_handle: FocusHandle,
    /// The options' buttons' focus handles.
    button_focus: Vec<FocusHandle>,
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
fn button_width(option: &str, window: &Window, cx: &App) -> f32 {
    let theme = cx.theme();
    let font = crate::fonts::ui_font(&theme.ui_font_family);
    let label = crate::mnemonic::dialog_button_text(option);
    let text = f32::from(java_string_width(&label, &font, theme.ui_font_size, window)) as i32;
    let width = Button::width(&label, window, cx) as i32;
    let minimum = 72 + 2 * button::INSETS as i32;
    if width < minimum {
        return minimum as f32;
    }
    let offset = (width - button::INSETS as i32) / 2 - text / 2;
    let grow = (BUTTON_TEXT_PADDING as i32 - offset).max(0);
    (width + 2 * grow) as f32
}

/// The message's lines at `width` (`withWordWrapViewFactory`).
fn wrap(message: &str, width: f32, window: &Window, cx: &App) -> Vec<SharedString> {
    let theme = cx.theme();
    let run = wrapped_text::Run::new(message.to_owned(), crate::fonts::ui_font(&theme.ui_font_family), gpui::transparent_black());
    let lines = wrapped_text::layout(&[run], width, theme.ui_font_size, true, window, cx);
    lines.iter().map(|line| line.pieces.iter().map(|piece| piece.text.as_ref()).collect::<String>().trim_end().to_owned().into()).collect()
}

/// The text of a message, which may be HTML with line breaks.
fn without_tags(message: &str) -> std::borrow::Cow<'_, str> {
    if !message.starts_with("<html>") {
        return message.into();
    }
    message.replace("<html>", "").replace("</html>", "").replace("<br>", "\n").replace("<br/>", "\n").into()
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
        let buttons_width: f32 = options.options.iter().map(|option| button_width(option, parent, cx)).sum::<f32>()
            + BUTTON_GAP * options.options.len().saturating_sub(1) as f32;
        // `calculateInitialSize`: 370 wide for a short message, its tags counted, and few buttons, else 440, or as
        // wide as many buttons need.
        let side = LEFT + ICON_SIZE + ICON_GAP + RIGHT;
        let message_width = if buttons_width > 348. {
            buttons_width.min(450.)
        } else {
            let width = if buttons_width <= 278. && options.message.encode_utf16().count() <= 130 { 370. } else { 440. };
            width - side
        };
        // Past 348 the dialog takes its preferred size: the column as wide as its widest part, the
        // buttons when they pass the message's 450.
        let column_width = if buttons_width > 348. { message_width.max(buttons_width) } else { message_width };
        let width = side + column_width;
        let lines = wrap(&without_tags(&options.message), message_width, parent, cx);
        let title = title_metrics(cx);
        let message = message_metrics(cx);
        // The check box's text wraps in the column past its box (its `<html>` text).
        let check_box_text_x = crate::checkbox::ICON_SIZE + crate::checkbox::TEXT_GAP;
        let do_not_ask =
            options.do_not_ask.as_ref().map(|text| wrap(text, message_width + crate::checkbox::INSETS.1 - check_box_text_x, parent, cx));
        let below_text = match &do_not_ask {
            Some(lines) => CHECK_BOX_TOP + crate::checkbox::CheckBox::height(lines.len(), cx) + CHECK_BOX_BUTTONS_GAP,
            None => BUTTONS_TOP,
        };
        let height = TOP
            + title.height as f32
            + TEXT_GAP
            + lines.len() as f32 * message.height as f32
            + TEXT_GAP
            + below_text
            + button::height(cx)
            + BOTTOM;
        let window_size = size(px(width), px(height));
        let AlertOptions { title, options, default, icon, help, .. } = options;
        let on_close: CloseHandler = Box::new(on_close);
        let (option_count, preferred) = (options.len(), preferred_focus(&options, default));
        let build = move |window: &mut Window, cx: &mut App| {
            let dialog = cx.new(|cx| Self {
                title,
                lines,
                options,
                default,
                icon,
                do_not_ask,
                checked: false,
                help,
                on_close: Some(on_close),
                focus_handle: cx.focus_handle(),
                button_focus: (0..option_count).map(|_| cx.focus_handle()).collect(),
            });
            let focus = dialog.read(cx).button_focus.get(preferred).cloned().unwrap_or_else(|| dialog.focus_handle(cx));
            window.focus(&focus, cx);
            dialog
        };
        open_window(window_size, Some(parent.bounds()), true, build, cx).detach();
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
        let message = message_metrics(cx);
        let text_x = LEFT + ICON_SIZE + ICON_GAP;
        let message_top = TOP + title.height as f32 + TEXT_GAP;
        let text_bottom = message_top + self.lines.len() as f32 * message.height as f32 + TEXT_GAP;
        let check_box_top = text_bottom + CHECK_BOX_TOP;
        let buttons_top = match &self.do_not_ask {
            Some(lines) => check_box_top + crate::checkbox::CheckBox::height(lines.len(), cx) + CHECK_BOX_BUTTONS_GAP,
            None => text_bottom + BUTTONS_TOP,
        };
        // The check box: its box at the left inset's room before the text, its lines past it.
        let check_box = self.do_not_ask.clone().map(|lines| {
            let left = text_x - crate::checkbox::INSETS.1;
            let this = cx.weak_entity();
            let first = lines.first().cloned().unwrap_or_default();
            let rest: Vec<SharedString> = lines.iter().skip(1).cloned().collect();
            not_draggable(div()).absolute().left(px(left)).top(px(check_box_top)).child(
                crate::checkbox::CheckBox::new("alert-do-not-ask", first, self.checked).more_lines(rest).on_toggle(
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
            let width = button_width(&self.options[index], window, cx);
            let label = crate::mnemonic::dialog_button_label(&self.options[index]);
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
                .on_click(cx.listener(|this, _, window, cx| this.close(None, window, cx)))
        });
        let size = theme.ui_font_size;
        let line = |text: SharedString, top: f32, metrics: FontMetrics, weight: FontWeight| {
            let size = if weight == FontWeight::BOLD { size + px(1.) } else { size };
            not_draggable(div())
                .absolute()
                .left(px(text_x))
                .top(metrics.top_for_baseline(metrics.label_baseline(top as i32, metrics.height)))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .font_weight(weight)
                .text_size(size)
                .child(text)
        };
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::confirm))
            .on_action(cx.listener(|this, _: &FocusPreviousButton, window, cx| this.focus_button(false, window, cx)))
            .on_action(cx.listener(|this, _: &FocusNextButton, window, cx| this.focus_button(true, window, cx)))
            .on_action(|_: &crate::dialog::FocusNextComponent, window, cx| window.focus_next(cx))
            .on_action(|_: &crate::dialog::FocusPreviousComponent, window, cx| window.focus_prev(cx))
            .on_key_down({
                let help = self.help;
                move |event, _, cx| crate::help_topics::HelpTopics::key(help, event, cx)
            })
            .size_full()
            .relative()
            .bg(background)
            .font(font)
            .text_color(foreground)
            .child(drag_area())
            .child(not_draggable(div()).absolute().left(px(LEFT)).top(px(TOP)).child(crate::icon(self.icon.path()).size(px(ICON_SIZE))))
            .child(line(self.title.clone(), TOP, title, FontWeight::BOLD))
            // The message's text pane, over the panel.
            .child(
                not_draggable(div())
                    .absolute()
                    .left(px(text_x))
                    .right(px(RIGHT))
                    .top(px(message_top))
                    .h(px(self.lines.len() as f32 * message.height as f32)),
            )
            .children(
                self.lines.iter().enumerate().map(|(index, text)| {
                    line(text.clone(), message_top + index as f32 * message.height as f32, message, FontWeight::NORMAL)
                }),
            )
            .children(check_box)
            .child(div().absolute().right(px(RIGHT)).top(px(buttons_top)).flex().children(buttons))
            .children(help)
            .children(close)
            .children(window_border(cx))
    }
}
