// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/merge/GitMergeDialog.kt
// - plugins/git4idea/backend/src/merge/GitMergeOption.kt
// - plugins/git4idea/backend/src/config/GitMergeSettings.java

//! The Merge dialog (`GitMergeDialog`) for the project's one repository: "git merge" and the
//! branch to merge, the options chosen from "Modify options" as tags under them, and the commit
//! message once `-m` is chosen; Merge checks that the branch exists and isn't merged yet.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString, Size, Styled, Window, div, px,
    size,
};
use jolt_editor::box_editor::editor_of;
use jolt_editor::{Document, Editor};
use jolt_git::RefKind;
use jolt_ui::combo_box::ComboBox;
use jolt_ui::validation_popup::ValidationTooltip;
use jolt_ui::{ActiveTheme, FontMetrics};

use crate::git::Repository;
use crate::git_options::{GAP, GitOption, LAST_FIELD, Options, render_command, row_height};
use crate::pull_dialog::{branch_cell, branch_field, matching_item, observe_field, validate_branch};
use jolt_protocol::{GitInfo, GitMergeOption};

/// `CmdLabel`'s width for "git merge" (`JBDimension(100, …)`).
const CMD_WIDTH: f32 = 100.;
/// The branch field's least width (`minWidth("300")`), which takes the rest of the row.
const BRANCH_MIN_WIDTH: f32 = 300.;
/// The commit message's least height (`minHeight("75")`), and the scroll pane's border: its focus
/// room, the line 2 in.
const MESSAGE_MIN_HEIGHT: f32 = 75.;
const MESSAGE_BORDER: f32 = 2.;
const MESSAGE_INSET: f32 = 3.;
/// Where the branch and options are kept (`GitMergeSettings`).
const SETTINGS_KEY: &str = "Git.Merge.Settings";
const POPUP_TITLE: &str = "Add Merge Options";

/// `GitMergeOption`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MergeOption {
    NoFf,
    FfOnly,
    Squash,
    CommitMessage,
    NoCommit,
    NoVerify,
    AllowUnrelatedHistories,
}

impl MergeOption {
    /// As the merge takes it; one with an empty message isn't given.
    pub(crate) fn in_merge(self, message: &str) -> Option<GitMergeOption> {
        Some(match self {
            Self::NoFf => GitMergeOption::NoFastForward,
            Self::FfOnly => GitMergeOption::FastForwardOnly,
            Self::Squash => GitMergeOption::Squash,
            Self::CommitMessage if message.is_empty() => return None,
            Self::CommitMessage => GitMergeOption::Message(message.to_owned()),
            Self::NoCommit => GitMergeOption::NoCommit,
            Self::NoVerify => GitMergeOption::NoVerify,
            Self::AllowUnrelatedHistories => GitMergeOption::AllowUnrelatedHistories,
        })
    }
}

impl GitOption for MergeOption {
    const ALL: &'static [Self] =
        &[Self::NoFf, Self::FfOnly, Self::Squash, Self::CommitMessage, Self::NoCommit, Self::NoVerify, Self::AllowUnrelatedHistories];

    fn flag(self) -> &'static str {
        match self {
            Self::NoFf => "--no-ff",
            Self::FfOnly => "--ff-only",
            Self::Squash => "--squash",
            Self::CommitMessage => "-m",
            Self::NoCommit => "--no-commit",
            Self::NoVerify => "--no-verify",
            Self::AllowUnrelatedHistories => "--allow-unrelated-histories",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::NoFf => "Create a merge commit even if it can be fast-forwarded",
            Self::FfOnly => "Merge only if it can be fast-forwarded",
            Self::Squash => "Create a single commit for all merged changes",
            Self::CommitMessage => "Specify a message for the merge commit",
            Self::NoCommit => "Do not commit the merge result",
            Self::NoVerify => "Bypass the pre-merge and commit message hooks",
            Self::AllowUnrelatedHistories => "Allow merging histories that do not share a common ancestor.",
        }
    }

    fn allows(self, other: Self) -> bool {
        use MergeOption::*;
        match self {
            NoFf => !matches!(other, FfOnly | Squash),
            FfOnly => !matches!(other, NoFf | Squash | CommitMessage),
            Squash => !matches!(other, NoFf | FfOnly | CommitMessage),
            CommitMessage => !matches!(other, FfOnly | Squash | NoCommit),
            NoCommit => other != CommitMessage,
            NoVerify | AllowUnrelatedHistories => true,
        }
    }
}

