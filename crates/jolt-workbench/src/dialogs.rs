// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/refactoring/safeDelete/SafeDeleteDialog.java
// - platform/lang-impl/src/com/intellij/ide/util/DeleteUtil.kt (generateSafeDeleteWarningMessage)
// - platform/lang-impl/src/com/intellij/ide/util/DeleteHandler.java
// - platform/platform-util-io/src/com/intellij/util/io/TrashBin.java
// - platform/lang-api/src/com/intellij/refactoring/util/RefactoringMessageDialog.java

//! The IDE's dialogs for files.

use std::path::PathBuf;

use gpui::{
    App, AppContext as _, Context, FontWeight, IntoElement, ParentElement, Render, SharedString, Size, Styled, Window, div, px, size,
};
use jolt_ui::checkbox::{self, CheckBox};
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::{ActiveTheme, FontMetrics};

/// `SafeDeleteDialog`'s north panel: the warning, then "Safe delete" and "Search in comments and
/// strings", each in a cell with insets (4, 8), the check boxes' without a bottom inset.
pub(crate) struct SafeDeleteContent {
    message: SharedString,
    /// `RefactoringSettings.SAFE_DELETE_WHEN_DELETE` and `SAFE_DELETE_SEARCH_IN_COMMENTS`.
    safe_delete: bool,
    search_in_comments: bool,
}

/// The cells' insets (`JBInsets.create(4, 8)`).
const CELL_X: f32 = 8.;
const CELL_Y: f32 = 4.;
/// The warning's `JLabel` height: the font's.
const SAFE_DELETE: &str = "Safe delete (with usage search)";
const SEARCH_IN_COMMENTS: &str = "Search in comments and strings";

impl SafeDeleteContent {
    /// The dialog for deleting `paths` (`DeleteUtil.generateSafeDeleteWarningMessage`): "Delete
    /// file "name"?" for one file or folder.
    pub fn new(paths: &[PathBuf]) -> Self {
        let message = match paths {
            [path] => {
                let kind = if path.is_dir() { "directory" } else { "file" };
                let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                format!("Delete {kind} \"{name}\"?")
            }
            _ => format!("Delete {} files?", paths.len()),
        };
        Self { message: message.into(), safe_delete: true, search_in_comments: true }
    }

    /// The panel's preferred size (`GridBagLayout`): the widest row with its insets, the rows'
    /// heights with theirs.
    pub fn preferred_size(&self, window: &Window, cx: &App) -> Size<f32> {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let label = f32::from(java_string_width(&self.message, &font, theme.ui_font_size, window));
        let boxes = CheckBox::width(SAFE_DELETE, window, cx).max(CheckBox::width(SEARCH_IN_COMMENTS, window, cx));
        let width = label.max(boxes) + 2. * CELL_X;
        let height = (CELL_Y + metrics.height as f32 + CELL_Y) + 2. * (CELL_Y + checkbox::HEIGHT);
        size(width, height)
    }
}

impl Render for SafeDeleteContent {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let label_height = metrics.height;
        let first = CELL_Y + label_height as f32 + CELL_Y + CELL_Y;
        let second = first + checkbox::HEIGHT + CELL_Y;
        let safe_delete = self.safe_delete;
        let search = self.search_in_comments;
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .absolute()
                    .left(px(CELL_X))
                    .top(metrics.top_for_baseline(metrics.label_baseline(CELL_Y as i32, label_height)))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .text_color(theme.color_or("Label.foreground", 0xD1D3D9))
                    .child(self.message.clone()),
            )
            .child(div().absolute().left(px(CELL_X)).top(px(first)).child(
                // The usage search behind them isn't ported: delete always trashes the files.
                CheckBox::new("safe-delete", SAFE_DELETE, safe_delete).unported().on_toggle({
                    let this = cx.weak_entity();
                    move |checked, _, cx| {
                        this.update(cx, |this, cx| {
                            this.safe_delete = checked;
                            cx.notify();
                        })
                        .ok();
                    }
                }),
            ))
            .child(
                // `StateRestoringCheckBox`: unselectable while safe delete is off.
                div().absolute().left(px(CELL_X)).top(px(second)).child(
                    CheckBox::new("search-in-comments", SEARCH_IN_COMMENTS, search && safe_delete)
                        .enabled(safe_delete)
                        .unported()
                        .on_toggle({
                            let this = cx.weak_entity();
                            move |checked, _, cx| {
                                this.update(cx, |this, cx| {
                                    this.search_in_comments = checked;
                                    cx.notify();
                                })
                                .ok();
                            }
                        }),
                ),
            )
    }
}

