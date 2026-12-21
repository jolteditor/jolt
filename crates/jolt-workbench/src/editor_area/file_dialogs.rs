// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/ConflictResolverDialog.java
// - platform/platform-impl/src/com/intellij/openapi/fileEditor/impl/FileDocumentManagerImpl.java (the Cannot Save Files dialog)
// - platform/platform-api/src/com/intellij/openapi/ui/DialogBuilder.java

//! The dialogs of saving and reloading files: the file cache conflict (`ConflictResolverDialog`)
//! and the errors of a save (`FileDocumentManagerImpl`'s Cannot Save Files).

use gpui::{
    App, AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement, Render, SharedString, Size, Styled, Window, div, px,
    size,
};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper};
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::{ActiveTheme, FontMetrics};

/// `AllIcons.General.QuestionDialog` (`Messages.getQuestionIcon`), 28 pixels in the New UI.
const QUESTION_ICON: f32 = 28.;
/// `JLabel`'s default `iconTextGap`.
const ICON_TEXT_GAP: f32 = 4.;

/// What the conflict dialog ended with (`MemoryDiskConflictResolver.DialogResult`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ConflictChoice {
    LoadFileSystemChanges,
    KeepMemoryChanges,
}

/// `ConflictResolverDialog`'s center panel: `new JLabel(message, Messages.getQuestionIcon(),
/// SwingConstants.CENTER)`, the icon, the label's gap and the text on one line, both centered on
/// the label's height.
struct ConflictMessage {
    message: SharedString,
}

impl ConflictMessage {
    fn preferred_size(&self, window: &Window, cx: &App) -> Size<f32> {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let text = f32::from(java_string_width(&self.message, &font, theme.ui_font_size, window));
        size(QUESTION_ICON + ICON_TEXT_GAP + text, QUESTION_ICON.max(metrics.height as f32))
    }
}

impl Render for ConflictMessage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let height = self.preferred_size(window, cx).height as i32;
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        // `layoutCompoundLabel`: the icon and the text each centered on the label's height, the
        // heights halved as integers.
        let icon_top = height / 2 - QUESTION_ICON as i32 / 2;
        let baseline = metrics.label_baseline(0, height);
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(icon_top as f32))
                    .child(jolt_ui::icon("expui/general/questionDialog.svg").size(px(QUESTION_ICON))),
            )
            .child(
                div()
                    .absolute()
                    .left(px(QUESTION_ICON + ICON_TEXT_GAP))
                    .top(metrics.top_for_baseline(baseline))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .text_color(theme.color_or("Label.foreground", 0xD1D3D9))
                    .child(self.message.clone()),
            )
    }
}

