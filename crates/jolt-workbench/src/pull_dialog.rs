// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/pull/GitPullDialog.kt
// - plugins/git4idea/backend/src/pull/GitPullOption.kt
// - plugins/git4idea/backend/src/config/GitPullSettings.java

//! The Pull dialog (`GitPullDialog`) for the project's one repository: "git pull", the remote and
//! the branch to pull, joined into one field; the options chosen from "Modify options" as tags
//! under it; Pull checks that the branch exists.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement, Pixels, Point, Render, SharedString, Size, Styled,
    Window, canvas, div, px, size,
};
use jolt_git::{RefKind, Repository};
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent};
use jolt_ui::validation_popup::ValidationTooltip;

use crate::git_options::{GitOption, LAST_FIELD, MIDDLE_FIELD, Options, render_command, row_height};

/// `CmdLabel`'s width for "git pull" (`JBDimension(85, …)`).
const CMD_WIDTH: f32 = 85.;
/// The branch field's least width (`minWidth("250")`), which takes the rest of the row.
const BRANCH_MIN_WIDTH: f32 = 250.;
/// The remote field's least width (`minWidth("90")`).
const REMOTE_MIN_WIDTH: f32 = 90.;
/// Where the chosen options are kept (`GitPullSettings.OPTIONS`).
const OPTIONS_KEY: &str = "Git.Pull.Settings.OPTIONS";
const POPUP_TITLE: &str = "Add Pull Options";

/// `GitPullOption`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PullOption {
    Rebase,
    FfOnly,
    NoFf,
    Squash,
    NoCommit,
    NoVerify,
}

impl GitOption for PullOption {
    const ALL: &'static [Self] = &[Self::Rebase, Self::FfOnly, Self::NoFf, Self::Squash, Self::NoCommit, Self::NoVerify];

    fn flag(self) -> &'static str {
        match self {
            Self::Rebase => "--rebase",
            Self::FfOnly => "--ff-only",
            Self::NoFf => "--no-ff",
            Self::Squash => "--squash",
            Self::NoCommit => "--no-commit",
            Self::NoVerify => "--no-verify",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::Rebase => "Rebase the current branch on top of incoming changes",
            Self::FfOnly => "Merge only if it can be fast-forwarded",
            Self::NoFf => "Create a merge commit even if it can be fast-forwarded",
            Self::Squash => "Create a single commit for all pulled changes",
            Self::NoCommit => "Merge, but do not commit the result",
            Self::NoVerify => "Bypass the pre-merge and commit message hooks",
        }
    }

    fn allows(self, other: Self) -> bool {
        use PullOption::*;
        match self {
            Rebase => !matches!(other, FfOnly | NoFf | Squash | NoCommit),
            FfOnly => !matches!(other, NoFf | Squash | Rebase),
            NoFf => !matches!(other, FfOnly | Squash | Rebase),
            Squash => !matches!(other, NoFf | FfOnly | Rebase),
            NoCommit => other != Rebase,
            NoVerify => true,
        }
    }
}

/// What the dialog asks to pull.
pub(crate) struct PullRequest {
    pub remote: String,
    pub branch: String,
    pub options: Vec<PullOption>,
}

pub(crate) struct PullDialog {
    root: std::path::PathBuf,
    /// The remotes' branches, without the remote's name, in natural order.
    branches: Vec<(String, Vec<String>)>,
    remote: Entity<ComboBox>,
    branch: Entity<ComboBox>,
    pub options: Options<PullOption>,
    /// Pull was pressed: the branch is checked as it changes (`startTrackingValidation`).
    validating: bool,
    branch_origin: Rc<Cell<Point<Pixels>>>,
    tooltip: ValidationTooltip,
}

