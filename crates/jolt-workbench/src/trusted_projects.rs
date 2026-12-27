// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/trustedProjects/TrustedProjectsDialog.kt
// - platform/platform-impl/src/com/intellij/ide/trustedProjects/impl/TrustAlertDialog.kt
// - platform/platform-impl/src/com/intellij/ide/trustedProjects/impl/TrustedProjectsStartupDialog.kt
// - platform/platform-impl/src/com/intellij/ide/trustedProjects/impl/UntrustedProjectEditorNotificationPanel.kt
// - platform/platform-impl/src/com/intellij/ide/trustedProjects/impl/UntrustedProjectNotificationProvider.kt

//! The question whether a project is trusted, asked before it opens for the first time, and the
//! banner over the editors of one opened in safe mode, whose link asks again.

use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui::{
    App, AppContext as _, Bounds, Context, FocusHandle, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    Render, SharedString, Styled as _, Window, div, px, size,
};
use jolt_settings::trusted_projects::{self, TrustedState};
use jolt_ui::ActiveTheme as _;
use jolt_ui::alert_dialog::{self, AlertDialog, AlertIcon, AlertOptions, CancelAlert, FocusNextButton, FocusPreviousButton};
use jolt_ui::button::{self, Button, HelpButton};
use jolt_ui::checkbox::{self, CheckBox};
use jolt_ui::dialog::{FocusNextComponent, FocusPreviousComponent};
use jolt_ui::editor_notification_panel::{EditorNotificationPanel, Status};
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::selectable_text::{Selectable, SelectableKind};
use jolt_ui::strings::shorten_text_with_symbol;
use jolt_ui::text_metrics::java_text_width;
use jolt_ui::wrapped_text::{self, Run, WrappedText};

/// IdeBundle.properties: `untrusted.project.open.dialog.text`.
const TEXT: &str = "Jolt provides features that may execute potentially malicious code from this folder. If you don\u{2019}t trust the source, \
                    preview the project in the safe mode to only browse its code.";
/// `untrusted.project.dialog.trust.button` and the other buttons.
const TRUST: &str = "Trust Project";
const PREVIEW: &str = "Preview in Safe Mode";
const DONT_OPEN: &str = "Don't Open";
const STAY: &str = "Stay in Safe Mode";

/// `withMinimumWidth(600).withPreferredWidth(600)`.
const PANEL_WIDTH: f32 = 600.;
/// `TrustAlertDialog.createContentPaneBorder`, with a title component.
const BORDER: f32 = 20.;
const BORDER_AFTER_BUTTONS: f32 = 20. - button::INSETS;
/// `General.WarningDialog`.
const ICON: f32 = 28.;
/// `IntelliJSpacingConfiguration`: `horizontalDefaultGap` between the icon and the texts, and
/// `verticalComponentGap` above and below each component.
const HORIZONTAL_GAP: f32 = 16.;
const VERTICAL_GAP: f32 = 6.;
/// `DialogWrapper`'s south panel: its top border, and the strut between two buttons
/// (`layoutButtonsPanel`).
const SOUTH_TOP: f32 = 8.;
const BUTTON_GAP: f32 = 6.;
/// How long the folder's name may be in the check box and in the button.
const CHECK_BOX_NAME: usize = 40;
const BUTTON_NAME: usize = 18;

/// `OpenUntrustedProjectChoice`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Choice {
    TrustAndOpen,
    OpenInSafeMode,
    Cancel,
}

/// The buttons' choices (`createActions`), before they are put in the order they show.
const CHOICES: [Choice; 3] = [Choice::TrustAndOpen, Choice::OpenInSafeMode, Choice::Cancel];

/// The button with the focus at first: on macOS the one marked `FOCUSED_ACTION`, elsewhere the default one
/// (`DialogWrapper.getPreferredFocusedComponent` gives none there, so `DialogWrapperPeerImpl` takes the default button).
const FIRST_FOCUS: Choice = if cfg!(target_os = "macos") { Choice::OpenInSafeMode } else { Choice::TrustAndOpen };

/// `confirmOpeningOrLinkingUntrustedProject`: whether the project at `root` opens, given to
/// `answered`: at once when the user has said before whether it is trusted, else once they say so
/// in a dialog over `parent`, or on the screen without one.
pub(crate) fn confirm_opening(
    root: PathBuf,
    parent: Option<Bounds<Pixels>>,
    focus: bool,
    answered: impl FnOnce(bool, &mut App) + 'static,
    cx: &mut App,
) {
    match trusted_projects::state(&root) {
        TrustedState::Yes => {
            trusted_projects::set_trusted(&root, true, cx);
            answered(true, cx);
        }
        TrustedState::No => answered(true, cx),
        TrustedState::Unsure => StartupDialog::show(
            root.clone(),
            parent,
            focus,
            move |choice, trust_all, cx| {
                match choice {
                    Choice::TrustAndOpen => {
                        trusted_projects::set_trusted(&root, true, cx);
                        if let Some(folder) = root.parent().filter(|_| trust_all) {
                            trusted_projects::add_location(folder, cx);
                        }
                    }
                    Choice::OpenInSafeMode => trusted_projects::set_trusted(&root, false, cx),
                    Choice::Cancel => {}
                }
                answered(choice != Choice::Cancel, cx);
            },
            cx,
        ),
    }
}

