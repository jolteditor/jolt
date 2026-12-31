// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/rebase/GitRebaseDialog.kt
// - plugins/git4idea/backend/src/rebase/GitRebaseOption.kt
// - plugins/git4idea/backend/src/config/GitRebaseSettings.java
// - plugins/git4idea/backend/src/branch/GitRebaseParams.kt (asCommandLineArguments)

//! The Rebase dialog (`GitRebaseDialog`) for the project's one repository: "git rebase" and the
//! base to rebase onto, the options from "Modify options" as tags under it. `--onto` puts the new
//! base in the command's row and the old one under it; "Select another branch to rebase" adds the
//! branch's field. Rebase checks that the revisions exist.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement, Render, SharedString, Size,
    StatefulInteractiveElement as _, Styled, Window, div, px, size,
};
use jolt_editor::box_editor::editor_of;
use jolt_git::RefKind;
use jolt_ui::combo_box::{ComboBox, Flat};
use jolt_ui::dialog::{DialogResult, DialogWrapper};
use jolt_ui::validation_popup::ValidationTooltip;
use jolt_ui::{ActiveTheme, icon};

use crate::git::Repository;
use crate::git_options::{CMD_COMPONENT_GAP, GitOption, MIDDLE_FIELD, Options, command_label, row_height};
use crate::workers;
use jolt_protocol::{GitInfo, GitRebaseOption, GitRebaseStart};

/// `CmdLabel`s' widths: "git rebase" 85, "--onto" 80.
const CMD_WIDTH: f32 = 85.;
const ONTO_WIDTH: f32 = 80.;
/// `SHORT_FIELD_LENGTH`, `LONG_FIELD_LENGTH`, and the upstream field's width alone in the row
/// (`updateUpstreamFieldConstraints`).
const SHORT_FIELD: f32 = 220.;
const LONG_FIELD: f32 = 310.;
const UPSTREAM_FIELD: f32 = 370.;
/// The rows' bottom gap (`customize(UnscaledGapsY(0, 6))`), between their visual bounds: the
/// flat fields' outer insets left out.
const ROW_GAP: f32 = 6.;
const FIELD_INSET: f32 = 2.;
/// The help button's icon (`InplaceButton` with `AllIcons.General.ContextHelp`), some tones stronger while the button is
/// hovered or focused (`HELP_BUTTON_ICON_FOCUSED`).
const HELP_ICON: &str = "expui/general/questionMark.svg";
const HELP_SIZE: f32 = 16.;
const HELP_FOCUSED_TONES: i32 = 3;
/// `rebase.dialog.help`.
const HELP_TEXT: &str = "Show Git rebase help";
const SETTINGS_KEY: &str = "Git.Rebase.Settings";
const POPUP_TITLE: &str = "Add Rebase Options";

/// `GitRebaseOption`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RebaseOption {
    SwitchBranch,
    Onto,
    RebaseMerges,
    KeepEmpty,
    Root,
    Interactive,
    UpdateRefs,
    Autosquash,
    NoAutosquash,
}

impl RebaseOption {
    /// As the rebase takes it, unless it is one that has fields of the dialog, or opens another.
    fn in_rebase(self) -> Option<GitRebaseOption> {
        Some(match self {
            Self::RebaseMerges => GitRebaseOption::RebaseMerges,
            Self::KeepEmpty => GitRebaseOption::KeepEmpty,
            Self::UpdateRefs => GitRebaseOption::UpdateRefs,
            Self::Autosquash => GitRebaseOption::Autosquash,
            Self::NoAutosquash => GitRebaseOption::NoAutosquash,
            _ => return None,
        })
    }
}

