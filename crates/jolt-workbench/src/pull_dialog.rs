// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/pull/GitPullDialog.kt
// - plugins/git4idea/backend/src/pull/GitPullOption.kt
// - plugins/git4idea/backend/src/config/GitPullSettings.java
// - plugins/git4idea/backend/src/ui/ComboBoxWithAutoCompletion.kt

//! The Pull dialog (`GitPullDialog`) for the project's one repository: "git pull", the remote and
//! the branch to pull, joined into one field; the options chosen from "Modify options" as tags
//! under it; Pull checks that the branch exists.

use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement, Render, SharedString, Size, Styled, Window, div, px,
    size,
};
use jolt_editor::box_editor::{box_with_editor_field, editor_of, suggest_items};
use jolt_git::RefKind;
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent, Flat};
use jolt_ui::keymap_text::shortcut_text;
use jolt_ui::popup_menu::{ActionKeystrokes, ActionShortcuts};
use jolt_ui::validation_popup::ValidationTooltip;

use crate::git::Repository;
use crate::git_options::{AFTER_REMOTE, GitOption, LAST_FIELD, MIDDLE_FIELD, Options, render_command, row_height};
use crate::workers;
use jolt_protocol::{GitInfo, GitMergeOption};

/// `CmdLabel`'s width for "git pull" (`JBDimension(85, …)`).
const CMD_WIDTH: f32 = 85.;
/// The branch field's least width (`minWidth("250")`), which takes the rest of the row.
const BRANCH_MIN_WIDTH: f32 = 250.;
/// The remote field's least width (`minWidth("90")`).
const REMOTE_MIN_WIDTH: f32 = 90.;
/// `GitMergeDialog.GIT_REF_PROTOTYPE_VALUE`, which the branch fields' widths come from.
pub(crate) const REF_PROTOTYPE: &str = "origin/long-enough-branch-name";
/// Where the chosen options are kept (`GitPullSettings.OPTIONS`).
const OPTIONS_KEY: &str = "Git.Pull.Settings.OPTIONS";
const POPUP_TITLE: &str = "Add Pull Options";
/// `IdeActions.ACTION_REFRESH`, whose shortcut fetches here.
const REFRESH: &str = "Refresh";
/// `FETCH_ACTION_SHORTCUT`, where that action has none.
const FETCH_SHORTCUT: &str = if cfg!(target_os = "macos") { "cmd-r" } else { "ctrl-f5" };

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

