// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/ui/GitUnstashDialog.java
// - plugins/git4idea/backend/src/ui/GitUnstashDialog.form
// - plugins/git4idea/backend/src/ui/StashInfo.kt
// - plugins/git4idea/backend/src/validators/GitBranchValidator.kt (validateName)

//! The Unstash Changes dialog (`GitUnstashDialog`), a GUI Designer form: the repository and its
//! current branch, the stashes with View, Drop and Clear, whether to pop the stash and reinstate
//! the index, and a branch to unstash as.

use gpui::{
    App, AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement, Render, SharedString, Size, Styled, Window, div,
};
use jolt_git::{RefKind, StashInfo};
use jolt_ui::button::Button;
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::ComboBox;
use jolt_ui::form::BorderedField;
use jolt_ui::grid_layout_manager::{GridConstraints as C, GridLayoutManager, GridPanel, Item};
use jolt_ui::gui_form::{
    GridForm, bounds, label, label_item, label_size, label_tipped, nested_bounds, place, place_combo_tipped, place_tipped,
};
use jolt_ui::jb_list::{CELL_BORDER, JbList, ListSelectionChanged};
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::{ActiveTheme as _, Insets};

use crate::git::Repository;
use crate::main_menu::git_message;
use crate::workers;
use jolt_protocol::GitInfo;

// GitBundle `common.git.root`, `common.current.branch`, `unstash.stashes`, `unstash.branch.label`,
// `unstash.view`, `unstash.drop`, `unstash.clear`, `unstash.pop.stash`, `unstash.reinstate.index`,
// their mnemonics dropped.
const ROOT_LABEL: &str = "Git \u{1B}Root:";
const BRANCH_LABEL: &str = "Current Branch:";
const STASHES_LABEL: &str = "\u{1B}Stashes:";
const NEW_BRANCH_LABEL: &str = "As new \u{1B}branch:";
const VIEW: &str = "\u{1B}View";
const DROP: &str = "\u{1B}Drop";
const CLEAR: &str = "\u{1B}Clear";
const POP: &str = "\u{1B}Pop stash";
const REINSTATE: &str = "Reinstate \u{1B}index";
/// The branch field's preferred width from the form (`new Dimension(150, -1)`).
const FIELD_PREFERRED_WIDTH: i32 = 150;

/// What the dialog asks the workbench to do for one of its buttons.
pub(crate) enum UnstashRequest {
    View(StashInfo),
    Drop(StashInfo),
    Clear,
}

impl gpui::EventEmitter<UnstashRequest> for UnstashDialog {}

pub(crate) struct UnstashDialog {
    repository: Repository,
    root: Entity<ComboBox>,
    current_branch: SharedString,
    stashes: Vec<StashInfo>,
    list: Entity<JbList>,
    pop: bool,
    reinstate_index: bool,
    branch: Entity<TextField>,
    /// Whether a branch name has fixed the check boxes, which then come back unchecked.
    forced: bool,
    local_branches: Vec<String>,
    remote_branches: Vec<String>,
}

impl UnstashDialog {
    pub fn new(repository: &Repository, info: &GitInfo, stashes: Vec<StashInfo>, cx: &mut Context<Self>) -> Self {
        let root_path: SharedString = repository.root().display().to_string().into();
        let root = cx.new(|cx| {
            // `GitUIUtil.setupRootChooser`: `SimpleListCellRenderer.create`.
            let mut combo = ComboBox::new(vec![root_path], 0, cx);
            combo.set_simple_renderer();
            combo
        });
        let current_branch = info.head.branch.clone().unwrap_or_else(|| "(no branch)".to_owned()).into();
        let this = cx.weak_entity();
        let list = cx.new(|cx| {
            let row_height = Self::row_height(cx);
            let width_this = this.clone();
            let mut list = JbList::new(
                0,
                row_height,
                move |row, _, cx| {
                    let (row, selected) = (row.row, row.is_selected);
                    this.upgrade().map_or_else(jolt_ui::tree::paint_nothing, |dialog| dialog.read(cx).render_stash(row, selected, cx))
                },
                cx,
            );
            list.set_cell_width(move |row, window, cx| {
                let row = row.row;
                width_this.upgrade().map_or(0., |dialog| dialog.read(cx).stash_width(row, window, cx))
            });
            list
        });
        cx.subscribe(&list, |_, _, _: &ListSelectionChanged, cx| cx.notify()).detach();
        let branch = cx.new(TextField::new);
        cx.subscribe(&branch, |this, _, _: &TextFieldEvent, cx| this.update_state(cx)).detach();
        let refs = &info.refs;
        let names = |kind: RefKind| refs.iter().filter(|r| r.kind == kind).map(|r| r.name.clone()).collect();
        let mut dialog = Self {
            repository: repository.clone(),
            root,
            current_branch,
            stashes: Vec::new(),
            list,
            pop: false,
            reinstate_index: false,
            branch,
            forced: false,
            local_branches: names(RefKind::LocalBranch),
            remote_branches: names(RefKind::RemoteBranch),
        };
        dialog.show_stashes(stashes, cx);
        dialog
    }