impl GitOption for RebaseOption {
    const ALL: &'static [Self] = &[
        Self::SwitchBranch,
        Self::Onto,
        Self::RebaseMerges,
        Self::KeepEmpty,
        Self::Root,
        Self::Interactive,
        Self::UpdateRefs,
        Self::Autosquash,
        Self::NoAutosquash,
    ];

    /// `getOption`: Git 2.18 and later have `--rebase-merges`.
    fn flag(self) -> &'static str {
        match self {
            Self::SwitchBranch => "",
            Self::Onto => "--onto",
            Self::RebaseMerges => "--rebase-merges",
            Self::KeepEmpty => "--keep-empty",
            Self::Root => "--root",
            Self::Interactive => "--interactive",
            Self::UpdateRefs => "--update-refs",
            Self::Autosquash => "--autosquash",
            Self::NoAutosquash => "--no-autosquash",
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::SwitchBranch => "Select another branch to rebase",
            Self::Onto => "Specify a new base for the rebased commits",
            Self::RebaseMerges => "Recreate commits topology",
            Self::KeepEmpty => "Do not remove empty commits during rebase",
            Self::Root => "Rebase all commits in the branch",
            Self::Interactive => "Edit commits before rebasing",
            Self::UpdateRefs => "Auto-update branches pointing to rebased commits",
            Self::Autosquash => "Auto-squash commits marked for fixup or squash",
            Self::NoAutosquash => "Override the Git config setting to disable automatic squashing",
        }
    }

    /// `isOptionEnabled`: the squash options exclude each other.
    fn allows(self, other: Self) -> bool {
        !matches!((self, other), (Self::Autosquash, Self::NoAutosquash) | (Self::NoAutosquash, Self::Autosquash))
    }

    fn separator_above(self) -> bool {
        self == Self::Interactive
    }

    /// `REBASE_FLAGS`: the options passed as they are, which show as tags.
    fn tagged(self) -> bool {
        !matches!(self, Self::SwitchBranch | Self::Onto)
    }

    /// The interactive rebase's editor isn't ported.
    fn available(self) -> bool {
        self != Self::Interactive
    }
}

/// The fields a validation error belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Upstream,
    Onto,
    Branch,
}

/// Which rows the fields are in and the widths they ask for, which depend on the options chosen before
/// (`updateTopPanel`, `updateBottomPanel`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct FieldPlaces {
    upstream_on_top: bool,
    branch_on_top: bool,
    /// `setMinimumAndPreferredWidth`; the branch's natural width until it is given one.
    upstream: f32,
    branch: Option<f32>,
}

impl FieldPlaces {
    fn update(&mut self, onto: bool, switch: bool) {
        // `updateTopPanel`.
        if !onto && !self.upstream_on_top {
            self.upstream_on_top = true;
            self.upstream = UPSTREAM_FIELD;
        }
        if switch && !onto {
            if !self.branch_on_top {
                self.branch_on_top = true;
                (self.upstream, self.branch) = (SHORT_FIELD, Some(SHORT_FIELD));
            }
        } else {
            self.branch_on_top = false;
            if self.upstream_on_top {
                self.upstream = UPSTREAM_FIELD;
            }
        }
        // `updateBottomPanel`.
        if onto {
            self.upstream_on_top = false;
        }
    }
}

pub(crate) struct RebaseDialog {
    root: jolt_util::machine_path::MachinePathBuf,
    repository: Repository,
    upstream: Entity<ComboBox>,
    onto: Entity<ComboBox>,
    branch: Entity<ComboBox>,
    pub options: Options<RebaseOption>,
    local_branches: Vec<String>,
    /// Whether `--onto` was chosen at the last change, to move the base between the fields as it
    /// toggles (`moveNewBaseValue`).
    onto_shown: bool,
    places: FieldPlaces,
    /// The branch field's natural width, measured once.
    natural_branch: f32,
    /// The options' changes that the fields follow.
    updated: usize,
    /// Rebase was pressed: revisions are checked from then on (`okActionTriggered`).
    ok_triggered: bool,
    is_rebasing: bool,
    accepted: bool,
    /// The revisions found not to exist, as last checked.
    invalid: Vec<(Field, String)>,
    /// What is wrong with each field, and the popup that says so.
    errors: [Option<String>; 3],
    tooltips: [ValidationTooltip; 3],
}