/// The south panel's buttons in the order `DialogWrapper` lays them out: `createActions` gives the
/// builder's actions in the order they were added, and macOS sorts them by `MAC_ACTION_ORDER`
/// (Cancel's -10, a plain action's 0, OK's `DEFAULT_ACTION_ORDER`), keeping the order of equals.
/// Each is the button's text and its index among the actions as added.
fn south_order(actions: &[(&'static str, i32)]) -> Vec<(&'static str, usize)> {
    let mut order: Vec<(&'static str, usize)> = actions.iter().enumerate().map(|(index, (text, _))| (*text, index)).collect();
    if cfg!(target_os = "macos") {
        order.sort_by_key(|&(_, index)| actions[index].1);
    }
    order
}

/// `DialogWrapper.DEFAULT_ACTION_ORDER` and the Cancel action's `MAC_ACTION_ORDER`.
const OK_ORDER: i32 = 100;
const CANCEL_ORDER: i32 = -10;

/// `ConflictResolverDialog.askReloadFromDisk`: the file cache conflict for `path` (its
/// presentable URL), whose document `editor` shows and whose disk text is `disk`. Load File
/// System Changes is OK, Keep Memory Changes Cancel; Show Difference compares the file system's
/// content with the document's, and saving the memory content there keeps it.
pub(super) fn ask_reload_from_disk(
    path: &str,
    disk: String,
    editor: Option<Entity<jolt_editor::Editor>>,
    window: &mut Window,
    on_close: impl FnOnce(ConflictChoice, &mut App) + 'static,
    cx: &mut App,
) {
    // UIBundle: `file.cache.conflict.message.text`, the buttons' texts.
    let content = ConflictMessage { message: format!("Changes have been made to '{path}' in memory and on disk.").into() };
    let content_size = content.preferred_size(window, cx);
    const LOAD: usize = 0;
    const SHOW_DIFFERENCE: usize = 2;
    let actions = [("Load File System Changes", OK_ORDER), ("Keep Memory Changes", CANCEL_ORDER), ("Show Difference", 0)];
    let order = south_order(&actions);
    let buttons =
        order.iter().map(|&(text, index)| if index == LOAD { DialogButton::default(text) } else { DialogButton::new(text) }).collect();
    let action_at = std::rc::Rc::new(order.iter().map(|&(_, index)| index).collect::<Vec<_>>());
    let diff_title = format!("File Cache Conflict {path}");
    let shown = action_at.clone();
    let before_close: std::rc::Rc<jolt_ui::dialog::CloseCheck> = std::rc::Rc::new(move |result, window, cx| {
        let DialogResult::Button(button) = result else { return true };
        if shown[button] != SHOW_DIFFERENCE {
            return true;
        }
        if let Some(editor) = &editor {
            show_difference(&diff_title, disk.clone(), editor, window, cx);
        }
        false
    });
    let options = DialogOptions {
        content_border: true,
        south_additional: None,
        do_not_ask: None,
        left_buttons: Vec::new(),
        pack: None,
        title: "File Cache Conflict".into(),
        content: cx.new(|_| content).into(),
        content_size,
        content_min_size: None,
        buttons,
        // `setHelpId("reference.dialogs.fileCacheConflict")`.
        help: true,
        focus: None,
        error: None,
        before_close: Some(before_close),
    };
    DialogWrapper::open(
        options,
        window,
        move |result, cx| {
            let load = matches!(result, DialogResult::Button(button) if action_at[button] == LOAD);
            on_close(if load { ConflictChoice::LoadFileSystemChanges } else { ConflictChoice::KeepMemoryChanges }, cx);
        },
        cx,
    );
}

/// Show Difference's dialog: a `SimpleDiffRequest` of the file system's content and the
/// document's in a `DiffRequestPanel` (Go to Source disabled), Save Memory Content as OK; it
/// closes the conflict dialog as Keep Memory Changes.
fn show_difference(title: &str, disk: String, editor: &Entity<jolt_editor::Editor>, window: &mut Window, cx: &mut App) {
    let titles = ["File system content".to_owned(), "Memory content".to_owned()];
    let diff = cx.new(|cx| crate::clipboard_diff::ClipboardDiff::request(title.to_owned(), titles, disk, editor, window, cx));
    // `DiffRequestProcessor`'s panel: at least `DiffUtil.getDefaultDiffPanelSize`.
    let content_size = size(400., 200.);
    let actions = [("Save Memory Content", OK_ORDER), ("Cancel", CANCEL_ORDER)];
    let order = south_order(&actions);
    let save_at = order.iter().position(|&(_, index)| index == 0);
    let buttons =
        order.iter().map(|&(text, index)| if index == 0 { DialogButton::default(text) } else { DialogButton::new(text) }).collect();
    let conflict = window.window_handle();
    let options = DialogOptions {
        content_border: true,
        south_additional: None,
        do_not_ask: None,
        left_buttons: Vec::new(),
        pack: None,
        title: title.to_owned().into(),
        content: diff.into(),
        content_size,
        content_min_size: None,
        buttons,
        help: false,
        focus: None,
        error: None,
        before_close: None,
    };
    DialogWrapper::open(
        options,
        window,
        move |result, cx| {
            if Some(result) == save_at.map(DialogResult::Button) {
                cx.defer(move |cx| {
                    _ = conflict.update(cx, |_, window, cx| DialogWrapper::close_window(DialogResult::Cancel, window, cx));
                });
            }
        },
        cx,
    );
}

/// The Cannot Save Files dialog's center panel: a `BorderLayout` 5 pixels apart, the message
/// above a non-editable `JTextPane` of the errors, one a line, in a `JBScrollPane` whose vertical
/// bar always shows.
struct SaveFailures {
    errors: Vec<SharedString>,
}

/// `BasicLookAndFeel`'s `TextPane.margin`, which IntelliJ keeps.
const TEXT_PANE_MARGIN: f32 = 3.;
/// The `BorderLayout`'s vertical gap.
const LAYOUT_GAP: f32 = 5.;
/// `area.setMinimumSize(…, 50)`.
const AREA_MIN_HEIGHT: f32 = 50.;
const MESSAGE: &str = "Following errors occurred on attempt to save files:";

impl SaveFailures {
    fn preferred_size(&self, window: &Window, cx: &App) -> Size<f32> {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let width = |text: &str| f32::from(java_string_width(text, &font, theme.ui_font_size, window));
        let text = self.errors.iter().map(|error| width(error)).fold(0., f32::max);
        // `IdeBorderFactory.createBorder()` around the scroll pane: a pixel each side.
        let area_width = text + 2. * TEXT_PANE_MARGIN + 2.;
        let area_height = (self.errors.len() as f32 * metrics.height as f32 + 2. * TEXT_PANE_MARGIN + 2.).max(AREA_MIN_HEIGHT);
        size(width(MESSAGE).max(area_width), metrics.height as f32 + LAYOUT_GAP + area_height)
    }
}

impl Render for SaveFailures {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let foreground = theme.color_or("Label.foreground", 0xD1D3D9);
        let text = |content: SharedString, top: i32| {
            div()
                .absolute()
                .left(px(TEXT_PANE_MARGIN))
                .top(metrics.top_for_baseline(top + metrics.ascent))
                .line_height(metrics.line_height())
                .whitespace_nowrap()
                .text_color(foreground)
                .child(content)
        };
        let area_top = metrics.height as f32 + LAYOUT_GAP;
        div().relative().size_full().child(text(MESSAGE.into(), 0).left_0()).child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(area_top))
                .bottom_0()
                .border_1()
                .border_color(theme.color_or("Borders.color", 0x393B40))
                .bg(theme.color_or("TextPane.background", 0x1E1F22))
                .children(
                    self.errors
                        .iter()
                        .enumerate()
                        .map(|(line, error)| text(error.clone(), TEXT_PANE_MARGIN as i32 + line as i32 * metrics.height)),
                ),
        )
    }
}