impl PullDialog {
    pub fn new(repository: &Repository, root: std::path::PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let refs = repository.refs().unwrap_or_default();
        let remotes = repository.remotes().unwrap_or_default();
        let current = repository.current_branch();
        let tracked = current.as_ref().and_then(|current| {
            refs.iter().find(|r| r.kind == RefKind::LocalBranch && r.name == *current).and_then(|r| r.upstream.clone())
        });
        let branches: Vec<(String, Vec<String>)> = remotes
            .iter()
            .map(|remote| {
                let prefix = format!("{remote}/");
                let mut names: Vec<String> = refs
                    .iter()
                    .filter(|r| r.kind == RefKind::RemoteBranch)
                    .filter_map(|r| r.name.strip_prefix(&prefix).map(str::to_owned))
                    .collect();
                names.sort_by(|a, b| jolt_ui::strings::natural_compare(a, b));
                (remote.clone(), names)
            })
            .collect();
        // `getDefaultOrFirstRemote` after the tracked remote.
        let selected_remote = tracked
            .as_ref()
            .and_then(|(remote, _)| remotes.iter().position(|r| r == remote))
            .or_else(|| remotes.iter().position(|r| r == "origin"))
            .unwrap_or(0);
        // `updateBranchesField`: the tracked branch, else the remote's branch of the current
        // branch's name, else nothing.
        let remote_name = remotes.get(selected_remote).cloned().unwrap_or_default();
        let names = branches.get(selected_remote).map(|(_, names)| names.clone()).unwrap_or_default();
        let preselected = tracked
            .as_ref()
            .filter(|(remote, _)| *remote == remote_name)
            .map(|(remote, upstream)| upstream.strip_prefix(&format!("{remote}/")).unwrap_or(upstream).to_owned())
            .or_else(|| current.clone().filter(|current| names.contains(current)))
            .unwrap_or_default();
        let remote = cx.new(|cx| {
            let mut combo = ComboBox::new(remotes.iter().map(|r| SharedString::from(r.clone())).collect(), selected_remote, cx);
            combo.set_simple_renderer();
            combo.set_flat(MIDDLE_FIELD);
            combo
        });
        let remote_width = remote.read(cx).preferred_width(window, cx).max(REMOTE_MIN_WIDTH);
        remote.update(cx, |combo, _| combo.set_width(remote_width));
        let branch = branch_field(names.iter().map(|n| SharedString::from(n.clone())).collect(), &preselected, cx);
        cx.subscribe(&remote, |this, _, event: &ComboBoxEvent, cx| {
            let ComboBoxEvent::Changed(index) = event;
            this.remote_changed(*index, cx);
        })
        .detach();
        observe_field(&branch, cx);
        cx.on_release(|this: &mut Self, cx| {
            this.tooltip.close(cx);
            this.options.close_popup(cx);
        })
        .detach();
        // `GitPullSettings`: the options chosen last time.
        let options = Options::new(Options::restore(jolt_settings::ProjectProperties::get(&root, OPTIONS_KEY)));
        Self {
            root,
            branches,
            remote,
            branch,
            options,
            validating: preselected.is_empty(),
            branch_origin: Rc::default(),
            tooltip: ValidationTooltip::default(),
        }
    }

    fn remote_changed(&mut self, index: usize, cx: &mut Context<Self>) {
        let names = self.branches.get(index).map(|(_, names)| names.clone()).unwrap_or_default();
        let previous = self.branch.read(cx).selected_text(cx).to_string();
        let keep = if names.contains(&previous) { previous } else { String::new() };
        self.branch.update(cx, |combo, cx| {
            combo.set_items(names.iter().map(|n| SharedString::from(n.clone())).collect(), 0, cx);
            if let Some(editor) = combo.editor().cloned() {
                editor.update(cx, |field, cx| field.set_text(&keep, cx));
            }
        });
        cx.notify();
    }

    /// The branch focused first (`getPreferredFocusedComponent`).
    pub fn focus(&self, cx: &App) -> gpui::FocusHandle {
        use gpui::Focusable as _;
        self.branch.focus_handle(cx)
    }

    /// The command row, and the tags' row under it while options are chosen.
    pub fn preferred_size(&self, window: &Window, cx: &App) -> Size<f32> {
        size(CMD_WIDTH + self.remote.read(cx).preferred_width(window, cx) + BRANCH_MIN_WIDTH, self.preferred_height(cx))
    }

    pub fn preferred_height(&self, cx: &App) -> f32 {
        row_height(cx) + self.options.tags_height(cx)
    }

    /// Lays the row out: the branch field fills its rest (`growX`), and the remotes' field gives way where there is
    /// none. Returns the latter's width.
    fn lay_out(&self, width: f32, window: &Window, cx: &mut App) -> f32 {
        let remote = self.remote.read(cx).preferred_width(window, cx);
        let remote = remote.min(width - CMD_WIDTH - BRANCH_MIN_WIDTH).max(REMOTE_MIN_WIDTH);
        self.remote.update(cx, |combo, _| combo.lay_out(remote));
        self.branch.update(cx, |combo, _| combo.lay_out((width - CMD_WIDTH - remote).max(BRANCH_MIN_WIDTH)));
        remote
    }

    /// `doValidateAll`: the branch must be one of the remote's.
    fn validation(&self, cx: &App) -> Option<String> {
        validate_branch(&self.branch, "The branch to pull from should be selected.", cx)
    }

    /// `DialogWrapper.updateErrorInfo`: the OK button is disabled while errors are tracked and there is one.
    pub fn ok_enabled(&self, cx: &App) -> bool {
        !self.validating || self.validation(cx).is_none()
    }

    /// Pull pressed: valid, or the branch's error shown from now on.
    pub fn try_accept(&mut self, cx: &mut Context<Self>) -> bool {
        self.validating = true;
        cx.notify();
        self.validation(cx).is_none()
    }