impl RebaseDialog {
    pub fn new(
        repository: &Repository,
        info: &GitInfo,
        root: jolt_util::machine_path::MachinePathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let refs = &info.refs;
        let sorted = |kind: RefKind| {
            let mut names: Vec<String> = refs.iter().filter(|r| r.kind == kind).map(|r| r.name.clone()).collect();
            names.sort_by(|a, b| jolt_ui::strings::natural_compare(a, b));
            names
        };
        let local_branches = sorted(RefKind::LocalBranch);
        // `updateBaseFields`: the local branches, the remote ones, then the tags.
        let refs: Vec<SharedString> =
            local_branches.iter().cloned().chain(sorted(RefKind::RemoteBranch)).chain(sorted(RefKind::Tag)).map(Into::into).collect();
        let mut field = |items: Vec<SharedString>, placeholder: &str, cx: &mut Context<Self>| {
            crate::pull_dialog::completed_field(items, "", placeholder, MIDDLE_FIELD, &root, window, cx)
        };
        let upstream = field(refs.clone(), "branch or hash", cx);
        let onto = field(refs, "new base (branch or hash)", cx);
        let branch = field(local_branches.iter().cloned().map(Into::into).collect(), "source branch", cx);
        let natural_branch = branch.read(cx).natural_width(window, cx);
        // The tags arrive once the dialog is laid out (`loadTagsInBackground`): the fields are measured again, and this one
        // alone has a size by then.
        upstream.update(cx, |combo, _| combo.set_prototype(crate::pull_dialog::REF_PROTOTYPE, true));
        for field in [&upstream, &onto, &branch] {
            crate::pull_dialog::observe_field(field, cx);
        }
        // `loadSettings`: the options, and the base used last if it still exists.
        let saved = jolt_settings::ProjectProperties::get(&root, SETTINGS_KEY);
        let options = Options::new(Options::restore(saved.as_ref().and_then(|value| value.get("options").cloned())));
        let new_base = saved.as_ref().and_then(|value| value.get("newBase")).and_then(|value| value.as_str()).map(str::to_owned);
        if let Some(base) = new_base.filter(|base| !base.is_empty()) {
            let (repository, of) = (repository.clone(), base.clone());
            let is_known = Box::pin(async move { repository.resolves(&of).await });
            // Unless something is typed by then.
            upstream.update(cx, |combo, cx| {
                let known = workers::then_in(is_known, combo, window, cx, move |combo, is_known, _, cx| {
                    if is_known && combo.editor().is_some_and(|editor| editor.read(cx).text().is_empty()) {
                        combo.set_value(&base, cx);
                        if let Some(editor) = combo.editor() {
                            editor.update(cx, |field, cx| field.select_all(cx));
                        }
                    }
                });
                workers::detach(known);
            });
        }
        cx.on_release(|this: &mut Self, cx| {
            this.tooltips.iter().for_each(|tooltip| tooltip.close(cx));
            this.options.close_popup(cx);
        })
        .detach();
        cx.observe_self(|this, cx| {
            if this.updated != this.options.changes {
                this.updated = this.options.changes;
                this.update_fields(cx);
            }
        })
        .detach();
        let mut this = Self {
            root,
            repository: repository.clone(),
            upstream,
            onto,
            branch,
            options,
            local_branches,
            onto_shown: false,
            places: FieldPlaces::default(),
            natural_branch,
            updated: 0,
            ok_triggered: false,
            is_rebasing: info.head.state == jolt_git::RepositoryState::Rebasing,
            accepted: false,
            invalid: Vec::new(),
            errors: Default::default(),
            tooltips: Default::default(),
        };
        this.update_fields(cx);
        this
    }

    pub fn focus(&self, cx: &App) -> gpui::FocusHandle {
        use gpui::Focusable as _;
        self.upstream.focus_handle(cx)
    }

    fn show_onto(&self) -> bool {
        self.options.contains(RebaseOption::Onto)
    }

    fn switch_branch(&self) -> bool {
        self.options.contains(RebaseOption::SwitchBranch)
    }

    /// The panel's preferred size: the command's row and the base's under it with `--onto`, each
    /// with its gap, then the tags.
    pub fn preferred_size(&self, cx: &App) -> Size<f32> {
        let fields = self.places.upstream + if self.switch_branch() { self.branch_width() } else { 0. };
        let width = if self.show_onto() { fields.max(CMD_WIDTH + ONTO_WIDTH + LONG_FIELD) } else { CMD_WIDTH + fields };
        let tags = if self.has_tags() { jolt_ui::button::height(cx) } else { 0. };
        size(width, self.rows_height(cx) + tags)
    }

    fn branch_width(&self) -> f32 {
        self.places.branch.unwrap_or(self.natural_branch)
    }

    /// The fields' rows with their gaps, which run between visual bounds: the second row's
    /// fields start and end their outer insets into the gaps around it.
    fn rows_height(&self, cx: &App) -> f32 {
        if self.show_onto() { 2. * (row_height(cx) + ROW_GAP) - 2. * FIELD_INSET } else { row_height(cx) + ROW_GAP }
    }

    /// `GitOptionsPanel` shows while a flag is chosen, right under the rows (no gaps of its own).
    fn has_tags(&self) -> bool {
        self.options.chosen.iter().any(|option| option.tagged())
    }

    fn text(field: &Entity<ComboBox>, cx: &App) -> String {
        field.read(cx).selected_text(cx).trim().to_owned()
    }