impl PullOption {
    /// As the merge takes it; a rebase is none.
    pub(crate) fn in_merge(self) -> Option<GitMergeOption> {
        Some(match self {
            Self::Rebase => return None,
            Self::FfOnly => GitMergeOption::FastForwardOnly,
            Self::NoFf => GitMergeOption::NoFastForward,
            Self::Squash => GitMergeOption::Squash,
            Self::NoCommit => GitMergeOption::NoCommit,
            Self::NoVerify => GitMergeOption::NoVerify,
        })
    }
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

/// Fetches a remote in the background, or says that there is none, then calls back.
pub(crate) type Fetch = Rc<dyn Fn(Option<String>, Box<dyn FnOnce(&mut App)>, &mut App)>;

pub(crate) struct PullDialog {
    root: jolt_util::machine_path::MachinePathBuf,
    repository: Repository,
    /// The name at its remote of the branch that the current one tracks.
    tracked: Option<String>,
    current: Option<String>,
    fetch: Fetch,
    /// The remotes' branches, without the remote's name, in natural order.
    branches: Vec<(String, Vec<String>)>,
    remote: Entity<ComboBox>,
    branch: Entity<ComboBox>,
    pub options: Options<PullOption>,
    /// Pull was pressed: the branch is checked as it changes (`startTrackingValidation`).
    validating: bool,
    tooltip: ValidationTooltip,
    _keys: gpui::Subscription,
}

/// `updateBranchesField`: the branch chosen if the remote has it, else the tracked one, else the remote's of the current
/// one's name, else nothing.
fn branch_to_select(chosen: Option<&str>, tracked: Option<&str>, current: Option<&str>, names: &[String]) -> String {
    let has = |name: &&str| names.iter().any(|branch| branch == name);
    chosen.filter(has).or(tracked).or(current.filter(has)).unwrap_or_default().to_owned()
}

/// `getFetchActionShortcut`.
fn is_fetch_shortcut(key: &gpui::Keystroke, cx: &App) -> bool {
    if ActionKeystrokes::of(REFRESH, cx).is_empty() {
        let own = gpui::Keystroke::parse(FETCH_SHORTCUT).ok();
        return own.is_some_and(|own| own.modifiers == key.modifiers && own.key == key.key);
    }
    ActionKeystrokes::matches(REFRESH, key, cx)
}

/// `getBranchesInRepo`: the remotes' branches.
fn remote_branches(refs: &[jolt_git::Ref], remotes: &[String]) -> Vec<(String, Vec<String>)> {
    let of_remote = |remote: &String| {
        let prefix = format!("{remote}/");
        let branches = refs.iter().filter(|r| r.kind == RefKind::RemoteBranch);
        let mut names: Vec<String> = branches.filter_map(|r| r.name.strip_prefix(&prefix).map(str::to_owned)).collect();
        names.sort_by(|a, b| jolt_ui::strings::natural_compare(a, b));
        (remote.clone(), names)
    };
    remotes.iter().map(of_remote).collect()
}

impl PullDialog {
    pub fn new(
        repository: &Repository,
        info: &GitInfo,
        root: jolt_util::machine_path::MachinePathBuf,
        fetch: Fetch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (refs, remotes, current) = (&info.refs, info.remote_names(), &info.head.branch);
        let tracked = current.as_ref().and_then(|current| {
            refs.iter().find(|r| r.kind == RefKind::LocalBranch && r.name == *current).and_then(|r| r.upstream.clone())
        });
        let branches = remote_branches(refs, &remotes);
        // `getDefaultOrFirstRemote` after the tracked remote.
        let selected_remote = tracked
            .as_ref()
            .and_then(|(remote, _)| remotes.iter().position(|r| r == remote))
            .or_else(|| remotes.iter().position(|r| r == "origin"))
            .unwrap_or(0);
        let names = branches.get(selected_remote).map(|(_, names)| names.clone()).unwrap_or_default();
        // `getNameForRemoteOperations`.
        let tracked = tracked.map(|(remote, upstream)| match upstream.strip_prefix(&format!("{remote}/")) {
            Some(name) => name.to_owned(),
            None => upstream,
        });
        let preselected = branch_to_select(None, tracked.as_deref(), current.as_deref(), &names);
        let remote = cx.new(|cx| {
            let mut combo = ComboBox::new(remotes.iter().map(|r| SharedString::from(r.clone())).collect(), selected_remote, cx);
            combo.set_simple_renderer();
            combo.set_flat(MIDDLE_FIELD);
            combo
        });
        let remote_width = remote.read(cx).preferred_width(window, cx).max(REMOTE_MIN_WIDTH);
        remote.update(cx, |combo, _| combo.set_width(remote_width));
        let branch =
            branch_field(names.iter().map(|n| SharedString::from(n.clone())).collect(), &preselected, AFTER_REMOTE, &root, window, cx);
        let own = || match cfg!(target_os = "macos") {
            true => shortcut_text(&[(false, false, false, true, "r")]),
            false => shortcut_text(&[(true, false, false, false, "f5")]),
        };
        let shortcut = ActionShortcuts::text(REFRESH, cx).filter(|text| !text.is_empty()).unwrap_or_else(|| own().into());
        branch.update(cx, |combo, _| combo.set_popup_hint(Some(format!("Press {shortcut} to update branches").into())));
        cx.subscribe(&remote, |this, _, _: &ComboBoxEvent, cx| this.update_branches(cx)).detach();
        observe_field(&branch, cx);
        // `registerCustomShortcutSet` on the branch's field.
        let (this, focus) = (cx.weak_entity(), gpui::Focusable::focus_handle(branch.read(cx), cx));
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if focus.is_focused(window) && is_fetch_shortcut(&event.keystroke, cx) {
                cx.stop_propagation();
                let this = this.clone();
                cx.defer(move |cx| drop(this.update(cx, |this, cx| this.fetch(cx))));
            }
        });
        cx.on_release(|this: &mut Self, cx| {
            this.tooltip.close(cx);
            this.options.close_popup(cx);
        })
        .detach();
        // `GitPullSettings`: the options chosen last time.
        let options = Options::new(Options::restore(jolt_settings::ProjectProperties::get(&root, OPTIONS_KEY)));
        Self {
            root,
            repository: repository.clone(),
            tracked,
            current: current.clone(),
            fetch,
            _keys: keys,
            branches,
            remote,
            branch,
            options,
            validating: preselected.is_empty(),
            tooltip: ValidationTooltip::default(),
        }
    }

    /// The remote chosen, if there is one.
    fn remote_name(&self, cx: &App) -> Option<String> {
        self.branches.get(self.remote.read(cx).selected()).map(|(remote, _)| remote.clone())
    }

    /// `updateBranchesField`: the remote's branches, and one of them chosen.
    fn update_branches(&mut self, cx: &mut Context<Self>) {
        let names = self.branches.get(self.remote.read(cx).selected()).map(|(_, names)| names.clone()).unwrap_or_default();
        let combo = self.branch.read(cx);
        let chosen = combo.completed_item(cx).and_then(|item| combo.items().get(item)).map(|item| item.to_string());
        let branch = branch_to_select(chosen.as_deref(), self.tracked.as_deref(), self.current.as_deref(), &names);
        // `startTrackingValidation`.
        self.validating |= branch.is_empty();
        self.branch.update(cx, |combo, cx| combo.replace_items(names.into_iter().map(Into::into).collect(), &branch, cx));
        cx.notify();
    }

    /// `performFetch`: the remote's branches are read again once it is fetched, unless another is chosen by then.
    fn fetch(&mut self, cx: &mut Context<Self>) {
        self.branch.update(cx, |combo, cx| combo.close_list(cx));
        let (remote, this) = (self.remote_name(cx), cx.weak_entity());
        let fetched = remote.clone();
        let then = move |cx: &mut App| {
            this.update(cx, |this, cx| {
                let repository = this.repository.clone();
                let refs = Box::pin(async move { repository.refs().await.unwrap_or_default() });
                let read = workers::then(refs, this, cx, move |this, refs, cx| {
                    let remotes: Vec<String> = this.branches.iter().map(|(remote, _)| remote.clone()).collect();
                    this.branches = remote_branches(&refs, &remotes);
                    if this.remote_name(cx) == fetched {
                        this.update_branches(cx);
                    }
                });
                workers::detach(read);
            })
            .ok();
        };
        (self.fetch.clone())(remote, Box::new(then), cx);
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
    pub fn try_accept(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.validating = true;
        cx.notify();
        let valid = self.validation(cx).is_none();
        if !valid {
            focus_field(&self.branch, window, cx);
        }
        valid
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

    pub fn render_link(&self, cx: &mut Context<Self>) -> AnyElement {
        Options::render_link(|this: &mut Self| &mut this.options, POPUP_TITLE, cx)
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
        let branch = branch_cell(&self.branch, CMD_WIDTH + remote_width, error, &self.tooltip, cx);
        let tags = (!self.options.chosen.is_empty())
            .then(|| self.options.render_tags(|this: &mut Self| &mut this.options, row_height(cx) + crate::git_options::GAP, window, cx));
        div()
            .size_full()
            .relative()
            .child(render_command("git pull", CMD_WIDTH, cx))
            .child(div().absolute().left(px(CMD_WIDTH)).top_0().child(self.remote.clone()))
            .child(branch)
            .children(tags)
    }
}

/// The branch's field of Merge and Pull, the last in its row.
pub(crate) fn branch_field<V: 'static>(
    items: Vec<SharedString>,
    text: &str,
    flat: Flat,
    root: &jolt_util::machine_path::MachinePath,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Entity<ComboBox> {
    completed_field(items, text, "Specify branch", flat, root, window, cx)
}

/// `ComboBoxWithAutoCompletion` as the dialogs make it: editable, with a placeholder, the items like what is typed suggested.
pub(crate) fn completed_field<V: 'static>(
    items: Vec<SharedString>,
    text: &str,
    placeholder: &str,
    flat: Flat,
    root: &jolt_util::machine_path::MachinePath,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Entity<ComboBox> {
    let field = cx.new(|cx| {
        let mut combo = box_with_editor_field(items, text, window, cx);
        combo.set_flat(flat);
        combo.set_prototype(REF_PROTOTYPE, false);
        combo
    });
    if let Some(editor) = editor_of(&field, cx) {
        editor.update(cx, |editor, cx| editor.set_embedded(placeholder.to_owned(), cx));
    }
    let name = SharedString::from(root.file_name().unwrap_or_default().to_string_lossy().into_owned());
    let project = (name, root.to_owned());
    suggest_items(&field, move |page, cx| jolt_settings::open_at(Some(project.clone()), page, cx), cx);
    field
}

/// The dialog renders again as the branch field and its text change.
pub(crate) fn observe_field<V: 'static>(field: &Entity<ComboBox>, cx: &mut Context<V>) {
    cx.observe(field, |_, _, cx| cx.notify()).detach();
    if let Some(editor) = editor_of(field, cx) {
        cx.observe(&editor, |_, _, cx| cx.notify()).detach();
    }
}

