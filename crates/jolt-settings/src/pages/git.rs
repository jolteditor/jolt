// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/config/GitVcsPanel.kt
// - plugins/git4idea/backend/src/config/GitVcsApplicationSettings.java
// - plugins/git4idea/shared/src/git4idea/config/GitVcsOptions.kt
// - plugins/git4idea/backend/src/config/GitExecutableSelectorPanel.kt
// - platform/vcs-impl/src/com/intellij/util/ui/VcsExecutablePathSelector.java
// - plugins/git4idea/backend/src/config/gpg/GpgSignConfigurableRow.kt
// - plugins/git4idea/shared/src/git4idea/config/GitVcsOptions.kt

//! The Version Control > Git page (`GitVcsPanel`): the git executable, then the Commit, Push and
//! Update groups, fetching tags, the credential helper and the Stash group. The staging area
//! option switches the Commit tool window to staging.

use futures::future::BoxFuture;
use gpui::{
    App, AppContext as _, Context, Entity, Global, IntoElement, ParentElement, Render, SharedString, Styled, Subscription, Window, div, px,
};
use jolt_ui::answers;
use jolt_ui::browse_field::{Browse, BrowseField};
use jolt_ui::button::Button;
use jolt_ui::checkbox::{CheckBox, RadioGroup};
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent};
use jolt_ui::expandable_field::{ExpandableField, Parts};
use jolt_ui::filter_component::FilterComponent;
use jolt_ui::spinner::Spinner;
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::{ActiveTheme, FontMetrics};
use serde_json::{Map, Value};

use crate::LogProperties;
use crate::form::{Cell, Padding, Row, SMALL_GAP, layout};
use crate::paths_filter::{PathsFilter, PathsFilterUi};
use crate::text::{control_text, message};

const GIT: &str = "messages.GitBundle";
const VCS: &str = "messages.VcsBundle";

/// The most megabytes to warn of a larger file.
const LARGEST_FILES: i64 = 100_000;

/// The Git options (`GitVcsApplicationSettings` and `GitVcsProjectSettings`), with their
/// defaults.
#[derive(Clone, Debug, PartialEq)]
pub struct GitOptions {
    pub executable: String,
    pub executable_for_project: bool,
    pub exclude_ignored: bool,
    pub staging_area: bool,
    pub warn_crlf: bool,
    pub warn_detached_head: bool,
    pub warn_large_files: bool,
    pub large_files_mb: u32,
    pub warn_bad_file_names: bool,
    pub cherry_pick_suffix: bool,
    pub auto_update_on_push: bool,
    pub push_dialog: bool,
    pub push_dialog_protected_only: bool,
    pub protected_branches: String,
    /// "Load branch protection rules from GitHub" (`GitSharedSettings`).
    pub github_protection_rules: bool,
    /// `UpdateMethod`: rebase rather than merge.
    pub update_rebase: bool,
    /// `GitSaveChangesPolicy`: stash rather than shelve.
    pub save_with_stash: bool,
    /// `GitIncomingRemoteCheckStrategy`: FETCH, or LS_REMOTE when only checking, or NONE.
    pub auto_fetch: bool,
    pub check_remote: bool,
    /// `GitFetchTagsMode`, by its index: Auto, Sync, Always, Never.
    pub fetch_tags: usize,
    pub credential_helper: bool,
    pub combine_stashes_and_shelves: bool,
    /// Compare stashed changes with the local version rather than the parent commit.
    pub stash_diff_with_local: bool,
}

impl Default for GitOptions {
    fn default() -> Self {
        Self {
            executable: String::new(),
            executable_for_project: false,
            exclude_ignored: false,
            staging_area: false,
            warn_crlf: true,
            warn_detached_head: true,
            warn_large_files: true,
            large_files_mb: 50,
            warn_bad_file_names: true,
            cherry_pick_suffix: true,
            auto_update_on_push: false,
            push_dialog: true,
            push_dialog_protected_only: false,
            protected_branches: "master;main".into(),
            github_protection_rules: true,
            update_rebase: false,
            save_with_stash: false,
            auto_fetch: false,
            check_remote: true,
            fetch_tags: 0,
            credential_helper: false,
            combine_stashes_and_shelves: false,
            stash_diff_with_local: true,
        }
    }
}

