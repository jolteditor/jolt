// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/refactoring/safeDelete/SafeDeleteDialog.java
// - platform/lang-impl/src/com/intellij/ide/util/DeleteUtil.kt
// - platform/lang-impl/src/com/intellij/ide/util/DeleteTypeDescriptionLocation.java
// - platform/lang-impl/src/com/intellij/ide/util/DeleteHandler.java
// - platform/platform-util-io/src/com/intellij/util/io/TrashBin.java
// - platform/lang-api/src/com/intellij/refactoring/util/RefactoringMessageDialog.java

//! The IDE's dialogs for files.

use gpui::{
    App, AppContext as _, Context, FontWeight, IntoElement, ParentElement, Render, SharedString, Size, Styled, Window, div, px, size,
};
use jolt_ui::checkbox::{self, CheckBox};
use jolt_ui::multi_line_label::MultiLineLabel;
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::wrapped_text;
use jolt_ui::{ActiveTheme, FontMetrics};
use jolt_util::machine_path::MachinePathBuf;

use crate::editor_area::Kinds;

/// `DeleteUtil.generateSafeDeleteWarningMessage`: "Delete file "name"?", or how many of each kind.
fn delete_question(paths: &[MachinePathBuf], there: &Kinds) -> String {
    // `DeleteTypeDescriptionLocation`.
    let kinds = [("file", "files"), ("directory", "directories"), ("symlink", "symlinks")];
    let kind = |path: &MachinePathBuf| match path {
        path if there.is_link(path) => 2,
        path if there.is_folder(path) => 1,
        _ => 0,
    };
    if let [path] = paths {
        return format!("Delete {} \"{}\"?", kinds[kind(path)].0, path.file_name().unwrap_or_default().to_string_lossy());
    }
    // The order of `generateSafeDeleteWarningMessage`'s hash map: files or directories first, whichever are among the paths first.
    let mut order: Vec<usize> = Vec::new();
    for kind in paths.iter().map(kind) {
        if !order.contains(&kind) {
            order.push(kind);
        }
    }
    order.sort_by_key(|index| *index == 2);
    let part = |index: usize| {
        let count = paths.iter().filter(|path| kind(path) == index).count();
        format!("{count} {}", if count == 1 { kinds[index].0 } else { kinds[index].1 })
    };
    format!("Delete {}?", order.into_iter().map(part).collect::<Vec<_>>().join(" and "))
}

/// What is asked before deleting folders, for which there is no safe delete (`DeleteUtil.generateDeleteWarningMessage`); none if
/// there is no folder among `paths`.
pub(crate) fn delete_folders_question(paths: &[MachinePathBuf], there: &Kinds) -> Option<String> {
    if !paths.iter().any(|path| there.is_folder(path)) {
        return None;
    }
    let question = delete_question(paths, there);
    let Some(folder) = paths.iter().find(|path| there.is_folder(path) && !there.is_link(path)) else { return Some(question) };
    let place = match paths {
        [_] => format!("\"{}\"", folder.file_name().unwrap_or_default().to_string_lossy()),
        _ => "the selected directory(s)".to_owned(),
    };
    // IdeBundle `warning.delete.all.files.and.subdirectories`.
    let warning = format!("All files and subdirectories in {place} will be deleted.\nYou might not be able to fully undo this operation!");
    Some(format!("{question}\n{warning}"))
}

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
const SAFE_DELETE: &str = "Sa\u{1B}fe delete (with usage search)";
const SEARCH_IN_COMMENTS: &str = "Search in \u{1B}comments and strings";

