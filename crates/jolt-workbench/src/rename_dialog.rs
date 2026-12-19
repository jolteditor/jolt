// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/refactoring/rename/RenameDialog.java
// - platform/lang-impl/src/com/intellij/refactoring/rename/RenameWithOptionalReferencesDialog.java
// - platform/lang-impl/src/com/intellij/ide/util/scopeChooser/ScopeChooserCombo.java
// - platform/refactoring/src/com/intellij/refactoring/rename/RenameUtil.java (isValidName)

//! The Rename dialog for a file or folder (`RenameDialog` with `RenameWithOptionalReferencesDialog`'s
//! "Search for references"): the label, the new name in an editable combo box, the search options
//! and the scope, laid out by its `GridBagLayout`.

use std::path::{Path, PathBuf};

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, FontWeight, IntoElement, ParentElement, Render, SharedString, Size,
    Styled, Window, div, px, size,
};
use jolt_ui::button::Button;
use jolt_ui::checkbox::{self, CheckBox};
use jolt_ui::combo_box::{self, ComboBox};
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::titled_separator::TitledSeparator;
use jolt_ui::{ActiveTheme, FontMetrics};

/// The rows' bottom insets: 4 under the label, the empty prefix row and the check boxes, 8 under
/// the name and the scope.
const SMALL_GAP: f32 = 4.;
const LARGE_GAP: f32 = 8.;
/// `ScopeChooserCombo`: the combo box 300 wide (`setMinimumAndPreferredWidth`), its browse button
/// after it.
const SCOPE_WIDTH: f32 = 300.;

const SEARCH_FOR_REFERENCES: &str = "Search for references";
const SEARCH_IN_COMMENTS: &str = "Search in comments and strings";

pub(crate) struct RenameDialog {
    path: PathBuf,
    old_name: String,
    label: SharedString,
    name: Entity<ComboBox>,
    /// `RefactoringSettings.RENAME_SEARCH_FOR_REFERENCES_FOR_FILE` (and `_DIRECTORY`), and the
    /// comments search, on for files and off for folders.
    search_for_references: bool,
    search_in_comments: bool,
    scope: Entity<ComboBox>,
}