impl Global for GitOptions {}

macro_rules! bool_fields {
    ($($field:ident),*) => {
        impl GitOptions {
            pub fn to_json(&self) -> Map<String, Value> {
                let mut map = Map::new();
                $(map.insert(stringify!($field).into(), Value::Bool(self.$field));)*
                map.insert("executable".into(), Value::from(self.executable.clone()));
                map.insert("large_files_mb".into(), Value::from(self.large_files_mb));
                map.insert("protected_branches".into(), Value::from(self.protected_branches.clone()));
                map.insert("fetch_tags".into(), Value::from(self.fetch_tags));
                map
            }

            pub fn from_json(map: &Map<String, Value>) -> Self {
                let mut options = Self::default();
                $(if let Some(value) = map.get(stringify!($field)).and_then(Value::as_bool) { options.$field = value; })*
                if let Some(value) = map.get("executable").and_then(Value::as_str) { options.executable = value.to_owned(); }
                if let Some(value) = map.get("large_files_mb").and_then(Value::as_u64) { options.large_files_mb = value as u32; }
                if let Some(value) = map.get("protected_branches").and_then(Value::as_str) { options.protected_branches = value.to_owned(); }
                if let Some(value) = map.get("fetch_tags").and_then(Value::as_u64) { options.fetch_tags = (value as usize).min(FETCH_TAG_MODES.len() - 1); }
                options
            }
        }
    };
}

bool_fields!(
    executable_for_project,
    exclude_ignored,
    staging_area,
    warn_crlf,
    warn_detached_head,
    warn_large_files,
    warn_bad_file_names,
    cherry_pick_suffix,
    auto_update_on_push,
    push_dialog,
    push_dialog_protected_only,
    github_protection_rules,
    update_rebase,
    save_with_stash,
    auto_fetch,
    check_remote,
    credential_helper,
    combine_stashes_and_shelves,
    stash_diff_with_local
);

/// `GitFetchTagsMode`: each mode's name and grey description (its `git fetch` option when it has
/// no description of its own).
const FETCH_TAG_MODES: [(&str, &str); 4] = [
    ("settings.git.fetch.tag.mode.default", "settings.git.fetch.tag.mode.default.description"),
    ("settings.git.fetch.tag.mode.prune", "--prune-tags"),
    ("settings.git.fetch.tag.mode.always", "--tags"),
    ("settings.git.fetch.tag.mode.never", "--no-tags"),
];

/// The paths' name among a log's filters (`STRUCTURE_FILTER`).
const PATHS: &str = "structure";

fn project_root(cx: &App) -> Option<jolt_util::machine_path::MachinePathBuf> {
    cx.try_global::<crate::ProjectRoot>().and_then(|root| root.0.clone())
}

fn kept_update_paths(cx: &App) -> Option<Vec<String>> {
    LogProperties::of_updates(&project_root(cx)?).filter_values(PATHS)
}

/// Whether git signs the commits of a project, and with which key.
pub struct GitSigning {
    pub is_on: bool,
    pub key: Option<String>,
}

/// Has the project's worker asked; there is nothing outside a repository. The workbench does that.
#[derive(Clone, Copy)]
pub struct ReadGitSigning(pub fn(&jolt_util::machine_path::MachinePath, &mut App) -> BoxFuture<'static, Option<GitSigning>>);

impl gpui::Global for ReadGitSigning {}

/// How the commits of the open project are signed.
pub(super) fn read_signing(cx: &mut App) -> BoxFuture<'static, Option<GitSigning>> {
    match project_root(cx).zip(cx.try_global::<ReadGitSigning>().copied()) {
        Some((root, read)) => (read.0)(&root, cx),
        None => Box::pin(std::future::ready(None)),
    }
}