/// What the dialog asks to merge.
pub(crate) struct MergeRequest {
    pub branch: String,
    pub options: Vec<MergeOption>,
    pub message: String,
}

pub(crate) struct MergeDialog {
    root: jolt_util::machine_path::MachinePathBuf,
    branch: Entity<ComboBox>,
    pub options: Options<MergeOption>,
    message: Entity<Editor>,
    /// The branches not merged into the current one (`git branch --all --no-merged`), once read.
    unmerged: Rc<std::cell::RefCell<Option<HashSet<String>>>>,
    validating: bool,
    tooltip: ValidationTooltip,
}

impl MergeDialog {
    pub fn new(
        repository: &Repository,
        info: &GitInfo,
        root: jolt_util::machine_path::MachinePathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (refs, current) = (&info.refs, &info.head.branch);
        // `splitAndSortBranches`: meant to list the local branches first, but it knows the remote ones by a "remotes/" their
        // names don't have, so that all are sorted together.
        let mut branches: Vec<String> =
            refs.iter().filter(|r| matches!(r.kind, RefKind::LocalBranch | RefKind::RemoteBranch)).map(|r| r.name.clone()).collect();
        branches.sort_by(|a, b| jolt_ui::strings::natural_compare(a, b));
        let saved = jolt_settings::ProjectProperties::get(&root, SETTINGS_KEY);
        let saved_branch = saved.as_ref().and_then(|value| value.get("branch")).and_then(|value| value.as_str()).map(str::to_owned);
        // `updateBranchesField`: the branch merged last, else the tracked branch's name, else the
        // first.
        let tracked = current.as_ref().and_then(|current| {
            refs.iter().find(|r| r.kind == RefKind::LocalBranch && r.name == *current).and_then(|r| r.upstream.clone())
        });
        let tracked_name = tracked.map(|(remote, upstream)| upstream.strip_prefix(&format!("{remote}/")).unwrap_or(&upstream).to_owned());
        let preselected = saved_branch
            .filter(|branch| branches.contains(branch))
            .or_else(|| tracked_name.filter(|name| branches.contains(name)))
            .or_else(|| branches.first().cloned())
            .unwrap_or_default();
        let branch =
            branch_field(branches.iter().map(|b| SharedString::from(b.clone())).collect(), &preselected, LAST_FIELD, &root, window, cx);
        observe_field(&branch, cx);
        if let Some(editor) = editor_of(&branch, cx) {
            editor.update(cx, |field, cx| field.select_all(cx));
        }
        let message = cx.new(|cx| {
            let mut editor = Editor::new(Arc::new(Document::from_text("")), window, cx);
            editor.set_embedded("", cx);
            // `JBTextArea`: the text area's font.
            let theme = cx.theme();
            let (font, size) = (jolt_ui::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size);
            editor.set_field_font(font, size, cx);
            editor.set_line_cursor_width(1., cx);
            editor
        });
        // `loadUnmergedBranchesInBackground`.
        let unmerged: Rc<std::cell::RefCell<Option<HashSet<String>>>> = Rc::default();
        let task = {
            let repository = repository.clone();
            cx.background_spawn(async move { repository.unmerged_branches().await })
        };
        let loaded = unmerged.clone();
        cx.spawn(async move |this, cx| {
            if let Ok(branches) = task.await {
                *loaded.borrow_mut() = Some(branches);
                this.update(cx, |_, cx| cx.notify()).ok();
            }
        })
        .detach();
        cx.on_release(|this: &mut Self, cx| {
            this.tooltip.close(cx);
            this.options.close_popup(cx);
        })
        .detach();
        let options = Options::new(Options::restore(saved.and_then(|value| value.get("options").cloned())));
        Self { root, branch, options, message, unmerged, validating: preselected.is_empty(), tooltip: ValidationTooltip::default() }
    }

    pub fn focus(&self, cx: &App) -> gpui::FocusHandle {
        use gpui::Focusable as _;
        self.branch.focus_handle(cx)
    }

    pub fn preferred_size(&self, cx: &App) -> Size<f32> {
        size(CMD_WIDTH + BRANCH_MIN_WIDTH, self.preferred_height(cx))
    }

    /// The command row, the tags' row while options are chosen, and the commit message's panel
    /// while `-m` is (its label, a gap, and the text area's least height).
    pub fn preferred_height(&self, cx: &App) -> f32 {
        let message = if self.options.contains(MergeOption::CommitMessage) {
            let theme = cx.theme();
            let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
            GAP + metrics.height as f32 + GAP + MESSAGE_MIN_HEIGHT
        } else {
            0.
        };
        row_height(cx) + self.options.tags_height(cx) + message
    }