/// The branch field at `x`, with what is wrong with it.
pub(crate) fn branch_cell(
    field: &Entity<ComboBox>,
    x: f32,
    error: Option<String>,
    tooltip: &ValidationTooltip,
    cx: &mut App,
) -> AnyElement {
    let cell = div().absolute().left(px(x)).right_0().top_0().child(field.clone());
    cell.child(field_error(field, error, tooltip, LAST_FIELD.outer.0, cx)).into_any_element()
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

/// `OkAction.doAction`: the first field that is wrong takes the focus.
pub(crate) fn focus_field(field: &Entity<ComboBox>, window: &mut Window, cx: &mut App) {
    use gpui::Focusable as _;
    let focus = field.focus_handle(cx);
    window.focus(&focus, cx);
}

/// The item the field's text names.
pub(crate) fn matching_item(field: &Entity<ComboBox>, cx: &App) -> String {
    let text = field.read(cx).selected_text(cx).to_string();
    field.read(cx).items().iter().find(|item| item.eq_ignore_ascii_case(&text)).map(|item| item.to_string()).unwrap_or(text)
}

/// `ComponentValidator`: the field outlined while invalid, with the error's popup over it. The dialog checks it again only
/// for another error (`DialogWrapper.setErrorInfoAll`).
pub(crate) fn field_error(
    field: &Entity<ComboBox>,
    error: Option<String>,
    tooltip: &ValidationTooltip,
    top_inset: f32,
    cx: &mut App,
) -> impl IntoElement + use<> {
    use gpui::Focusable as _;
    field.update(cx, |combo, cx| combo.set_error(error.is_some(), cx));
    tooltip.over(error.map(|error| (error, false)), field.focus_handle(cx), "", top_inset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_branch_chosen_for_a_remote() {
        let names = ["feature".to_owned(), "main".to_owned()];
        assert_eq!(branch_to_select(Some("feature"), Some("main"), None, &names), "feature");
        assert_eq!(branch_to_select(Some("gone"), None, Some("main"), &names), "main");
        assert_eq!(branch_to_select(Some("gone"), None, Some("other"), &names), "");
        // The tracked one, whether or not this remote has it.
        assert_eq!(branch_to_select(None, Some("theirs"), Some("main"), &names), "theirs");
    }
}