/// `GpgSignConfigurableRow.getStatusLabelText` for the project's repository: whether its commits
/// are signed, and with which key.
fn gpg_status(signing: Option<GitSigning>, cx: &mut App) -> SharedString {
    match signing {
        None => message(GIT, "settings.label.sign.gpg.commits.no.roots.text", cx),
        Some(GitSigning { is_on: false, .. }) => message(GIT, "settings.label.sign.gpg.commits.not.configured.text", cx),
        Some(GitSigning { key: Some(key), .. }) => {
            message(GIT, "settings.label.sign.gpg.commits.enabled.text", cx).replace("{0}", &key).into()
        }
        Some(GitSigning { key: None, .. }) => message(GIT, "settings.label.sign.gpg.commits.enabled.no.key.selected.text", cx),
    }
}

/// The git executable found on the `PATH` (`GitExecutableDetector`), for the field's
/// placeholder.
fn detected_git() -> Option<String> {
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
        .map(|path| path.display().to_string())
}

pub struct GitPage {
    options: GitOptions,
    executable: Entity<TextField>,
    large_files: Entity<TextField>,
    protected_branches: Entity<TextField>,
    fetch_tags: Entity<ComboBox>,
    gpg_status: SharedString,
    /// The paths that the commits an update brings are filtered by, and the filter's focus.
    update_paths: Option<Vec<String>>,
    filter_focus: gpui::FocusHandle,
    width: f32,
    preferred_width: f32,
    _subscriptions: Vec<Subscription>,
}