    /// The pull it asks for, with the options saved for next time (`GitPullSettings`).
    pub fn request(&self, cx: &App) -> PullRequest {
        jolt_settings::ProjectProperties::set(&self.root, OPTIONS_KEY, Options::saved(&self.options.chosen));
        PullRequest {
            remote: self.remote.read(cx).selected_text(cx).to_string(),
            branch: matching_item(&self.branch, cx),
            options: self.options.chosen.clone(),
        }
    }

    pub fn link_width(window: &Window, cx: &App) -> f32 {
        Options::<PullOption>::link_width(window, cx)
    }

    pub fn render_link(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        self.options.render_link(|this: &mut Self| &mut this.options, POPUP_TITLE, window, cx)
    }
}

impl Render for PullDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Laid out in the bounds the dialog gives the content, which grow and shrink with it.
        jolt_ui::size_aware(
            cx.processor(|this, area: gpui::Size<gpui::Pixels>, window, cx| this.render_at(area.map(f32::from), window, cx)),
        )
    }
}

impl PullDialog {
    fn render_at(&mut self, area: Size<f32>, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let remote_width = self.lay_out(area.width, window, cx);
        let error = self.validating.then(|| self.validation(cx)).flatten();
        show_branch_error(&self.branch, error, &self.tooltip, self.branch_origin.get(), window, cx);
        let tags = (!self.options.chosen.is_empty())
            .then(|| self.options.render_tags(|this: &mut Self| &mut this.options, row_height(cx) + crate::git_options::GAP, window, cx));
        div()
            .size_full()
            .relative()
            .child(render_command("git pull", CMD_WIDTH, cx))
            .child(div().absolute().left(px(CMD_WIDTH)).top_0().child(self.remote.clone()))
            .child(branch_cell(&self.branch, CMD_WIDTH + remote_width, &self.branch_origin))
            .children(tags)
    }
}

/// `ComboBoxWithAutoCompletion` as the dialogs make it: editable, the last of the field, with a
/// placeholder.
pub(crate) fn branch_field<V: 'static>(items: Vec<SharedString>, text: &str, cx: &mut Context<V>) -> Entity<ComboBox> {
    cx.new(|cx| {
        let mut combo = ComboBox::editable(items, text, cx);
        combo.set_flat(LAST_FIELD);
        if let Some(editor) = combo.editor() {
            editor.update(cx, |field, _| field.set_placeholder("Specify branch"));
        }
        combo
    })
}

/// The dialog renders again as the branch field and its text change.
pub(crate) fn observe_field<V: 'static>(field: &Entity<ComboBox>, cx: &mut Context<V>) {
    cx.observe(field, |_, _, cx| cx.notify()).detach();
    if let Some(editor) = field.read(cx).editor().cloned() {
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
    }
}

/// The branch field at `x`, its place in the window noted for its error's popup.
pub(crate) fn branch_cell(field: &Entity<ComboBox>, x: f32, origin: &Rc<Cell<Point<Pixels>>>) -> AnyElement {
    let origin = origin.clone();
    div()
        .absolute()
        .left(px(x))
        .right_0()
        .top_0()
        .child(canvas(move |bounds, _, _| origin.set(bounds.origin), |_, _, _, _| {}).absolute().size_full())
        .child(field.clone())
        .into_any_element()
}

/// `validateBranchExists`: some text, naming one of the items.
pub(crate) fn validate_branch(field: &Entity<ComboBox>, empty_message: &str, cx: &App) -> Option<String> {
    let text = field.read(cx).selected_text(cx).to_string();
    if text.is_empty() {
        return Some(empty_message.to_owned());
    }
    // `GitBranchUtil.equalBranches`: ignoring case where the file system does.
    let matches = |item: &SharedString| if cfg!(target_os = "linux") { item.as_ref() == text } else { item.eq_ignore_ascii_case(&text) };
    if !field.read(cx).items().iter().any(matches) {
        return Some("There is no matching branch.".to_owned());
    }
    None
}

/// The item the field's text names.
pub(crate) fn matching_item(field: &Entity<ComboBox>, cx: &App) -> String {
    let text = field.read(cx).selected_text(cx).to_string();
    field.read(cx).items().iter().find(|item| item.eq_ignore_ascii_case(&text)).map(|item| item.to_string()).unwrap_or(text)
}

/// `ComponentValidator`: the field outlined while invalid, and the error's popup while it has
/// the focus.
pub(crate) fn show_branch_error(
    field: &Entity<ComboBox>,
    error: Option<String>,
    tooltip: &ValidationTooltip,
    origin: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    field.update(cx, |combo, cx| combo.set_error(error.is_some(), cx));
    let focused = {
        use gpui::Focusable as _;
        field.focus_handle(cx).contains_focused(window, cx)
    };
    tooltip.show(error.filter(|_| focused).map(|error| (error, false)), origin, LAST_FIELD.outer.0, window, cx);
}