/// `FileDocumentManagerImpl.handleErrorsOnSave`: the errors of a save, and a choice to revert the
/// documents that failed to the files' contents (its OK, not the default). The project's own
/// saves show Revert Changes and Close.
pub(super) fn show_save_failures(errors: Vec<String>, window: &mut Window, on_revert: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    let content = SaveFailures { errors: errors.into_iter().map(SharedString::from).collect() };
    let content_size = content.preferred_size(window, cx);
    let actions = [("Revert Changes", OK_ORDER), ("Close", CANCEL_ORDER)];
    let order = south_order(&actions);
    let revert_at = order.iter().position(|&(_, index)| index == 0);
    let options = DialogOptions {
        content_border: true,
        south_additional: None,
        do_not_ask: None,
        left_buttons: Vec::new(),
        pack: None,
        title: "Cannot Save Files".into(),
        content: cx.new(|_| content).into(),
        content_size,
        content_min_size: None,
        // `myOKAction.putValue(DEFAULT_ACTION, null)`: no default button.
        buttons: order.iter().map(|&(text, _)| DialogButton::new(text)).collect(),
        help: false,
        focus: None,
        error: None,
        before_close: None,
    };
    DialogWrapper::open(
        options,
        window,
        move |result, cx| {
            if Some(result) == revert_at.map(DialogResult::Button) {
                on_revert(cx);
            }
        },
        cx,
    );
}