impl GitPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let options = cx.try_global::<GitOptions>().cloned().unwrap_or_default();
        let field = |text: &str, placeholder: Option<String>, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut field = TextField::new(cx);
                field.set_text(text, cx);
                if let Some(placeholder) = placeholder {
                    field.set_empty_text(placeholder);
                }
                field
            })
        };
        let executable = field(&options.executable, detected_git().map(|path| format!("Auto-detected: {path}")), cx);
        let large_files = field(&options.large_files_mb.to_string(), None, cx);
        let protected_branches = field(&options.protected_branches, None, cx);
        let modes: Vec<SharedString> = FETCH_TAG_MODES.iter().map(|(name, _)| message(GIT, name, cx)).collect();
        let descriptions: Vec<Option<SharedString>> = FETCH_TAG_MODES
            .iter()
            .map(|(_, description)| Some(if description.starts_with("--") { (*description).into() } else { message(GIT, description, cx) }))
            .collect();
        let fetch_tags = cx.new(|cx| {
            let mut combo = ComboBox::new(modes, options.fetch_tags, cx);
            combo.set_secondary(descriptions, cx);
            combo
        });
        let mut subscriptions: Vec<Subscription> = [&executable, &large_files, &protected_branches]
            .into_iter()
            .map(|field| cx.subscribe(field, |_, _, _: &TextFieldEvent, cx| cx.notify()))
            .collect();
        subscriptions.push(cx.subscribe(&fetch_tags, |page, _, event: &ComboBoxEvent, cx| {
            let ComboBoxEvent::Changed(index) = event;
            page.options.fetch_tags = *index;
            cx.notify();
        }));
        let mut this = Self {
            options,
            executable,
            large_files,
            protected_branches,
            fetch_tags,
            gpg_status: SharedString::default(),
            update_paths: kept_update_paths(cx),
            filter_focus: cx.focus_handle().tab_stop(true),
            width: 0.,
            preferred_width: 0.,
            _subscriptions: subscriptions,
        };
        let signing = read_signing(cx);
        answers::detach(answers::then(signing, &mut this, cx, |this, signing, cx| {
            this.gpg_status = gpg_status(signing, cx);
            cx.notify();
        }));
        this
    }

    /// The page's options with the fields' text; a size that does not parse keeps the applied one.
    fn current(&self, cx: &App) -> GitOptions {
        let applied = cx.try_global::<GitOptions>().cloned().unwrap_or_default();
        GitOptions {
            executable: jolt_ui::browse_field::path(&self.executable, cx).trim().to_owned(),
            large_files_mb: Spinner::value(&self.large_files, 1., LARGEST_FILES as f64, cx).map_or(applied.large_files_mb, |mb| mb as u32),
            protected_branches: self.protected_branches.read(cx).text().to_owned(),
            ..self.options.clone()
        }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    /// The panel's width: the scroll pane shows all of its preferred width.
    fn panel_width(&self) -> f32 {
        self.width.max(self.preferred_width)
    }

    pub fn is_modified(&self, cx: &App) -> bool {
        self.current(cx) != cx.try_global::<GitOptions>().cloned().unwrap_or_default() || self.update_paths != kept_update_paths(cx)
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let options = self.current(cx);
        self.options = options.clone();
        if let Some(root) = project_root(cx).filter(|_| self.update_paths != kept_update_paths(cx)) {
            LogProperties::of_updates(&root).set_filter_values(PATHS, self.update_paths.as_deref());
        }
        cx.set_global(options);
        cx.refresh_windows();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        *self = Self::new(cx);
        cx.notify();
    }

    fn checkbox(
        &self,
        id: &'static str,
        text: SharedString,
        checked: bool,
        set: fn(&mut GitOptions, bool),
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Cell {
        // Saved but not applied yet, marked as unported.
        const UNAPPLIED: &[&str] = &[
            "git-crlf",
            "git-detached",
            "git-large-files",
            "git-bad-names",
            "git-push-dialog",
            "git-push-protected",
            "git-github-rules",
            "git-check-remote",
            "git-credential-helper",
            "git-combine-stashes",
            "git-stash-local",
            "git-exclude-ignored",
            "git-auto-fetch",
        ];
        self.toggle(CheckBox::new(id, text.clone(), checked).unported_when(UNAPPLIED.contains(&id)), text, set, window, cx)
    }

    /// A radio button of a buttons group whose option is `option`: selected while it is `value`,
    /// selecting it sets it.
    fn radio(
        &self,
        id: &'static str,
        text: SharedString,
        group: &RadioGroup,
        option: fn(&mut GitOptions) -> &mut bool,
        value: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Cell {
        let width = CheckBox::width(&text, window, cx);
        let selected = *option(&mut self.options.clone()) == value;
        let page = cx.weak_entity();
        let radio = CheckBox::radio(id, text.clone(), selected).in_group(group).on_toggle(move |_, _, cx| {
            page.update(cx, |page, cx| {
                *option(&mut page.options) = value;
                cx.notify();
            })
            .ok();
        });
        Cell::checkbox(radio, width).searchable(text)
    }

    fn toggle(&self, check: CheckBox, text: SharedString, set: fn(&mut GitOptions, bool), window: &Window, cx: &mut Context<Self>) -> Cell {
        let width = CheckBox::width(&text, window, cx);
        let page = cx.weak_entity();
        let check = check.on_toggle(move |checked, _, cx| {
            page.update(cx, |page, cx| {
                set(&mut page.options, checked);
                cx.notify();
            })
            .ok();
        });
        Cell::checkbox(check, width).searchable(text)
    }

    /// The git executable's panel (`VcsExecutablePathSelector`, a `GridBag` of its own): the
    /// label, the path field with its browse button and the Test button 10 pixels apart (the
    /// default gap), and the project override check box under the field. It fills the row.
    fn executable_panel(&self, width: f32, window: &Window, cx: &mut Context<Self>) -> Cell {
        const HGAP: f32 = 10.;
        let field_height = jolt_ui::form::field_height(cx);
        let label = control_text(VCS, "executable.select.label", cx).replace("{0}", "Git");
        let test = message(VCS, "executable.test", cx);
        let check_text = message(VCS, "executable.project.override", cx);
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let label_width = f32::from(java_string_width(&jolt_ui::mnemonic::without_marker(&label), &font, theme.ui_font_size, window));
        let label_height = FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, gpui::FontWeight::NORMAL, cx).height as f32;
        let test_width = Button::width(&test, window, cx);
        let field_x = label_width + HGAP;
        let field_width = (width - field_x - HGAP - test_width).max(0.);
        let check = self.checkbox(
            "git-project-executable",
            check_text.clone(),
            self.options.executable_for_project,
            |o, v| o.executable_for_project = v,
            window,
            cx,
        );
        let label_cell = Cell::label(label.clone(), window, cx);
        // The check box's row, then the error line's 4 pixel inset.
        let height = field_height + check.height + 4.;
        let element = div()
            .relative()
            .w(px(width))
            .h(px(height))
            // `GridBagConstraints.WEST`: the label centered in the field's row.
            .child(div().absolute().left_0().top(px(((field_height - label_height) / 2.).floor())).child(label_cell.element))
            .child(div().absolute().left(px(field_x)).top_0().child(BrowseField::new(self.executable.clone(), field_width, Browse::File)))
            .child(div().absolute().left(px(width - test_width)).top_0().child(Button::new("git-test", test.clone()).unported()))
            .child(div().absolute().left(px(field_x)).top(px(field_height)).child(check.element));
        // The field takes what is left, so the check box's column is what the panel needs.
        let mut cell = Cell::new(element, width, height, Padding::default(), None).filling(field_x + check.width);
        cell.is_panel = true;
        cell.align_top = true;
        cell.search = vec![label.into(), test, check_text];
        cell
    }
}

impl Render for GitPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let o = self.options.clone();
        let staging_comment = message(GIT, "settings.enable.staging.area.comment", cx);
        let theme = cx.theme();
        let info = theme.color_or("Label.infoForeground", 0x868A91);
        let editor_family = theme.editor_font().family;
        let spinner_width = Spinner::width(LARGEST_FILES, window, cx);
        let gpg_button = message(GIT, "settings.sign.gpg.configure.link.text", cx);
        let gpg_button_width = Button::width(&gpg_button, window, cx);
        let gpg_status = self.gpg_status.clone();
        let fetch_tags_width = self.fetch_tags.read(cx).preferred_width(window, cx);
        // `GpgSignConfigurableRow`'s status: a label in the context help's color, not searched.
        let status_label = {
            let label = Cell::label_colored(gpg_status, info, window, cx);
            Cell::new(label.element, label.width, label.height, Padding::default(), label.baseline)
        };
        let filter_label = message(GIT, "settings.filter.update.info", cx);
        let (update, save, stash) = (RadioGroup::default(), RadioGroup::default(), RadioGroup::default());
        let rows = vec![
            Row::new(vec![self.executable_panel(self.panel_width(), window, cx)]),
            Row::new(vec![self.checkbox(
                "git-exclude-ignored",
                message(VCS, "ignored.file.ignored.to.excluded.label", cx),
                o.exclude_ignored,
                |o, v| o.exclude_ignored = v,
                window,
                cx,
            )]),
            Row::group(message(GIT, "settings.commit.group.title", cx)),
            Row::new(vec![self.checkbox(
                "git-staging",
                message(GIT, "settings.enable.staging.area", cx),
                o.staging_area,
                |o, v| o.staging_area = v,
                window,
                cx,
            )])
            .indent(1),
            Row::comment(staging_comment, true).indent(1),
            Row::new(vec![self.checkbox("git-crlf", message(GIT, "settings.crlf", cx), o.warn_crlf, |o, v| o.warn_crlf = v, window, cx)])
                .indent(1),
            Row::new(vec![self.checkbox(
                "git-detached",
                message(GIT, "settings.detached.head", cx),
                o.warn_detached_head,
                |o, v| o.warn_detached_head = v,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![
                self.checkbox(
                    "git-large-files",
                    message(GIT, "settings.large.files", cx),
                    o.warn_large_files,
                    |o, v| o.warn_large_files = v,
                    window,
                    cx,
                )
                .gap(SMALL_GAP),
                Cell::field(Spinner::new(self.large_files.clone(), 1, LARGEST_FILES).enabled(o.warn_large_files), spinner_width)
                    .gap(SMALL_GAP),
                Cell::label(message(GIT, "settings.large.files.suffix", cx), window, cx),
            ])
            .indent(1),
            Row::new(vec![self.checkbox(
                "git-bad-names",
                message(GIT, "settings.bad.file.names", cx),
                o.warn_bad_file_names,
                |o, v| o.warn_bad_file_names = v,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![self.checkbox(
                "git-cherry-pick",
                message(GIT, "settings.add.suffix", cx),
                o.cherry_pick_suffix,
                |o, v| o.cherry_pick_suffix = v,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![Cell::button(Button::new("git-gpg", gpg_button.clone()).unported(), gpg_button, gpg_button_width), status_label])
                .indent(1),
            Row::group(message(GIT, "settings.push.group.title", cx)),
            Row::new(vec![self.checkbox(
                "git-auto-update",
                message(GIT, "settings.auto.update.on.push.rejected", cx),
                o.auto_update_on_push,
                |o, v| o.auto_update_on_push = v,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![self.checkbox(
                "git-push-dialog",
                message(GIT, "settings.push.dialog", cx),
                o.push_dialog,
                |o, v| o.push_dialog = v,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![
                self.toggle(
                    CheckBox::new(
                        "git-push-protected",
                        message(GIT, "settings.push.dialog.for.protected.branches", cx),
                        o.push_dialog_protected_only,
                    )
                    .enabled(o.push_dialog)
                    .unported(),
                    message(GIT, "settings.push.dialog.for.protected.branches", cx),
                    |o, v| o.push_dialog_protected_only = v,
                    window,
                    cx,
                ),
            ])
            .indent(2),
            // `ExpandableTextFieldWithReadOnlyText`: the editor's font, filling the row.
            Row::labeled(
                message(GIT, "settings.protected.branched", cx),
                vec![{
                    let width = self.protected_branches_width(window, cx);
                    let field = ExpandableField::new(self.protected_branches.clone(), width, Parts::Semicolons);
                    Cell::field(field, width).font_family(editor_family).filling(0.)
                }],
            )
            .indent(1),
            Row::new(vec![self.checkbox(
                "git-github-rules",
                message(GIT, "settings.synchronize.branch.protection.rules", cx),
                o.github_protection_rules,
                |o, v| o.github_protection_rules = v,
                window,
                cx,
            )])
            .indent(2),
            Row::comment(message(GIT, "settings.synchronize.branch.protection.rules.description", cx), true).indent(2),
            Row::group(message(GIT, "settings.update.group.title", cx)),
            Row::labeled(
                message(GIT, "settings.update.method", cx),
                vec![
                    self.radio(
                        "git-update-merge",
                        message(GIT, "settings.git.update.method.merge", cx),
                        &update,
                        |o| &mut o.update_rebase,
                        false,
                        window,
                        cx,
                    ),
                    self.radio(
                        "git-update-rebase",
                        message(GIT, "settings.git.update.method.rebase", cx),
                        &update,
                        |o| &mut o.update_rebase,
                        true,
                        window,
                        cx,
                    ),
                ],
            )
            .independent()
            .indent(1),
            Row::labeled(
                message(GIT, "settings.clean.working.tree", cx),
                vec![
                    self.radio(
                        "git-save-stash",
                        message(GIT, "local.changes.save.policy.stash", cx),
                        &save,
                        |o| &mut o.save_with_stash,
                        true,
                        window,
                        cx,
                    ),
                    self.radio(
                        "git-save-shelve",
                        message(GIT, "local.changes.save.policy.shelve", cx),
                        &save,
                        |o| &mut o.save_with_stash,
                        false,
                        window,
                        cx,
                    ),
                ],
            )
            .independent()
            .indent(1),
            Row::labeled(filter_label, vec![self.filter_cell(window, cx)]).independent().indent(1),
            Row::new(vec![self.checkbox(
                "git-auto-fetch",
                message(GIT, "settings.git.auto.fetch.text", cx),
                o.auto_fetch,
                |o, v| o.auto_fetch = v,
                window,
                cx,
            )])
            .indent(1),
            Row::new(vec![
                self.toggle(
                    CheckBox::new("git-check-remote", message(GIT, "settings.git.check.remote.text", cx), o.check_remote)
                        .enabled(!o.auto_fetch)
                        .unported(),
                    message(GIT, "settings.git.check.remote.text", cx),
                    |o, v| o.check_remote = v,
                    window,
                    cx,
                ),
            ])
            .indent(1),
            Row::labeled(
                message(GIT, "settings.git.fetch.tags.label", cx),
                vec![
                    Cell::combo(self.fetch_tags.clone(), fetch_tags_width).searchable_items(super::appearance::items(&self.fetch_tags, cx)),
                ],
            )
            .independent()
            .top_gap(crate::form::MEDIUM_ROW_GAP),
            Row::new(vec![self.checkbox(
                "git-credential-helper",
                message(GIT, "settings.credential.helper", cx),
                o.credential_helper,
                |o, v| o.credential_helper = v,
                window,
                cx,
            )]),
            Row::group(message(GIT, "settings.stash", cx)),
            Row::new(vec![self.checkbox(
                "git-combine-stashes",
                message(GIT, "settings.enable.stashes.and.shelves", cx),
                o.combine_stashes_and_shelves,
                |o, v| o.combine_stashes_and_shelves = v,
                window,
                cx,
            )])
            .indent(1),
            // `buttonsGroup(title)`: the title without its gap below, 2 pixels above the buttons.
            Row::new(vec![Cell::label(message(GIT, "settings.stash.show.diff.group", cx), window, cx).no_bottom_gap()])
                .bottom_gap(crate::form::BUTTON_GROUP_HEADER_BOTTOM_GAP)
                .indent(1),
            Row::new(vec![self.radio(
                "git-stash-local",
                message(GIT, "settings.stash.show.diff.with.local", cx),
                &stash,
                |o| &mut o.stash_diff_with_local,
                true,
                window,
                cx,
            )])
            .indent(2),
            Row::new(vec![self.radio(
                "git-stash-head",
                message(GIT, "settings.stash.show.diff.with.head", cx),
                &stash,
                |o| &mut o.stash_diff_with_local,
                false,
                window,
                cx,
            )])
            .indent(2),
        ];
        let (form, width, height) = layout(rows, Some(self.panel_width()), window, cx);
        if width != self.preferred_width {
            self.preferred_width = width;
            cx.notify();
        }
        div().w(px(self.panel_width())).h(px(height)).child(form)
    }
}

impl GitPage {
    /// The protected branches field fills its row (`align(AlignX.FILL)`): from the label's end to
    /// the panel's edge, with its focus room past it.
    fn protected_branches_width(&self, window: &Window, cx: &mut Context<Self>) -> f32 {
        let label = message(GIT, "settings.protected.branched", cx);
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let label_width = f32::from(java_string_width(&label, &font, theme.ui_font_size, window));
        (self.panel_width() - crate::form::INDENT - label_width - SMALL_GAP + 3. + 3.).max(60.)
    }

    /// The filter of the commits that an update brings (`updateProjectInfoFilter`), as a field. Its insets count as padding above and
    /// below only: it starts at the label's gap and rises 4 pixels above it.
    fn filter_cell(&self, window: &Window, cx: &mut Context<Self>) -> Cell {
        const INSET: i32 = 4;
        let all = message("messages.VcsLogBundle", "vcs.log.filter.all", cx);
        let ui = cx.try_global::<PathsFilterUi>().map(|ui| (ui.text, ui.tooltip, ui.show));
        let paths = self.update_paths.as_deref();
        let value = ui.zip(paths).map(|((text, ..), paths)| SharedString::from(text(paths)));
        let tooltip = ui.zip(paths).map(|((_, tooltip, _), paths)| tooltip(paths, cx));
        let width = FilterComponent::field_width(value.as_ref().unwrap_or(&all), window, cx);
        let height = FilterComponent::preferred_height(cx);
        let baseline = Cell::label(all.clone(), window, cx).baseline.map(|baseline| baseline + INSET);
        let (project, paths) = (project_root(cx), self.update_paths.clone());
        let (page, reset_page) = (cx.weak_entity(), cx.weak_entity());
        let set = |page: &gpui::WeakEntity<Self>, paths, cx: &mut App| {
            _ = page.update(cx, |page, cx| {
                page.update_paths = paths;
                cx.notify();
            });
        };
        let filter = FilterComponent::new("git-update-paths", "")
            .as_field(all)
            .value(value)
            .tooltip(tooltip)
            .enabled(project.is_some())
            .track_focus(self.filter_focus.clone())
            .on_show_popup(move |bounds, window, cx| {
                let (Some((.., show)), Some(project_root), page) = (ui, project.clone(), page.clone()) else { return };
                let on_change = Box::new(move |paths, cx: &mut App| set(&page, paths, cx));
                show(PathsFilter { project_root, paths: paths.clone(), on_change }, bounds, window, cx);
            })
            .on_reset(move |_, cx| set(&reset_page, None, cx));
        let padding = Padding { top: INSET as f32, left: 0., bottom: INSET as f32, right: 0. };
        Cell::new(filter, width, height, padding, baseline)
    }
}

/// The texts the page shows, for the settings search (see `appearance::search_hits`).
pub(crate) fn search_hits(cx: &mut App) -> Vec<SharedString> {
    let mut hits = vec![message(VCS, "executable.select.label", cx).replace("{0}", "Git").into(), message(VCS, "executable.test", cx)];
    for key in ["executable.project.override", "ignored.file.ignored.to.excluded.label"] {
        hits.push(message(VCS, key, cx));
    }
    for key in [
        "settings.commit.group.title",
        "settings.enable.staging.area",
        "settings.crlf",
        "settings.detached.head",
        "settings.large.files",
        "settings.bad.file.names",
        "settings.add.suffix",
        "settings.push.group.title",
        "settings.auto.update.on.push.rejected",
        "settings.push.dialog",
        "settings.push.dialog.for.protected.branches",
        "settings.protected.branched",
        "settings.synchronize.branch.protection.rules",
        "settings.sign.gpg.configure.link.text",
        "settings.update.group.title",
        "settings.update.method",
        "settings.git.update.method.merge",
        "settings.git.update.method.rebase",
        "settings.clean.working.tree",
        "local.changes.save.policy.stash",
        "local.changes.save.policy.shelve",
        "settings.filter.update.info",
        "settings.git.auto.fetch.text",
        "settings.git.check.remote.text",
        "settings.git.fetch.tags.label",
        "settings.credential.helper",
        "settings.stash",
        "settings.enable.stashes.and.shelves",
        "settings.stash.show.diff.group",
        "settings.stash.show.diff.with.local",
        "settings.stash.show.diff.with.head",
    ] {
        hits.push(message(GIT, key, cx));
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn the_paths_of_updates_are_kept_once_applied(cx: &mut gpui::TestAppContext) {
        let root = jolt_util::machine_path::MachinePath::new("/made-up/git-page");
        crate::ProjectProperties::keep_in_memory(root);
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            cx.set_global(crate::ProjectRoot(Some(root.to_path_buf())));
        });
        let page = cx.new(|cx| GitPage::new(cx));
        let kept = || LogProperties::of_updates(root).filter_values(PATHS);
        let paths = Some(vec!["src/".to_owned()]);
        page.update(cx, |page, cx| {
            assert!(!page.is_modified(cx));
            page.update_paths = paths.clone();
            assert!(page.is_modified(cx));
            page.reset(cx);
            assert_eq!((page.update_paths.clone(), kept()), (None, None));
            page.update_paths = paths.clone();
            page.apply(cx);
            assert!(!page.is_modified(cx));
            assert_eq!(kept(), paths);
            page.update_paths = None;
            page.apply(cx);
            assert_eq!(kept(), None);
        });
    }
}
