// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/ui/GitResetDialog.java
// - plugins/git4idea/backend/src/ui/GitReferenceValidator.java

//! The Reset Head dialog (`GitResetDialog`), a GUI Designer form: the repository and its current
//! branch, the reset's type, and the commit HEAD moves to (checked by Validate). Its fields are
//! placed by the form's `GridLayoutManager`.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString, Styled, Window, div};

use jolt_ui::Insets;
use jolt_ui::button::Button;
use jolt_ui::combo_box::ComboBox;
use jolt_ui::form::BorderedField;
use jolt_ui::grid_layout_manager::{GridConstraints as C, GridLayoutManager, GridPanel, Item};
use jolt_ui::gui_form::{
    GridForm, bounds, label, label_item, label_size, label_tipped, nested_bounds, place, place_combo_tipped, place_tipped,
};
use jolt_ui::text_field::{TextField, TextFieldEvent};

use crate::git::Repository;
use crate::main_menu::git_message;
use crate::workers;
use jolt_protocol::GitInfo;

const ROOT_LABEL: &str = "Git \u{1B}Root:";
const BRANCH_LABEL: &str = "Current Branch:";
const TYPE_LABEL: &str = "Reset \u{1B}Type:";
const COMMIT_LABEL: &str = "To \u{1B}Commit:";
const VALIDATE: &str = "\u{1B}Validate";
/// The commit field's preferred width from the form (`new Dimension(150, -1)`).
const FIELD_PREFERRED_WIDTH: i32 = 150;
/// `ResetMode`, in the combo box's order, and the flag each passes.
const MODES: [(&str, &str); 3] = [("Mixed", "mixed"), ("Soft", "soft"), ("Hard", "hard")];

pub(crate) struct ResetDialog {
    repository: Repository,
    root: Entity<ComboBox>,
    current_branch: SharedString,
    mode: Entity<ComboBox>,
    commit: Entity<TextField>,
    /// `GitReferenceValidator`: the text validated last and whether it named a revision.
    validated: Rc<RefCell<Option<(String, bool)>>>,
}

impl ResetDialog {
    pub fn new(repository: &Repository, info: &GitInfo, cx: &mut Context<Self>) -> Self {
        let root_path: SharedString = repository.root().display().to_string().into();
        let root = cx.new(|cx| {
            // `GitUIUtil.setupRootChooser`: `SimpleListCellRenderer.create`.
            let mut combo = ComboBox::new(vec![root_path], 0, cx);
            combo.set_simple_renderer();
            combo
        });
        let current_branch = info.head.branch.clone().unwrap_or_else(|| "(no branch)".to_owned()).into();
        let mode = cx.new(|cx| {
            // A `ComboBox` with no renderer set.
            let mut combo = ComboBox::new(MODES.iter().map(|(text, _)| SharedString::from(*text)).collect(), 0, cx);
            combo.set_default_renderer();
            combo
        });
        let commit = cx.new(|cx| {
            let mut field = TextField::new(cx);
            field.set_text("HEAD", cx);
            field
        });
        cx.subscribe(&commit, |_, _, _: &TextFieldEvent, cx| cx.notify()).detach();
        Self { repository: repository.clone(), root, current_branch, mode, commit, validated: Rc::default() }
    }

    /// `getPreferredFocusedComponent`: the commit.
    pub fn focus(&self, cx: &App) -> gpui::FocusHandle {
        gpui::Focusable::focus_handle(self.commit.read(cx), cx)
    }

    fn commit_text(&self, cx: &App) -> String {
        self.commit.read(cx).text().to_owned()
    }

    /// `handler`: the reset's mode and the commit.
    pub fn request(&self, cx: &App) -> (&'static str, String) {
        (MODES[self.mode.read(cx).selected().min(MODES.len() - 1)].1, self.commit_text(cx))
    }