    /// `validateUpstream` and `validateOnto`, the revisions checked once Rebase was pressed;
    /// `validateBranch` and `validateRebaseInProgress` as Rebase is pressed (`doValidateAll`). Every
    /// field that is wrong has its error.
    fn validation(&self, all: bool, cx: &App) -> Vec<(Option<Field>, String)> {
        let onto = self.show_onto();
        let mut errors = Vec::new();
        // `RevValidator`: only the text Rebase was pressed with is known to be wrong.
        let unknown = |field: Field, text: &str| self.invalid.iter().any(|(of, invalid)| *of == field && invalid == text);
        const UNKNOWN: &str = "There is no such branch or tag";
        if !self.options.contains(RebaseOption::Root) {
            let upstream = Self::text(&self.upstream, cx);
            if upstream.is_empty() {
                let message = if onto { "Select an upstream" } else { "Select a new base" };
                errors.push((Some(Field::Upstream), message.into()));
            } else if unknown(Field::Upstream, &upstream) {
                errors.push((Some(Field::Upstream), UNKNOWN.into()));
            }
        }
        if onto {
            let base = Self::text(&self.onto, cx);
            if base.is_empty() && !self.options.contains(RebaseOption::Root) {
                errors.push((Some(Field::Onto), "Select a new base".into()));
            } else if unknown(Field::Onto, &base) {
                errors.push((Some(Field::Onto), UNKNOWN.into()));
            }
        }
        if !all {
            return errors;
        }
        if self.is_rebasing {
            errors.push((None, "Interactive rebase is already in progress for this Git root".into()));
        }
        if self.switch_branch() {
            let branch = Self::text(&self.branch, cx);
            if branch.is_empty() {
                errors.push((Some(Field::Branch), "Select a branch to switch to".into()));
            } else if !self.local_branches.contains(&branch) {
                errors.push((Some(Field::Branch), format!("Branch '{branch}' does not exist")));
            }
        }
        errors
    }

    /// `updateOkActionEnabled`.
    pub fn can_rebase(&self, cx: &App) -> bool {
        self.validation(self.ok_triggered, cx).is_empty()
    }

    /// The error that belongs to no field, shown above the buttons (`doUpdateErrorText`).
    pub fn error(&self, cx: &App) -> Option<SharedString> {
        let errors = if self.ok_triggered { self.validation(true, cx) } else { Vec::new() };
        errors.into_iter().find(|(field, _)| field.is_none()).map(|(_, message)| message.into())
    }

    /// Rebase was pressed: the revisions checked (`RevValidator`), then everything. Whether the dialog closes now; it closes later if
    /// the repository's worker takes long to tell that they exist.
    pub fn try_accept(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.accepted {
            return true;
        }
        self.ok_triggered = true;
        let mut fields = vec![(Field::Upstream, Self::text(&self.upstream, cx))];
        if self.show_onto() {
            fields.push((Field::Onto, Self::text(&self.onto, cx)));
        }
        let repository = self.repository.clone();
        let unknown = Box::pin(async move {
            let mut unknown = Vec::new();
            for (field, revision) in fields {
                if !revision.is_empty() && !repository.resolves(&revision).await {
                    unknown.push((field, revision));
                }
            }
            unknown
        });
        let later = match workers::in_time(unknown, cx) {
            Ok(unknown) => return self.checked(unknown, window, cx),
            Err(later) => later,
        };
        let dialog = window.window_handle();
        cx.spawn(async move |this, cx| {
            let unknown = later.await;
            cx.update_window(dialog, |_, window, cx| {
                let accepted = this.update(cx, |this, cx| {
                    this.accepted = this.checked(unknown, window, cx);
                    this.accepted
                });
                // Closed once the dialog is no longer being updated: closing asks it again.
                if accepted.unwrap_or_default() {
                    DialogWrapper::close_window(DialogResult::Button(1), window, cx);
                }
            })
            .ok();
        })
        .detach();
        false
    }

    /// Whether everything is right, now that it is known which revisions there aren't.
    fn checked(&mut self, unknown: Vec<(Field, String)>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.invalid = unknown;
        cx.notify();
        let errors = self.validation(true, cx);
        let field = errors.first().and_then(|(field, _)| *field).map(|field| match field {
            Field::Upstream => &self.upstream,
            Field::Onto => &self.onto,
            Field::Branch => &self.branch,
        });
        if let Some(field) = field {
            crate::pull_dialog::focus_field(field, window, cx);
        }
        errors.is_empty()
    }