    /// `getPreferredFocusedComponent`: the stash list.
    pub fn focus(&self, cx: &App) -> gpui::FocusHandle {
        gpui::Focusable::focus_handle(self.list.read(cx), cx)
    }

    /// `refreshStashList`: the stashes, the first selected.
    pub fn refresh_stash_list(&mut self, cx: &mut Context<Self>) {
        let repository = self.repository.clone();
        let stashes = Box::pin(async move { repository.stash_list().await.unwrap_or_default() });
        workers::detach(workers::then(stashes, self, cx, Self::show_stashes));
    }

    fn show_stashes(&mut self, stashes: Vec<StashInfo>, cx: &mut Context<Self>) {
        self.stashes = stashes;
        let count = self.stashes.len();
        let text = |stash: &StashInfo| {
            let branch = stash.branch.as_ref().map(|branch| format!("{branch}: ")).unwrap_or_default();
            format!("{}: {branch}{}", stash.stash, stash.message)
        };
        let texts: Vec<String> = self.stashes.iter().map(text).collect();
        self.list.update(cx, |list, cx| {
            list.set_text(move |item| texts.get(item).cloned().unwrap_or_default());
            list.set_rows(count, cx);
            list.select(Some(0), cx);
        });
        cx.notify();
    }

    pub fn selected_stash(&self, cx: &App) -> Option<StashInfo> {
        self.list.read(cx).selected().and_then(|row| self.stashes.get(row)).cloned()
    }

    pub fn branch_text(&self, cx: &App) -> String {
        self.branch.read(cx).text().to_owned()
    }

    pub fn pop(&self) -> bool {
        self.pop
    }

    pub fn reinstate_index(&self) -> bool {
        self.reinstate_index
    }

    pub fn repository(&self) -> &Repository {
        &self.repository
    }

    pub fn has_stashes(&self) -> bool {
        !self.stashes.is_empty()
    }

    /// `updateDialogState`: a branch name pops the stash with its index, fixed; without one, the
    /// check boxes come back unchecked.
    fn update_state(&mut self, cx: &mut Context<Self>) {
        if !self.branch_text(cx).is_empty() {
            self.pop = true;
            self.reinstate_index = true;
            self.forced = true;
        } else if self.forced {
            self.pop = false;
            self.reinstate_index = false;
            self.forced = false;
        }
        cx.notify();
    }

    /// The OK button's text (`setOKButtonText`): GitBundle `unstash.button.branch`,
    /// `unstash.button.pop` or `unstash.button.apply`.
    pub fn ok_text(&self, cx: &App) -> SharedString {
        if !self.branch_text(cx).is_empty() {
            "Branch".into()
        } else if self.pop {
            "Pop Stash".into()
        } else {
            "Apply Stash".into()
        }
    }