    /// The form's grid (`GridLayoutManager(5, 2)`, the type's and the commit's rows `(1, 2)`).
    pub fn form(&self, window: &Window, cx: &App) -> GridForm {
        let field_height = jolt_ui::form::field_height(cx) as i32;
        let field = jolt_ui::Size::new(49, field_height);
        let root = jolt_ui::Size::new(self.root.read(cx).preferred_width(window, cx) as i32, field_height);
        let mode = jolt_ui::Size::new(self.mode.read(cx).preferred_width(window, cx) as i32, field_height);
        let branch = label_size(&self.current_branch, window, cx);
        let validate = jolt_ui::Size::new(Button::width(VALIDATE, window, cx) as i32, jolt_ui::button::height(cx) as i32);
        let both = C::SIZEPOLICY_CAN_SHRINK | C::SIZEPOLICY_CAN_GROW;
        let type_row = GridPanel {
            layout: GridLayoutManager::with_margin_and_gaps(1, 2, Insets::all(0), -1, -1),
            insets: Insets::all(0),
            items: vec![
                Item::new(C::new(0, 0, 1, 1, C::ANCHOR_WEST, C::FILL_HORIZONTAL, C::SIZEPOLICY_CAN_GROW, C::SIZEPOLICY_FIXED), mode, mode),
                Item::spacer(C::new(0, 1, 1, 1, C::ANCHOR_CENTER, C::FILL_HORIZONTAL, C::SIZEPOLICY_WANT_GROW, 1)),
            ],
        };
        let commit_row = GridPanel {
            layout: GridLayoutManager::with_margin_and_gaps(1, 2, Insets::all(0), -1, -1),
            insets: Insets::all(0),
            items: vec![
                Item::new(
                    C::new(0, 0, 1, 1, C::ANCHOR_WEST, C::FILL_HORIZONTAL, C::SIZEPOLICY_WANT_GROW, C::SIZEPOLICY_FIXED)
                        .with_preferred_size(jolt_ui::Size::new(FIELD_PREFERRED_WIDTH, -1)),
                    field,
                    field,
                ),
                Item::new(C::new(0, 1, 1, 1, C::ANCHOR_CENTER, C::FILL_HORIZONTAL, both, C::SIZEPOLICY_FIXED), validate, validate),
            ],
        };
        let items = vec![
            label_item(0, C::ANCHOR_WEST, ROOT_LABEL, window, cx),
            Item::spacer(C::new(4, 0, 1, 1, C::ANCHOR_CENTER, C::FILL_VERTICAL, 1, C::SIZEPOLICY_WANT_GROW)),
            label_item(1, C::ANCHOR_WEST, BRANCH_LABEL, window, cx),
            Item::new(C::new(1, 1, 1, 1, C::ANCHOR_CENTER, C::FILL_HORIZONTAL, C::SIZEPOLICY_FIXED, C::SIZEPOLICY_FIXED), branch, branch),
            label_item(2, C::ANCHOR_WEST, TYPE_LABEL, window, cx),
            Item::new(C::new(0, 1, 1, 1, C::ANCHOR_WEST, C::FILL_HORIZONTAL, C::SIZEPOLICY_CAN_GROW, C::SIZEPOLICY_FIXED), root, root),
            Item::grid(C::new(2, 1, 1, 1, C::ANCHOR_CENTER, C::FILL_BOTH, both, both), type_row),
            label_item(3, C::ANCHOR_WEST, COMMIT_LABEL, window, cx),
            Item::grid(C::new(3, 1, 1, 1, C::ANCHOR_CENTER, C::FILL_BOTH, both, both), commit_row),
        ];
        GridForm::new(5, 2, items)
    }

    fn validate_commit(&mut self, cx: &mut Context<Self>) {
        let commit = self.commit_text(cx);
        let (repository, of) = (self.repository.clone(), commit.clone());
        let valid = Box::pin(async move { repository.resolves(&of).await });
        let validated = workers::then(valid, self, cx, |this, valid, cx| {
            *this.validated.borrow_mut() = Some((commit, valid));
            cx.notify();
        });
        workers::detach(validated);
    }
}

impl Render for ResetDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Laid out in the bounds the dialog gives the content, which grow and shrink with it.
        jolt_ui::size_aware(
            cx.processor(|this, area: gpui::Size<gpui::Pixels>, window, cx| this.render_at(area.map(f32::from), window, cx)),
        )
    }
}

impl ResetDialog {
    fn render_at(&mut self, area: gpui::Size<f32>, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let layout = self.form(window, cx).layout(area);
        let b = |index: usize| bounds(&layout, index);
        let this = cx.weak_entity();
        // `GitReferenceValidator`: Validate while the commit has text.
        let validate =
            Button::new("reset-validate", VALIDATE).enabled(!self.commit_text(cx).trim().is_empty()).on_click(move |_, _, cx| {
                this.update(cx, |dialog, cx| dialog.validate_commit(cx)).ok();
            });
        let commit_bounds = nested_bounds(&layout, 8, 0);
        let commit = BorderedField::new(self.commit.clone(), commit_bounds.map_or(0., |b| b.width as f32));
        div()
            .relative()
            .size_full()
            .children(label(ROOT_LABEL, b(0), cx))
            .children(label(BRANCH_LABEL, b(2), cx))
            .children(label_tipped(
                self.current_branch.clone(),
                b(3),
                "reset-branch-tip",
                git_message("common.current.branch.tooltip", cx),
                cx,
            ))
            .children(label(TYPE_LABEL, b(4), cx))
            .children(place_combo_tipped(b(5), "reset-root-tip", git_message("common.git.root.tooltip", cx), &self.root, cx))
            .children(place_combo_tipped(
                nested_bounds(&layout, 6, 0),
                "reset-type-tip",
                git_message("reset.type.tooltip", cx),
                &self.mode,
                cx,
            ))
            .children(label(COMMIT_LABEL, b(7), cx))
            .children(place_tipped(commit_bounds, "reset-commit-tip", git_message("reset.commit.tooltip", cx), commit))
            .children(place(nested_bounds(&layout, 8, 1), validate))
    }
}