    fn fill(&self, width: f32, cx: &mut App) {
        self.branch.update(cx, |combo, _| combo.lay_out((width - CMD_WIDTH).max(BRANCH_MIN_WIDTH)));
    }

    /// `validateBranchField`: a branch of the list, not merged yet.
    fn validation(&self, cx: &App) -> Option<String> {
        if let Some(error) = validate_branch(&self.branch, "The merge branch should be selected.", cx) {
            return Some(error);
        }
        let branch = matching_item(&self.branch, cx);
        let unmerged = self.unmerged.borrow();
        match unmerged.as_ref() {
            Some(unmerged) if !unmerged.contains(&branch) => Some(format!("Branch '{branch}' is already merged")),
            _ => None,
        }
    }

    /// `DialogWrapper.updateErrorInfo`: the OK button is disabled while errors are tracked and there is one.
    pub fn ok_enabled(&self, cx: &App) -> bool {
        !self.validating || self.validation(cx).is_none()
    }

    pub fn try_accept(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.validating = true;
        cx.notify();
        let valid = self.validation(cx).is_none();
        if !valid {
            crate::pull_dialog::focus_field(&self.branch, window, cx);
        }
        valid
    }

    /// The merge it asks for, with the branch and options saved for next time.
    pub fn request(&self, cx: &App) -> MergeRequest {
        let branch = matching_item(&self.branch, cx);
        let saved = serde_json::json!({ "branch": branch, "options": Options::saved(&self.options.chosen) });
        jolt_settings::ProjectProperties::set(&self.root, SETTINGS_KEY, saved);
        MergeRequest { branch, options: self.options.chosen.clone(), message: self.message.read(cx).text().trim().to_owned() }
    }

    pub fn link_width(window: &Window, cx: &App) -> f32 {
        Options::<MergeOption>::link_width(window, cx)
    }

    pub fn render_link(&self, cx: &mut Context<Self>) -> AnyElement {
        Options::render_link(|this: &mut Self| &mut this.options, POPUP_TITLE, cx)
    }

    /// `createCommitMsgPanel`: "Commit message:" and the text area under it, in a scroll pane
    /// whose border draws its line 2 in; they fill the rest of the dialog (`CC().push().grow()`).
    fn render_message(&self, top: f32, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let metrics = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx);
        let border = theme.color_or("Component.borderColor", 0x40434A);
        let label_height = metrics.height as f32;
        div()
            .absolute()
            .left_0()
            .right_0()
            .top(px(top))
            .bottom_0()
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(metrics.top_for_baseline(metrics.label_baseline(0, metrics.height)))
                    .line_height(metrics.line_height())
                    .whitespace_nowrap()
                    .text_color(theme.color_or("Label.foreground", 0xD1D3D9))
                    .child("Commit message:"),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(label_height + GAP))
                    .bottom_0()
                    .child(
                        div()
                            .absolute()
                            .inset(px(MESSAGE_BORDER))
                            .rounded(jolt_ui::current_theme::component_radius(theme))
                            .border_1()
                            .border_color(border),
                    )
                    .child(div().absolute().inset(px(MESSAGE_INSET)).child(self.message.clone())),
            )
            .into_any_element()
    }
}

impl Render for MergeDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Laid out in the bounds the dialog gives the content, which grow and shrink with it.
        jolt_ui::size_aware(
            cx.processor(|this, area: gpui::Size<gpui::Pixels>, window, cx| this.render_at(area.map(f32::from), window, cx)),
        )
    }
}

impl MergeDialog {
    fn render_at(&mut self, area: Size<f32>, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        self.fill(area.width, cx);
        let error = self.validating.then(|| self.validation(cx)).flatten();
        let branch = branch_cell(&self.branch, CMD_WIDTH, error, &self.tooltip, cx);
        let tags_top = row_height(cx) + GAP;
        let tags =
            (!self.options.chosen.is_empty()).then(|| self.options.render_tags(|this: &mut Self| &mut this.options, tags_top, window, cx));
        let message = self
            .options
            .contains(MergeOption::CommitMessage)
            .then(|| self.render_message(row_height(cx) + self.options.tags_height(cx) + GAP, cx));
        div().size_full().relative().child(render_command("git merge", CMD_WIDTH, cx)).child(branch).children(tags).children(message)
    }
}