    /// `GitBranchValidatorKt.validateName` for the branch, as the dialog's error text.
    pub fn error(&self, cx: &App) -> Option<SharedString> {
        let name = self.branch_text(cx);
        if name.is_empty() {
            return None;
        }
        // GitBundle `new.branch.dialog.error.branch.name.*`, `...already.exists`,
        // `...clashes.with.remote`.
        if name.trim().is_empty() {
            return Some("Specify name for the new branch".into());
        }
        if name.eq_ignore_ascii_case("HEAD") {
            return Some("HEAD is a reserved keyword".into());
        }
        if !jolt_git::ref_name::is_valid(&name) {
            return Some(format!("Branch name {name} is not valid").into());
        }
        if self.local_branches.iter().any(|branch| *branch == name) {
            return Some(format!("Branch name {name} already exists").into());
        }
        if self.remote_branches.iter().any(|branch| branch.split_once('/').is_some_and(|(_, short)| short == name)) {
            return Some(format!("Branch name {name} conflicts with remote branch with the same name").into());
        }
        None
    }

    /// `setOKActionEnabled`: a stash selected and the branch valid.
    pub fn can_apply(&self, cx: &App) -> bool {
        self.selected_stash(cx).is_some() && self.error(cx).is_none()
    }

    /// `DefaultListCellRenderer`'s label: one line of the UI font inside its border.
    fn row_height(cx: &App) -> f32 {
        let theme = cx.theme();
        let metrics = jolt_ui::FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx);
        metrics.height as f32 + 2. * CELL_BORDER
    }

    /// `StashInfo.text`: `<b><tt>stash</tt></b>: <i>branch</i>: message`.
    fn render_stash(&self, row: usize, selected: bool, cx: &App) -> jolt_ui::tree::CellPainter {
        let Some(stash) = self.stashes.get(row).cloned() else { return jolt_ui::tree::paint_nothing() };
        let theme = cx.theme();
        let color =
            // `DefaultListCellRenderer`: the list's selection foreground, focused or not.
            if selected { jolt_ui::jb_list::list_selection_foreground(theme) } else { theme.color_or("List.foreground", 0xDFE1E5) };
        // Read here; the painter draws from these alone, as the hint does too.
        std::rc::Rc::new(move |_, _| {
            let stash = stash.clone();
            div()
                .px(gpui::px(CELL_BORDER))
                .flex()
                .whitespace_nowrap()
                .text_color(color)
                .child(div().font_family(jolt_ui::fonts::EDITOR_FONT_FAMILY).font_weight(FontWeight::BOLD).child(stash.stash.clone()))
                .child(": ")
                .children(stash.branch.clone().map(|branch| div().italic().child(branch)))
                .children(stash.branch.is_some().then_some(": "))
                .child(stash.message.clone())
                .into_any_element()
        })
    }

    /// A stash row's preferred width: the renderer's label (`StashInfo.text`, HTML: the stash in
    /// bold `tt`, the branch in italics) as drawn, and its border.
    fn stash_width(&self, row: usize, window: &Window, cx: &App) -> f32 {
        let Some(s) = self.stashes.get(row) else { return 0. };
        let theme = cx.theme();
        let size = theme.ui_font_size;
        let ui = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let tt = gpui::Font { family: jolt_ui::fonts::EDITOR_FONT_FAMILY.into(), weight: FontWeight::BOLD, ..ui.clone() };
        let italic = gpui::Font { style: gpui::FontStyle::Italic, ..ui.clone() };
        let width = |text: &str, font: &gpui::Font| jolt_ui::text_metrics::java_text_width(text, font, size, window);
        let mut total = width(&s.stash, &tt) + width(": ", &ui) + width(&s.message, &ui);
        if let Some(branch) = &s.branch {
            total += width(branch, &italic) + width(": ", &ui);
        }
        // `BasicHTML.Renderer`: the view's float span, truncated (`(int) getPreferredSpan`).
        total.trunc() + 2. * CELL_BORDER
    }

    /// The list's preferred size in its scroll pane: the viewport's
    /// (`JBViewport.getPreferredScrollableViewportSize`) and the one-pixel border.
    fn list_size(&self, window: &Window, cx: &App) -> jolt_ui::Size {
        let widest = (0..self.stashes.len()).map(|row| self.stash_width(row, window, cx)).fold(0., f32::max);
        let (width, height) = self.list.read(cx).preferred_viewport_size(widest, cx);
        jolt_ui::Size::new(width as i32 + 2, height as i32 + 2)
    }

    /// The form's grid (`GridLayoutManager(5, 3)`).
    pub fn form(&self, window: &Window, cx: &App) -> GridForm {
        let field_height = jolt_ui::form::field_height(cx) as i32;
        let root = jolt_ui::Size::new(self.root.read(cx).preferred_width(window, cx) as i32, field_height);
        let branch = label_size(&self.current_branch, window, cx);
        let button = |text: &str| jolt_ui::Size::new(Button::width(text, window, cx) as i32, jolt_ui::button::height(cx) as i32);
        let check = |text: &str| jolt_ui::Size::new(CheckBox::width(text, window, cx) as i32, CheckBox::height(1, cx) as i32);
        let field = jolt_ui::Size::new(49, field_height);
        let list = self.list_size(window, cx);
        // The scroll pane's minimum (`ScrollPaneLayout.minimumLayoutSize`).
        let (min_width, min_height) = JbList::scroll_pane_minimum_size();
        let list_minimum = jolt_ui::Size::new(min_width as i32, min_height as i32);
        let shrink_grow = C::SIZEPOLICY_CAN_SHRINK | C::SIZEPOLICY_CAN_GROW;
        let shrink_want = C::SIZEPOLICY_CAN_SHRINK | C::SIZEPOLICY_WANT_GROW;
        let buttons = GridPanel {
            layout: GridLayoutManager::with_margin_and_gaps(4, 1, Insets::all(0), -1, -1),
            insets: Insets::all(0),
            items: [VIEW, DROP, CLEAR]
                .iter()
                .enumerate()
                .map(|(row, text)| {
                    Item::new(
                        C::new(row, 0, 1, 1, C::ANCHOR_CENTER, C::FILL_HORIZONTAL, shrink_grow, C::SIZEPOLICY_FIXED),
                        button(text),
                        button(text),
                    )
                })
                .chain(std::iter::once(Item::spacer(C::new(3, 0, 1, 1, C::ANCHOR_CENTER, C::FILL_VERTICAL, 1, C::SIZEPOLICY_WANT_GROW))))
                .collect(),
        };
        let checks = GridPanel {
            layout: GridLayoutManager::with_margin_and_gaps(1, 3, Insets::all(0), -1, -1),
            insets: Insets::all(0),
            items: vec![
                Item::new(C::new(0, 0, 1, 1, C::ANCHOR_WEST, C::FILL_NONE, shrink_grow, C::SIZEPOLICY_FIXED), check(POP), check(POP)),
                Item::new(
                    C::new(0, 1, 1, 1, C::ANCHOR_WEST, C::FILL_NONE, shrink_grow, C::SIZEPOLICY_FIXED),
                    check(REINSTATE),
                    check(REINSTATE),
                ),
                Item::spacer(C::new(0, 2, 1, 1, C::ANCHOR_CENTER, C::FILL_HORIZONTAL, C::SIZEPOLICY_WANT_GROW, 1)),
            ],
        };
        let items = vec![
            label_item(0, C::ANCHOR_WEST, ROOT_LABEL, window, cx),
            Item::new(C::new(0, 1, 1, 2, C::ANCHOR_WEST, C::FILL_HORIZONTAL, C::SIZEPOLICY_CAN_GROW, C::SIZEPOLICY_FIXED), root, root),
            label_item(1, C::ANCHOR_WEST, BRANCH_LABEL, window, cx),
            Item::new(C::new(1, 1, 1, 2, C::ANCHOR_CENTER, C::FILL_HORIZONTAL, C::SIZEPOLICY_FIXED, C::SIZEPOLICY_FIXED), branch, branch),
            label_item(2, C::ANCHOR_NORTHWEST, STASHES_LABEL, window, cx),
            Item::grid(C::new(2, 2, 1, 1, C::ANCHOR_CENTER, C::FILL_BOTH, shrink_grow, shrink_grow), buttons),
            label_item(4, C::ANCHOR_WEST, NEW_BRANCH_LABEL, window, cx),
            Item::new(
                C::new(4, 1, 1, 2, C::ANCHOR_WEST, C::FILL_HORIZONTAL, C::SIZEPOLICY_WANT_GROW, C::SIZEPOLICY_FIXED)
                    .with_preferred_size(jolt_ui::Size::new(FIELD_PREFERRED_WIDTH, -1)),
                field,
                field,
            ),
            Item::new(C::new(2, 1, 1, 1, C::ANCHOR_CENTER, C::FILL_BOTH, shrink_want, shrink_want), list_minimum, list),
            Item::grid(C::new(3, 1, 1, 2, C::ANCHOR_CENTER, C::FILL_BOTH, shrink_grow, shrink_grow), checks),
        ];
        GridForm::new(5, 3, items)
    }
}