/// `confirmLoadingUntrustedProject`: asks whether the open project at `root` is trusted.
pub(crate) fn confirm_loading(root: PathBuf, window: &Window, cx: &mut App) {
    let options = AlertOptions {
        title: "Trust Project?".into(),
        message: TEXT.into(),
        options: vec![TRUST.into(), STAY.into()],
        default: 0,
        icon: AlertIcon::Warning,
        do_not_ask: None,
        help: Some("Project_security"),
    };
    AlertDialog::show(options, window, move |choice, cx| trusted_projects::set_trusted(&root, choice == Some(0), cx), cx);
}

/// The banner over the editor of the group `side` in a project that isn't trusted, `last` when no
/// other is below it.
pub(crate) fn banner(root: PathBuf, side: usize) -> EditorNotificationPanel {
    let text = "Safe mode, limited functionality. Trust the project to access full IDE functionality.";
    EditorNotificationPanel::new(format!("untrusted-project-banner-{side}"), Status::Warning, text)
        .link("Trust project\u{2026}", move |_, window, cx| confirm_loading(root.clone(), window, cx))
        .unported_link("Read more")
}

type Answered = Box<dyn FnOnce(Choice, bool, &mut App)>;

/// `TrustedProjectStartupDialog`.
struct StartupDialog {
    title: SharedString,
    /// The folder the project is in, offered to be trusted as a whole.
    location: Option<PathBuf>,
    trust_all: bool,
    answered: Option<Answered>,
    focus_handle: FocusHandle,
    /// The title and the message, which take the focus too (`isFocusable`), the check box and the
    /// buttons in the order they show.
    texts: [FocusHandle; 2],
    check_box: FocusHandle,
    buttons: [FocusHandle; 3],
}

/// Where everything goes, top to bottom.
struct Layout {
    title_top: f32,
    message_top: f32,
    check_box_top: f32,
    buttons_top: f32,
    height: f32,
}

fn text_x() -> f32 {
    BORDER + ICON + HORIZONTAL_GAP
}

/// The texts' width: the panel's less the icon's column.
fn text_width() -> f32 {
    PANEL_WIDTH - ICON - HORIZONTAL_GAP
}

/// The title in `JBFont.h4`, a pixel bigger than the label font and bold.
fn title_run(title: &SharedString, cx: &App) -> (Vec<Run>, Pixels) {
    let theme = cx.theme();
    let font = gpui::Font { weight: FontWeight::BOLD, ..jolt_ui::fonts::ui_font(&theme.ui_font_family) };
    (vec![Run::new(title.clone(), font, theme.color_or("Label.foreground", 0xD1D3D9))], theme.ui_font_size + px(1.))
}

fn message_run(cx: &App) -> (Vec<Run>, Pixels) {
    let theme = cx.theme();
    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
    (vec![Run::new(TEXT, font, theme.color_or("Label.foreground", 0xD1D3D9))], theme.ui_font_size)
}

fn layout(title: &SharedString, check_box: bool, cx: &App) -> Layout {
    let height = |(runs, size): (Vec<Run>, Pixels)| wrapped_text::height(&wrapped_text::layout(&runs, text_width(), size, true, cx, cx));
    let title_top = BORDER + VERTICAL_GAP;
    let message_top = title_top + height(title_run(title, cx)) + 2. * VERTICAL_GAP;
    let mut bottom = message_top + height(message_run(cx));
    // The check box is placed by what shows of it, without its insets (`visualPaddings`).
    let check_box_top = bottom + 2. * VERTICAL_GAP - checkbox::INSETS.0;
    if check_box {
        bottom = check_box_top + checkbox::HEIGHT - checkbox::INSETS.2;
    }
    let bottom = bottom.max(title_top + ICON) + VERTICAL_GAP;
    let buttons_top = bottom + SOUTH_TOP;
    Layout { title_top, message_top, check_box_top, buttons_top, height: buttons_top + button::height(cx) + BORDER_AFTER_BUTTONS }
}

/// `NioFiles.getFileName`: the folder's name, or the path of one without a name.
fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned())
}

/// The check box's text (`untrusted.project.warning.trust.location.checkbox`), and the part of it
/// in bold.
fn check_box_text(location: &Path) -> (String, Range<usize>) {
    let name = format!("'{}'", shorten_text_with_symbol(&file_name(location), CHECK_BOX_NAME, 0, "\u{2026}"));
    let before = "Trust all projects in ";
    (format!("{before}{name} folder"), before.len()..before.len() + name.len())
}

