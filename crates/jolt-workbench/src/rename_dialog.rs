// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/refactoring/rename/RenameDialog.java
// - platform/lang-impl/src/com/intellij/refactoring/rename/RenameWithOptionalReferencesDialog.java
// - platform/lang-impl/src/com/intellij/ide/util/scopeChooser/ScopeChooserCombo.java
// - platform/refactoring/src/com/intellij/refactoring/rename/RenameUtil.java (isValidName)

//! The Rename dialog for a file or folder (`RenameDialog` with `RenameWithOptionalReferencesDialog`'s
//! "Search for references"): the label, the new name in an editable combo box, the search options
//! and the scope, laid out by its `GridBagLayout`.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, FontWeight, IntoElement, ParentElement, Pixels, Render,
    SharedString, Size, Styled, Window, div, px, size,
};
use jolt_editor::box_editor::{box_with_editor, editor_of, offer_items};
use jolt_ui::button::Button;
use jolt_ui::checkbox::{self, CheckBox};
use jolt_ui::combo_box::{self, ComboBox};
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::titled_separator::TitledSeparator;
use jolt_ui::unported::Unported as _;
use jolt_ui::{ActiveTheme, FontMetrics};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::find_files::SCOPE_COMBO_WIDTH as SCOPE_WIDTH;

/// `ScopeChooserCombo.getMinimumSize`, its button included.
const SCOPE_LEAST_WIDTH: f32 = 200.;

/// The rows' bottom insets: 4 under the label, the empty prefix row and the check boxes, 8 under
/// the name and the scope.
const SMALL_GAP: f32 = 4.;
const LARGE_GAP: f32 = 8.;

const SEARCH_FOR_REFERENCES: &str = "Search for re\u{1B}ferences";
/// `RefactoringSettings`' field of what the check box was last.
fn references_setting(is_directory: bool) -> &'static str {
    if is_directory { "RENAME_SEARCH_FOR_REFERENCES_FOR_DIRECTORY" } else { "RENAME_SEARCH_FOR_REFERENCES_FOR_FILE" }
}
const SEARCH_IN_COMMENTS: &str = "Search in \u{1B}comments and strings";

pub(crate) struct RenameDialog {
    path: MachinePathBuf,
    is_directory: bool,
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
    /// `on_settings` opens a page of the settings.
    pub fn new(
        path: &MachinePath,
        scope: Entity<ComboBox>,
        on_settings: impl Fn(&'static str, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let is_directory = crate::files::is_folder(path, cx);
        let old_name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        // `getLabelText`: "Rename {type} '{name}' and its usages to:".
        let kind = if is_directory { "directory" } else { "file" };
        let label = format!("Rename {kind} '{old_name}' and its usages to:");
        // `NameSuggestionsField`: the name is the one suggestion; all of it is selected, then a
        // file's name without its extension (`selectNameWithoutExtension`).
        let name = cx.new(|cx| {
            let mut combo = box_with_editor(vec![old_name.clone().into()], &old_name, window, cx);
            combo.set_editor_renderer();
            combo.set_list_popup();
            combo
        });
        offer_items(&name, on_settings, cx);
        if let Some(editor) = editor_of(&name, cx) {
            let end = match old_name.rfind('.') {
                Some(dot) if dot > 0 && !is_directory => old_name[..dot].chars().count(),
                _ => old_name.chars().count(),
            };
            editor.update(cx, |field, cx| field.select_range(0, end, cx));
            cx.observe(&editor, |_, _, cx| cx.notify()).detach();
        }
        Self {
            path: path.to_path_buf(),
            is_directory,
            old_name,
            label: label.into(),
            name,
            search_for_references: jolt_settings::AppProperties::get(references_setting(is_directory))
                .and_then(|value| value.as_bool())
                .unwrap_or(true),
            search_in_comments: !is_directory,
            scope,
        }
    }

    pub fn path(&self) -> &MachinePath {
        &self.path
    }

    /// The new name as typed (`getNewName`, trimmed).
    pub fn new_name(&self, cx: &App) -> String {
        self.name.read(cx).selected_text(cx).trim().to_owned()
    }

    /// Whether to rename what refers to it too, remembered for next time
    /// (`RenamePsiFileProcessor`'s dialog's `doAction`).
    pub fn take_references(&self) -> bool {
        jolt_settings::AppProperties::set(references_setting(self.is_directory), self.search_for_references.into());
        self.search_for_references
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

    /// The north panel's least width: that of a check box or the scope's row, as the label may be cut off.
    fn minimum_width(&self, window: &Window, cx: &App) -> f32 {
        let boxes = CheckBox::width(SEARCH_FOR_REFERENCES, window, cx).max(CheckBox::width(SEARCH_IN_COMMENTS, window, cx));
        boxes.max(SCOPE_LEAST_WIDTH)
    }

    pub fn minimum_size(&self, window: &Window, cx: &App) -> Size<f32> {
        size(self.minimum_width(window, cx), self.preferred_size(window, cx).height)
    }

    /// The north panel's preferred size: its widest row, and its rows with their insets.
    pub fn preferred_size(&self, window: &Window, cx: &App) -> Size<f32> {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let label = f32::from(java_string_width(&self.label, &font, theme.ui_font_size, window));
        let scope = SCOPE_WIDTH + jolt_ui::button::height(cx);
        let width = label.max(self.minimum_width(window, cx)).max(scope);
        let height = Self::label_metrics(cx).height as f32
            + SMALL_GAP
            + SMALL_GAP
            + combo_box::height(cx)
            + LARGE_GAP
            + 2. * (checkbox::HEIGHT + SMALL_GAP)
            + TitledSeparator::height(cx)
            + combo_box::height(cx)
            + LARGE_GAP;
        size(width, height)
    }
}

impl Render for RenameDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        jolt_ui::size_aware(cx.processor(|this, area: Size<Pixels>, window, cx| this.rows(f32::from(area.width).floor(), window, cx)))
    }
}

impl RenameDialog {
    /// The rows, `width` wide (`GridBagConstraints.HORIZONTAL`).
    fn rows(&mut self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let scope_width = width - jolt_ui::button::height(cx);
        self.name.update(cx, |combo, _| combo.lay_out(width));
        self.scope.update(cx, |combo, _| combo.lay_out(scope_width));
        let theme = cx.theme();
        let metrics = Self::label_metrics(cx);
        let label_height = metrics.height as f32;
        let name_top = label_height + SMALL_GAP + SMALL_GAP;
        let references_top = name_top + combo_box::height(cx) + LARGE_GAP;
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
                        .unported()
                        .on_toggle(toggle(|this, checked| this.search_in_comments = checked)),
                ),
            )
            .child(div().absolute().left_0().top(px(scope_top)).child(TitledSeparator::new("Scope:").render(width, window, cx)))
            .child(div().absolute().left_0().top(px(scope_combo_top)).child(self.scope.clone()).unported())
            // The browse button edits the scopes (`EditScopesDialog`), which Jolt does not have yet.
            .child(
                div()
                    .absolute()
                    .left(px(scope_width))
                    .top(px(scope_combo_top))
                    .child(Button::browse("scope-browse").enabled(false).unported()),
            )
            .into_any_element()
    }
}