impl Render for UnstashDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Laid out in the bounds the dialog gives the content, which grow and shrink with it.
        jolt_ui::size_aware(
            cx.processor(|this, area: gpui::Size<gpui::Pixels>, window, cx| this.render_at(area.map(f32::from), window, cx)),
        )
    }
}

impl UnstashDialog {
    fn render_at(&mut self, area: Size<f32>, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let layout = self.form(window, cx).layout(area);
        let b = |index: usize| bounds(&layout, index);
        let has_stashes = self.has_stashes();
        let selected = self.selected_stash(cx);
        let has_branch = !self.branch_text(cx).is_empty();
        let request = |make: fn(Option<StashInfo>) -> Option<UnstashRequest>| {
            cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                if let Some(request) = make(this.selected_stash(cx)) {
                    cx.emit(request);
                }
            })
        };
        let view = Button::new("unstash-view", VIEW).enabled(selected.is_some()).on_click(request(|s| s.map(UnstashRequest::View)));
        let drop = Button::new("unstash-drop", DROP).enabled(selected.is_some()).on_click(request(|s| s.map(UnstashRequest::Drop)));
        let clear = Button::new("unstash-clear", CLEAR).enabled(has_stashes).on_click(request(|_| Some(UnstashRequest::Clear)));
        let pop = CheckBox::new("unstash-pop", POP, self.pop).enabled(!has_branch).on_toggle({
            let this = cx.weak_entity();
            move |checked, _, cx| {
                this.update(cx, |this, cx| {
                    this.pop = checked;
                    cx.notify();
                })
                .ok();
            }
        });
        let reinstate = CheckBox::new("unstash-reinstate", REINSTATE, self.reinstate_index).enabled(!has_branch).on_toggle({
            let this = cx.weak_entity();
            move |checked, _, cx| {
                this.update(cx, |this, cx| {
                    this.reinstate_index = checked;
                    cx.notify();
                })
                .ok();
            }
        });
        let field_bounds = b(7);
        let field = BorderedField::new(self.branch.clone(), field_bounds.map_or(0., |b| b.width as f32));
        div()
            .relative()
            .size_full()
            .children(label(ROOT_LABEL, b(0), cx))
            .children(place_combo_tipped(b(1), "unstash-root-tip", git_message("common.git.root.tooltip", cx), &self.root, cx))
            .children(label(BRANCH_LABEL, b(2), cx))
            .children(label_tipped(
                self.current_branch.clone(),
                b(3),
                "unstash-branch-tip",
                git_message("common.current.branch.tooltip", cx),
                cx,
            ))
            .children(label(STASHES_LABEL, b(4), cx))
            .children(place_tipped(nested_bounds(&layout, 5, 0), "unstash-view-tip", git_message("unstash.view.tooltip", cx), view))
            .children(place_tipped(nested_bounds(&layout, 5, 1), "unstash-drop-tip", git_message("unstash.drop.tooltip", cx), drop))
            .children(place_tipped(nested_bounds(&layout, 5, 2), "unstash-clear-tip", git_message("unstash.clear.tooltip", cx), clear))
            .children(label(NEW_BRANCH_LABEL, b(6), cx))
            .children(place_tipped(field_bounds, "unstash-new-branch-tip", git_message("unstash.branch.tooltip", cx), field))
            .children(place(b(8), self.list.clone()))
            .children(place_tipped(nested_bounds(&layout, 9, 0), "unstash-pop-tip", git_message("unstash.pop.stash.tooltip", cx), pop))
            .children(place_tipped(
                nested_bounds(&layout, 9, 1),
                "unstash-reinstate-tip",
                git_message("unstash.reinstate.index.tooltip", cx),
                reinstate,
            ))
    }
}