/// Where the pointer shows the folder's path over a check box `width` wide, across it
/// (`TooltipMouseAdapter`): over the quoted name, going by the character at the pointer as if all
/// were as wide, in a text measured in the label font.
fn tooltip_range(text: &str, name: Range<usize>, width: f32, text_width: f32) -> Range<f32> {
    let left = width - text_width - (checkbox::INSETS.1 + checkbox::INSETS.3);
    let character = text_width / text.encode_utf16().count() as f32;
    let index = |byte: usize| text[..byte].encode_utf16().count() as f32;
    // `ceil(x / character)` from the first quote's index to the last one's.
    let (first, last) = (index(name.start), index(name.end) - 1.);
    left + (first - 1.) * character..left + last * character
}

impl StartupDialog {
    fn show(
        root: PathBuf,
        parent: Option<Bounds<Pixels>>,
        focus: bool,
        answered: impl FnOnce(Choice, bool, &mut App) + 'static,
        cx: &mut App,
    ) {
        // `untrusted.project.open.dialog.title`.
        let title = SharedString::from(format!("Trust and Open Project '{}'?", file_name(&root)));
        let location = trusted_projects::offered_location(&root).map(Path::to_owned);
        // The south panel can be wider than the panel above it.
        let labels = Self::labels(None);
        let buttons = labels.iter().map(|label| Button::width(label, cx, cx)).sum::<f32>() + 2. * BUTTON_GAP;
        let width = BORDER + PANEL_WIDTH.max(button::HELP_SIZE + buttons) + BORDER_AFTER_BUTTONS;
        let window_size = size(px(width), px(layout(&title, location.is_some(), cx).height));
        let answered: Answered = Box::new(answered);
        let build = move |window: &mut Window, cx: &mut App| {
            let dialog = cx.new(|cx| Self {
                title,
                location,
                trust_all: false,
                answered: Some(answered),
                focus_handle: cx.focus_handle(),
                texts: std::array::from_fn(|_| cx.focus_handle().tab_stop(true)),
                check_box: cx.focus_handle(),
                buttons: std::array::from_fn(|_| cx.focus_handle()),
            });
            let first = Self::shown(CHOICES).iter().position(|choice| *choice == FIRST_FOCUS).unwrap_or(0);
            let button = dialog.read(cx).buttons[first].clone();
            window.focus(&button, cx);
            dialog
        };
        let task = alert_dialog::open_window(window_size, parent, focus, build, cx);
        cx.spawn(async move |_| {
            if let Err(error) = task.await {
                log::error!("cannot ask whether the project is trusted: {error:#}");
            }
        })
        .detach();
    }

    /// The buttons' texts in the order they show, reversed on macOS (`sortActionsOnMac`), the
    /// first one's for `trusted`, the folder whose projects are to be trusted, if any.
    fn labels(trusted: Option<&Path>) -> [SharedString; 3] {
        let trust = match trusted {
            Some(location) => {
                format!("Trust '{}' Folder", shorten_text_with_symbol(&file_name(location), BUTTON_NAME, 0, "\u{2026}")).into()
            }
            None => TRUST.into(),
        };
        Self::shown([trust, PREVIEW.into(), DONT_OPEN.into()])
    }

    /// The buttons' values in the order they show.
    fn shown<T>(mut values: [T; 3]) -> [T; 3] {
        if cfg!(target_os = "macos") {
            values.reverse();
        }
        values
    }

    fn close(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(answered) = self.answered.take() {
            answered(choice, self.trust_all, cx);
        }
        window.remove_window();
    }

    /// The check box with the tooltip over the folder's name.
    fn render_check_box(&self, location: &Path, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (text, name) = check_box_text(location);
        let width = CheckBox::width_with_bold(&text, name.clone(), window, cx);
        let font = jolt_ui::fonts::ui_font(&cx.theme().ui_font_family);
        let plain = java_text_width(&text, &font, cx.theme().ui_font_size, window);
        let over = tooltip_range(&text, name.clone(), width, plain);
        let this = cx.weak_entity();
        let check_box = CheckBox::new("trust-location", text, self.trust_all).bold(name).focus_handle(self.check_box.clone()).on_toggle(
            move |checked, _, cx| {
                this.update(cx, |this, cx| {
                    this.trust_all = checked;
                    cx.notify();
                })
                .ok();
            },
        );
        let area = div().id("trust-location-name").absolute().top_0().left(px(over.start)).w(px(over.end - over.start)).h_full();
        let path = SharedString::from(location.display().to_string());
        div().relative().child(check_box).child(HelpTooltip::new(path).install_on(area, "trust-location-name", window, cx))
    }
}