    /// The rebase it asks for (`getSelectedParams`), its options and base saved for next time
    /// (`saveSettings`).
    pub fn request(&self, cx: &App) -> GitRebaseStart {
        let onto = self.show_onto().then(|| Self::text(&self.onto, cx));
        let root = self.options.contains(RebaseOption::Root);
        let upstream = Self::text(&self.upstream, cx);
        let branch = self.switch_branch().then(|| Self::text(&self.branch, cx)).filter(|branch| !branch.is_empty());
        let flags: Vec<RebaseOption> = self.options.chosen.iter().copied().filter(|option| option.tagged()).collect();
        let saved = serde_json::json!({
            "options": Options::saved(&flags),
            "newBase": onto.clone().unwrap_or_else(|| upstream.clone()),
        });
        jolt_settings::ProjectProperties::set(&self.root, SETTINGS_KEY, saved);
        let options = flags.iter().filter_map(|option| option.in_rebase()).collect();
        GitRebaseStart { upstream: (!root).then_some(upstream), onto, branch, options }
    }

    pub fn link_width(window: &Window, cx: &App) -> f32 {
        Options::<RebaseOption>::link_width(window, cx)
    }

    pub fn render_link(&self, cx: &mut Context<Self>) -> AnyElement {
        Options::render_link(|this: &mut Self| &mut this.options, POPUP_TITLE, cx)
    }

    /// `optionChosen`'s effects: the fields' places, the base moved between the fields as `--onto` toggles, the
    /// placeholders, the upstream field disabled by `--root`, and the fields' lines.
    fn update_fields(&mut self, cx: &mut Context<Self>) {
        let onto = self.show_onto();
        self.places.update(onto, self.switch_branch());
        if onto != self.onto_shown {
            self.onto_shown = onto;
            // `moveNewBaseValue`.
            let (from, to) = if onto { (&self.upstream, &self.onto) } else { (&self.onto, &self.upstream) };
            let text = Self::text(from, cx);
            to.update(cx, |combo, cx| combo.set_value(&text, cx));
            from.update(cx, |combo, cx| combo.set_value("", cx));
        }
        // `updatePlaceholders`.
        let placeholder = if onto { "old base (branch or hash)" } else { "branch or hash" };
        if let Some(editor) = editor_of(&self.upstream, cx) {
            editor.update(cx, |field, cx| field.set_embedded(placeholder, cx));
        }
        // `updateUpstreamField`.
        let root = self.options.contains(RebaseOption::Root);
        // `updateUpstreamField`.
        self.upstream.update(cx, |combo, cx| {
            combo.set_enabled(!root, cx);
            combo.set_editable(!root, cx);
        });
        // The upstream field has no line at its right where the branch's field follows it.
        let switch = self.switch_branch();
        self.upstream.update(cx, |combo, _| combo.set_flat(Flat { right: !switch, ..MIDDLE_FIELD }));
    }

    /// A field at `x`, `width` wide.
    fn field_cell(&self, field: &Entity<ComboBox>, index: usize, x: f32, top: f32, width: f32, cx: &mut App) -> AnyElement {
        field.update(cx, |combo, _| combo.lay_out(width));
        let error = self.errors[index].clone();
        let error = crate::pull_dialog::field_error(field, error, &self.tooltips[index], FIELD_INSET, cx);
        div().absolute().left(px(x)).top(px(top)).w(px(width)).child(field.clone()).child(error).into_any_element()
    }
}

impl Render for RebaseDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Laid out in the bounds the dialog gives the content, which grow and shrink with it.
        jolt_ui::size_aware(
            cx.processor(|this, area: gpui::Size<gpui::Pixels>, window, cx| this.render_at(area.map(f32::from), window, cx)),
        )
    }
}