/// `DeleteHandler.deletePsiElement` for files: to the system's trash (`GeneralSettings.isDeletingToBin`,
/// on by default), or deleted where there is none.
pub(crate) fn delete_files(paths: &[PathBuf]) {
    let context = trash_context();
    for path in paths {
        if let Err(error) = context.delete(path) {
            log::warn!("cannot move {} to the trash ({error}); deleting it", path.display());
            let result = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
            if let Err(error) = result {
                log::error!("cannot delete {}: {error}", path.display());
            }
        }
    }
}

/// The system's trash (`TrashBin`: `java.awt.Desktop.moveToTrash`, which on macOS asks
/// `NSFileManager`, not Finder, whose automation needs the user's leave).
fn trash_context() -> trash::TrashContext {
    #[allow(unused_mut)]
    let mut context = trash::TrashContext::default();
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        context.set_delete_method(DeleteMethod::NsFileManager);
    }
    context
}

/// The icon `RefactoringMessageDialog` shows for an error (`OptionPane.errorIcon`), and its gap.
pub(crate) const MESSAGE_ICON: f32 = 28.;
const MESSAGE_GAP: f32 = 10.;

/// `RefactoringMessageDialog`'s north panel: the icon, then the message's lines (`MultiLineLabelUI`)
/// centered beside it.
struct RefactoringMessage {
    lines: Vec<SharedString>,
}

impl RefactoringMessage {
    fn preferred_size(&self, window: &Window, cx: &App) -> Size<f32> {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        let text = self.lines.iter().map(|line| f32::from(java_string_width(line, &font, theme.ui_font_size, window))).fold(0., f32::max);
        size(MESSAGE_ICON + MESSAGE_GAP + text, MESSAGE_ICON.max((metrics.height as usize * self.lines.len()) as f32))
    }
}

impl Render for RefactoringMessage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let height = self.preferred_size(window, cx).height;
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        // The label fills the panel's height, its lines centered in it as Swing centers.
        let text_height = metrics.height * self.lines.len() as i32;
        let top = (height as i32 - text_height) / 2;
        div()
            .relative()
            .size_full()
            .child(div().absolute().left_0().top_0().child(jolt_ui::icon("expui/general/errorDialog.svg").size(px(MESSAGE_ICON))))
            .children(self.lines.iter().enumerate().map(|(index, line)| {
                div()
                    .absolute()
                    .left(px(MESSAGE_ICON + MESSAGE_GAP))
                    .top(metrics.top_for_baseline(top + index as i32 * metrics.height + metrics.ascent))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .text_color(theme.color_or("Label.foreground", 0xD1D3D9))
                    .child(line.clone())
            }))
    }
}

/// `CommonRefactoringUtil.showErrorMessage`: a refactoring that cannot go on says why.
pub(crate) fn show_refactoring_error(title: &str, message: String, window: &mut Window, cx: &mut App) {
    let content = RefactoringMessage { lines: message.lines().map(|line| SharedString::from(line.to_owned())).collect() };
    let content_size = content.preferred_size(window, cx);
    let options = jolt_ui::dialog::DialogOptions {
        content_border: true,
        south_additional: None,
        do_not_ask: None,
        left_buttons: Vec::new(),
        pack: None,
        title: title.to_owned().into(),
        content: cx.new(|_| content).into(),
        content_size,
        content_min_size: None,
        buttons: vec![jolt_ui::dialog::DialogButton::default("OK")],
        help: true,
        focus: None,
        error: None,
        before_close: None,
    };
    jolt_ui::dialog::DialogWrapper::open(options, window, |_, _| {}, cx);
}