impl Render for StartupDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = layout(&self.title, self.location.is_some(), cx);
        let check_box = self.location.clone().map(|location| {
            alert_dialog::not_draggable(div())
                .absolute()
                .left(px(text_x() - checkbox::INSETS.1))
                .top(px(layout.check_box_top))
                .child(self.render_check_box(&location, window, cx))
        });
        let labels = Self::labels(self.location.as_deref().filter(|_| self.trust_all));
        let choices = Self::shown(CHOICES);
        let buttons = labels.into_iter().zip(choices).enumerate().map(|(index, (label, choice))| {
            alert_dialog::not_draggable(div()).flex_none().child(
                Button::new(("trust-button", index), label)
                    .focus_handle(self.buttons[index].clone())
                    .default_button(choice == Choice::TrustAndOpen)
                    .on_click(cx.listener(move |this, _, window, cx| this.close(choice, window, cx))),
            )
        });
        let buttons =
            div().absolute().right(px(BORDER_AFTER_BUTTONS)).top(px(layout.buttons_top)).flex().gap(px(BUTTON_GAP)).children(buttons);
        let help = alert_dialog::not_draggable(div())
            .absolute()
            .left(px(BORDER))
            .top(px(layout.buttons_top + (button::height(cx) - button::HELP_SIZE) / 2.))
            .child(jolt_ui::unported::wrap(HelpButton::new("trust-help"), true));
        let theme = cx.theme();
        let text = |id: &'static str, (runs, size): (Vec<Run>, Pixels), top: f32, focus: &FocusHandle| {
            alert_dialog::not_draggable(div()).absolute().left(px(text_x())).top(px(top)).child(
                WrappedText::new(runs, text_width(), size)
                    .break_words()
                    .selectable(Selectable { focus_handle: Some(focus.clone()), ..Selectable::new(id, SelectableKind::EditorPane) }),
            )
        };
        let texts = [
            text("trust-title", title_run(&self.title, cx), layout.title_top, &self.texts[0]),
            text("trust-message", message_run(cx), layout.message_top, &self.texts[1]),
        ];
        div()
            .key_context(alert_dialog::KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &CancelAlert, window, cx| this.close(Choice::Cancel, window, cx)))
            .on_action(cx.listener(|this, _: &jolt_ui::dialog::ConfirmDialog, window, cx| this.close(Choice::TrustAndOpen, window, cx)))
            .on_action(cx.listener(|this, _: &FocusPreviousButton, window, cx| {
                alert_dialog::focus_button(&this.buttons, false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusNextButton, window, cx| alert_dialog::focus_button(&this.buttons, true, window, cx)))
            .on_action(|_: &FocusNextComponent, window, cx| window.focus_next(cx))
            .on_action(|_: &FocusPreviousComponent, window, cx| window.focus_prev(cx))
            .on_modifiers_changed(|_, window, cx| jolt_ui::mnemonic::keys_changed(window, cx))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if jolt_ui::dialog::closes_window(&event.keystroke, cx) {
                    cx.stop_propagation();
                    this.close(Choice::Cancel, window, cx);
                }
            }))
            .size_full()
            .relative()
            .bg(theme.color_or("Panel.background", 0x191A1C))
            .font(jolt_ui::fonts::ui_font(&theme.ui_font_family))
            .child(alert_dialog::drag_area())
            .child(
                alert_dialog::not_draggable(div())
                    .absolute()
                    .left(px(BORDER))
                    .top(px(layout.title_top))
                    .child(jolt_ui::icon(AlertIcon::Warning.path()).size(px(ICON))),
            )
            .children(texts)
            .children(check_box)
            .child(help)
            .child(buttons)
            .children(alert_dialog::window_border(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_folder_names_are_shortened() {
        let long = Path::new("/home/a-folder-with-a-name-well-past-forty-characters-long");
        let (text, name) = check_box_text(long);
        assert_eq!(&text[name], "'a-folder-with-a-name-well-past-forty-ch\u{2026}'");
        let labels = StartupDialog::labels(Some(long));
        assert!(labels.contains(&SharedString::from("Trust 'a-folder-with-a-n\u{2026}' Folder")), "{labels:?}");
    }

    #[test]
    fn the_root_folder_is_named_by_its_path() {
        assert_eq!(check_box_text(Path::new("/")).0, "Trust all projects in '/' folder");
    }

    #[test]
    fn the_tooltip_shows_over_the_quoted_name() {
        // Ten pixels a character, 28 before the text and none lost to bold.
        let (text, name) = check_box_text(Path::new("/x/ab"));
        let text_width = text.len() as f32 * 10.;
        let range = tooltip_range(&text, name.clone(), 28. + text_width, text_width);
        assert_eq!(range, 24. + (name.start as f32 - 1.) * 10. ..24. + (name.end as f32 - 1.) * 10.);
    }
}