impl RebaseDialog {
    /// `createOntoHelpButton`: an `InplaceButton` that takes the focus, and Space too.
    fn help_button(window: &mut Window, cx: &mut App) -> AnyElement {
        let id = "onto-help";
        let focus = window.use_keyed_state(id, cx, |_, cx| cx.focus_handle().tab_stop(true)).read(cx).clone();
        let focused = focus.is_focused(window) && window.is_window_active();
        let strong = icon(HELP_ICON).stronger(HELP_FOCUSED_TONES, cx);
        let button = div()
            .id(id)
            .group(id)
            .relative()
            .size(px(HELP_SIZE))
            .track_focus(&focus)
            // A press leaves the focus where it is.
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| window.prevent_default())
            .on_click(|_, window, cx| crate::rebase_help_popup::show(window, cx))
            // Space clicks it, but Enter is the dialog's.
            .capture_key_down(|event, window, _| {
                if event.keystroke.key == "enter" {
                    window.prevent_default();
                }
            });
        let button = if focused {
            button.child(strong)
        } else {
            button
                .child(div().absolute().size_full().group_hover(id, |style| style.invisible()).child(icon(HELP_ICON)))
                .child(div().absolute().size_full().invisible().group_hover(id, |style| style.visible()).child(strong))
        };
        jolt_ui::help_tooltip::HelpTooltip::new(HELP_TEXT).install_on(button, id, window, cx).into_any_element()
    }

    fn render_at(&mut self, area: Size<f32>, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let errors = if self.ok_triggered { self.validation(true, cx) } else { Vec::new() };
        let (onto, switch) = (self.show_onto(), self.switch_branch());
        self.errors = [Field::Upstream, Field::Onto, Field::Branch]
            .map(|field| errors.iter().find(|(of, _)| *of == Some(field)).map(|(_, message)| message.clone()));
        let tags_top = self.rows_height(cx);
        let tags = self.has_tags().then(|| self.options.render_tags(|this: &mut Self| &mut this.options, tags_top, window, cx));
        let mut root = div().size_full().relative().child(command_label("git rebase", 0., CMD_WIDTH, cx));
        if onto {
            // The "--onto" label with its help button (`createOntoHelpButton`), then the new base;
            // the old base takes the row under them, the source branch beside it.
            let theme = cx.theme();
            let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
            let text_width = f32::from(jolt_ui::text_metrics::java_string_width("--onto", &font, theme.ui_font_size, window));
            let help_x = CMD_COMPONENT_GAP + text_width + CMD_COMPONENT_GAP;
            let help_y = ((row_height(cx) - HELP_SIZE) / 2.).floor();
            root = root
                .child(
                    command_label("--onto", CMD_WIDTH, ONTO_WIDTH, cx)
                        .child(div().absolute().left(px(help_x)).top(px(help_y)).child(Self::help_button(window, cx))),
                )
                .child(self.field_cell(&self.onto, 1, CMD_WIDTH + ONTO_WIDTH, 0., area.width - CMD_WIDTH - ONTO_WIDTH, cx));
            // The two fields share what the row has to spare (`ColumnsSizeCalculator.calculateResizedWidths`).
            let upstream = if switch {
                let (upstream, branch) = (self.places.upstream, self.branch_width());
                upstream + ((area.width - upstream - branch) / 2.).trunc()
            } else {
                area.width
            };
            let bottom = row_height(cx) + ROW_GAP - FIELD_INSET;
            root = root.child(self.field_cell(&self.upstream, 0, 0., bottom, upstream, cx));
            if switch {
                root = root.child(self.field_cell(&self.branch, 2, upstream, bottom, area.width - upstream, cx));
            }
        } else {
            // Only the upstream field's column is resizable, not the branch's.
            let branch = if switch { SHORT_FIELD } else { 0. };
            let upstream = area.width - CMD_WIDTH - branch;
            root = root.child(self.field_cell(&self.upstream, 0, CMD_WIDTH, 0., upstream, cx));
            if switch {
                root = root.child(self.field_cell(&self.branch, 2, CMD_WIDTH + upstream, 0., branch, cx));
            }
        }
        root.children(tags)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The widths IntelliJ's dialog shows, by the order in which the options are chosen.
    #[test]
    fn widths_depend_on_the_order_of_the_options() {
        let after = |options: &[(bool, bool)]| {
            let mut places = FieldPlaces::default();
            places.update(false, false);
            options.iter().for_each(|&(onto, switch)| places.update(onto, switch));
            (places.upstream, places.branch)
        };
        assert_eq!(after(&[]), (370., None));
        assert_eq!(after(&[(false, true)]), (220., Some(220.)));
        assert_eq!(after(&[(false, true), (true, true)]), (370., Some(220.)));
        assert_eq!(after(&[(true, false)]), (370., None));
        assert_eq!(after(&[(true, false), (true, true)]), (370., None));
        assert_eq!(after(&[(true, false), (true, true), (false, true)]), (220., Some(220.)));
        assert_eq!(after(&[(false, true), (false, false)]), (370., Some(220.)));
    }
}