impl SafeDeleteContent {
    /// The dialog for deleting files.
    pub fn new(paths: &[MachinePathBuf], there: &Kinds) -> Self {
        Self { message: delete_question(paths, there).into(), safe_delete: true, search_in_comments: true }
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

/// `Messages.showDialog` with the error icon, the first of `options` being the default. `answered` gets which was chosen.
pub(crate) fn show_error(
    title: &str,
    message: String,
    options: &[&str],
    window: &Window,
    answered: impl FnOnce(Option<usize>, &mut App) + 'static,
    cx: &mut App,
) {
    let options = jolt_ui::alert_dialog::AlertOptions {
        title: title.to_owned().into(),
        message: message.into(),
        options: options.iter().map(|option| option.to_string().into()).collect(),
        default: 0,
        icon: jolt_ui::alert_dialog::AlertIcon::Error,
        do_not_ask: None,
        help: None,
    };
    jolt_ui::alert_dialog::AlertDialog::show(options, window, answered, cx);
}

/// The icon `RefactoringMessageDialog` shows for an error (`OptionPane.errorIcon`), and its gap.
pub(crate) const MESSAGE_ICON: f32 = 28.;
const MESSAGE_GAP: f32 = 10.;

/// A `JLabel` with an icon and HTML beside it, for a dialog, and its size.
pub(crate) fn icon_message(
    image: jolt_ui::alert_dialog::AlertIcon,
    html: &str,
    window: &Window,
    cx: &mut App,
) -> (gpui::AnyView, Size<f32>) {
    let theme = cx.theme();
    let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
    let color = theme.color_or("Label.foreground", 0xD1D3D9);
    let bold = gpui::Font { weight: FontWeight::BOLD, ..font.clone() };
    let style = jolt_ui::html::HtmlStyle { font, bold, color, link: color };
    let runs: Vec<_> = jolt_ui::html::runs(html, &style).into_iter().map(|run| run.run).collect();
    let text_size = theme.ui_font_size;
    let width = wrapped_text::natural_width(&runs, text_size, window, cx);
    let height = wrapped_text::height(&wrapped_text::layout(&runs, width, text_size, false, window, cx));
    let content_size = size(MESSAGE_ICON + MESSAGE_GAP + width, height.max(MESSAGE_ICON));
    let content = IconMessage { image: image.path(), runs, text: size(width, height), height: content_size.height };
    (cx.new(|_| content).into(), content_size)
}

struct IconMessage {
    image: &'static str,
    runs: Vec<wrapped_text::Run>,
    text: Size<f32>,
    height: f32,
}

impl Render for IconMessage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // `layoutCompoundLabel`: each centered, the heights halved as integers.
        let top = |own: f32| px((self.height as i32 / 2 - own as i32 / 2) as f32);
        let text = wrapped_text::WrappedText::new(self.runs.clone(), self.text.width, cx.theme().ui_font_size);
        div()
            .relative()
            .size_full()
            .child(div().absolute().left_0().top(top(MESSAGE_ICON)).child(jolt_ui::icon(self.image).size(px(MESSAGE_ICON))))
            .child(div().absolute().left(px(MESSAGE_ICON + MESSAGE_GAP)).top(top(self.text.height)).child(text))
    }
}

/// `RefactoringMessageDialog`'s north panel: the icon, then the message's lines (`MultiLineLabelUI`)
/// centered beside it.
struct RefactoringMessage {
    text: MultiLineLabel,
}

impl RefactoringMessage {
    fn preferred_size(&self, window: &Window, cx: &App) -> Size<f32> {
        let text = self.text.preferred_size(window, cx);
        size(MESSAGE_ICON + MESSAGE_GAP + text.width, MESSAGE_ICON.max(text.height))
    }
}

impl Render for RefactoringMessage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let height = self.preferred_size(window, cx).height;
        // The label fills the panel's height, its lines centered in it as Swing centers.
        let top = (height as i32 - self.text.preferred_size(window, cx).height as i32) / 2;
        let icon_top = ((height - MESSAGE_ICON) / 2.).floor();
        div()
            .relative()
            .size_full()
            .child(div().absolute().left_0().top(px(icon_top)).child(jolt_ui::icon("expui/general/errorDialog.svg").size(px(MESSAGE_ICON))))
            .child(div().absolute().left(px(MESSAGE_ICON + MESSAGE_GAP)).top(px(top as f32)).child(self.text.clone()))
    }
}

/// `CommonRefactoringUtil.showErrorMessage`: a refactoring that cannot go on says why, with the topic of its help.
pub(crate) fn show_refactoring_error(title: &str, message: String, help: &'static str, window: &mut Window, cx: &mut App) {
    let content = RefactoringMessage { text: MultiLineLabel::new(&message) };
    let content_size = content.preferred_size(window, cx);
    let options = jolt_ui::dialog::DialogOptions {
        buttons: vec![jolt_ui::dialog::DialogButton::default("OK")],
        help: Some(help),
        ..jolt_ui::dialog::DialogOptions::new(title.to_owned(), cx.new(|_| content), content_size)
    };
    jolt_ui::dialog::DialogWrapper::open(options, window, |_, _| {}, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn deleting_folders_is_asked_otherwise(cx: &mut gpui::TestAppContext) {
        let root = MachinePathBuf::from(std::env::temp_dir().join(format!("jolt-delete-question-{}", std::process::id())));
        let paths = ["a", "b", "c.txt", "d.txt"].map(|name| root.join(name));
        std::fs::create_dir_all(&paths[0].as_local().unwrap()).unwrap();
        std::fs::create_dir_all(&paths[1].as_local().unwrap()).unwrap();
        for file in &paths[2..] {
            std::fs::write(file.as_local().unwrap(), "").unwrap();
        }
        let kinds = cx.update(|cx| Kinds::read(&root, paths.to_vec(), cx));
        let there = crate::test_support::wait(kinds, cx);
        assert_eq!(delete_question(&paths[2..3], &there), "Delete file \"c.txt\"?");
        assert_eq!(delete_question(&paths[2..], &there), "Delete 2 files?");
        assert_eq!(delete_question(&paths[1..], &there), "Delete 1 directory and 2 files?");
        assert_eq!(delete_folders_question(&paths[2..], &there), None);
        let one = delete_folders_question(&paths[..1], &there).unwrap();
        assert!(one.starts_with("Delete directory \"a\"?\nAll files and subdirectories in \"a\" will be deleted.\n"));
        let all = delete_folders_question(&paths, &there).unwrap();
        assert!(all.starts_with("Delete 2 directories and 2 files?\nAll files and subdirectories in the selected directory(s) will"));
        std::fs::remove_dir_all(&root.as_local().unwrap()).unwrap();
    }
}