impl RenameDialog {
    pub fn new(path: &Path, cx: &mut Context<Self>) -> Self {
        let is_directory = path.is_dir();
        let old_name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        // `getLabelText`: "Rename {type} '{name}' and its usages to:".
        let kind = if is_directory { "directory" } else { "file" };
        let label = format!("Rename {kind} '{old_name}' and its usages to:");
        // `NameSuggestionsField`: the name is the one suggestion; all of it is selected, then a
        // file's name without its extension (`selectNameWithoutExtension`).
        let name = cx.new(|cx| ComboBox::editable_in_editor(vec![old_name.clone().into()], &old_name, cx));
        if let Some(editor) = name.read(cx).editor().cloned() {
            let end = match old_name.rfind('.') {
                Some(dot) if dot > 0 && !is_directory => old_name[..dot].chars().count(),
                _ => old_name.chars().count(),
            };
            editor.update(cx, |field, cx| field.select_range(0, end, cx));
            cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        }
        let scope = cx.new(|cx| {
            let mut combo = ComboBox::new(scope_names(path), 1, cx);
            combo.set_width(SCOPE_WIDTH);
            combo
        });
        scope.update(cx, |combo, cx| {
            let icons =
                combo.items().iter().map(|item| (item == "All Changed Files").then(|| "expui/fileTypes/changedFiles.svg".into())).collect();
            combo.set_icons(icons, cx);
        });
        Self {
            path: path.to_path_buf(),
            old_name,
            label: label.into(),
            name,
            search_for_references: true,
            search_in_comments: !is_directory,
            scope,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The new name as typed (`getNewName`, trimmed).
    pub fn new_name(&self, cx: &App) -> String {
        self.name.read(cx).editor().map(|editor| editor.read(cx).text().trim().to_owned()).unwrap_or_default()
    }

    /// Whether the name is the old one, so the refactoring has nothing to do.
    pub fn is_unchanged(&self, cx: &App) -> bool {
        self.new_name(cx) == self.old_name
    }

    /// `canRun`: an empty name or one with a separator is no file name (`RenameUtil.isValidName`).
    pub fn error(&self, cx: &App) -> Option<SharedString> {
        let name = self.new_name(cx);
        let valid = !name.is_empty() && !name.contains(['/', '\\']);
        (!valid).then(|| format!("'{name}' is not a valid identifier").into())
    }

    /// The name's editor, which has the focus as the dialog opens (`getPreferredFocusedComponent`).
    pub fn name_focus(&self, cx: &App) -> FocusHandle {
        self.name.focus_handle(cx)
    }

    fn label_metrics(cx: &App) -> FontMetrics {
        let theme = cx.theme();
        FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx)
    }

    /// The north panel's preferred size: its widest row, and its rows with their insets.
    pub fn preferred_size(&self, window: &Window, cx: &App) -> Size<f32> {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let label = f32::from(java_string_width(&self.label, &font, theme.ui_font_size, window));
        let boxes = CheckBox::width(SEARCH_FOR_REFERENCES, window, cx).max(CheckBox::width(SEARCH_IN_COMMENTS, window, cx));
        let scope = SCOPE_WIDTH + jolt_ui::button::HEIGHT;
        let width = label.max(boxes).max(scope);
        let height = Self::label_metrics(cx).height as f32
            + SMALL_GAP
            + SMALL_GAP
            + combo_box::HEIGHT
            + LARGE_GAP
            + 2. * (checkbox::HEIGHT + SMALL_GAP)
            + TitledSeparator::height(cx)
            + combo_box::HEIGHT
            + LARGE_GAP;
        size(width, height)
    }
}

/// The scopes `ScopeChooserCombo` offers a project with one module and Git
/// (`PredefinedSearchScopeProvider`, the VCS scopes and the changes' scopes).
fn scope_names(path: &Path) -> Vec<SharedString> {
    let module = jolt_git::Repository::discover(path)
        .and_then(|repository| repository.root().file_name().map(|name| name.to_string_lossy().into_owned()))
        .unwrap_or_default();
    [
        "All Places".to_owned(),
        "Project Files".to_owned(),
        "Project and Libraries".to_owned(),
        "Project Files Excluding Git-ignored".to_owned(),
        "Project Files Tracked by Git".to_owned(),
        "Scratches and Consoles".to_owned(),
        "Recently Viewed Files".to_owned(),
        "Open Files".to_owned(),
        format!("Module '{module}'"),
        "Current File".to_owned(),
        "Class Hierarchy".to_owned(),
        "All Changed Files".to_owned(),
        "Only changes uncommitted to VCS in all files".to_owned(),
    ]
    .into_iter()
    .map(SharedString::from)
    .collect()
}

impl Render for RenameDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = self.preferred_size(window, cx).width;
        self.name.update(cx, |combo, _| combo.set_width(width));
        let theme = cx.theme();
        let metrics = Self::label_metrics(cx);
        let label_height = metrics.height as f32;
        let name_top = label_height + SMALL_GAP + SMALL_GAP;
        let references_top = name_top + combo_box::HEIGHT + LARGE_GAP;
        let comments_top = references_top + checkbox::HEIGHT + SMALL_GAP;
        let scope_top = comments_top + checkbox::HEIGHT + SMALL_GAP;
        let scope_combo_top = scope_top + TitledSeparator::height(cx);
        let this = cx.weak_entity();
        let toggle = move |set: fn(&mut Self, bool)| {
            let this = this.clone();
            move |checked: bool, _: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| {
                    set(this, checked);
                    cx.notify();
                })
                .ok();
            }
        };
        div()
            .relative()
            .size_full()
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(metrics.top_for_baseline(metrics.label_baseline(0, metrics.height)))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .text_color(theme.color_or("Label.foreground", 0xD1D3D9))
                    .child(self.label.clone()),
            )
            .child(div().absolute().left_0().top(px(name_top)).child(self.name.clone()))
            .child(
                div().absolute().left_0().top(px(references_top)).child(
                    CheckBox::new("search-for-references", SEARCH_FOR_REFERENCES, self.search_for_references)
                        .on_toggle(toggle(|this, checked| this.search_for_references = checked)),
                ),
            )
            .child(
                div().absolute().left_0().top(px(comments_top)).child(
                    CheckBox::new("search-in-comments", SEARCH_IN_COMMENTS, self.search_in_comments)
                        .on_toggle(toggle(|this, checked| this.search_in_comments = checked)),
                ),
            )
            .child(div().absolute().left_0().top(px(scope_top)).child(TitledSeparator::new("Scope:").render(width, window, cx)))
            .child(div().absolute().left_0().top(px(scope_combo_top)).child(self.scope.clone()))
            // The browse button edits the scopes (`EditScopesDialog`), which Jolt does not have yet.
            .child(
                div()
                    .absolute()
                    .left(px(SCOPE_WIDTH))
                    .top(px(scope_combo_top))
                    .child(Button::icon("scope-browse", "general/ellipsis.svg").enabled(false).unported()),
            )
    }
}
