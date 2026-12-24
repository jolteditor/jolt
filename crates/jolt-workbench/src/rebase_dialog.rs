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

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, ParentElement, Pixels, Point, Render, SharedString, Size, Styled,
    Window, canvas, div, px, size,
};
use jolt_git::{RefKind, Repository};
use jolt_ui::combo_box::{ComboBox, Flat};
use jolt_ui::validation_popup::ValidationTooltip;
use jolt_ui::{ActiveTheme, icon};

use crate::git_options::{CMD_COMPONENT_GAP, GitOption, MIDDLE_FIELD, Options, command_label, row_height};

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
/// The help button's icon (`InplaceButton` with `AllIcons.General.ContextHelp`).
const HELP_SIZE: f32 = 16.;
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

/// What the dialog asks to rebase (`GitRebaseParams`).
pub(crate) struct RebaseRequest {
    pub args: Vec<String>,
    pub base: Option<String>,
    pub branch: Option<String>,
}

/// The fields a validation error belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Upstream,
    Onto,
    Branch,
}

pub(crate) struct RebaseDialog {
    root: std::path::PathBuf,
    repository: Repository,
    upstream: Entity<ComboBox>,
    onto: Entity<ComboBox>,
    branch: Entity<ComboBox>,
    pub options: Options<RebaseOption>,
    local_branches: Vec<String>,
    /// Whether `--onto` showed at the last render, to move the base between the fields as it
    /// toggles (`moveNewBaseValue`).
    onto_shown: bool,
    /// Rebase was pressed: revisions are checked from then on (`okActionTriggered`).
    ok_triggered: bool,
    /// The revisions found not to exist, as last checked.
    invalid: Vec<(Field, String)>,
    origins: [Rc<Cell<Point<Pixels>>>; 3],
    tooltip: ValidationTooltip,
}

fn ref_field<V: 'static>(items: Vec<SharedString>, placeholder: &str, cx: &mut Context<V>) -> Entity<ComboBox> {
    let placeholder = SharedString::from(placeholder.to_owned());
    cx.new(|cx| {
        let mut combo = ComboBox::editable(items, "", cx);
        combo.set_flat(MIDDLE_FIELD);
        if let Some(editor) = combo.editor() {
            editor.update(cx, |field, _| field.set_placeholder(placeholder));
        }
        combo
    })
}

impl RebaseDialog {
    pub fn new(repository: &Repository, root: std::path::PathBuf, cx: &mut Context<Self>) -> Self {
        let refs = repository.refs().unwrap_or_default();
        let sorted = |kind: RefKind| {
            let mut names: Vec<String> = refs.iter().filter(|r| r.kind == kind).map(|r| r.name.clone()).collect();
            names.sort_by(|a, b| jolt_ui::strings::natural_compare(a, b));
            names
        };
        let local_branches = sorted(RefKind::LocalBranch);
        // `updateBaseFields`: the local branches, the remote ones, then the tags.
        let refs: Vec<SharedString> =
            local_branches.iter().cloned().chain(sorted(RefKind::RemoteBranch)).chain(sorted(RefKind::Tag)).map(Into::into).collect();
        let upstream = ref_field(refs.clone(), "branch or hash", cx);
        let onto = ref_field(refs, "new base (branch or hash)", cx);
        let branch = ref_field(local_branches.iter().cloned().map(Into::into).collect(), "source branch", cx);
        for field in [&upstream, &onto, &branch] {
            crate::pull_dialog::observe_field(field, cx);
        }
        // `loadSettings`: the options, and the base used last if it still exists.
        let saved = jolt_settings::ProjectProperties::get(&root, SETTINGS_KEY);
        let options = Options::new(Options::restore(saved.as_ref().and_then(|value| value.get("options").cloned())));
        let new_base = saved.as_ref().and_then(|value| value.get("newBase")).and_then(|value| value.as_str()).map(str::to_owned);
        if let Some(base) = new_base.filter(|base| !base.is_empty() && repository.resolves(base)) {
            set_text(&upstream, &base, cx);
        }
        cx.on_release(|this: &mut Self, cx| {
            this.tooltip.close(cx);
            this.options.close_popup(cx);
        })
        .detach();
        Self {
            root,
            repository: repository.clone(),
            upstream,
            onto,
            branch,
            options,
            local_branches,
            onto_shown: false,
            ok_triggered: false,
            invalid: Vec::new(),
            origins: Default::default(),
            tooltip: ValidationTooltip::default(),
        }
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
        let width = if self.show_onto() {
            CMD_WIDTH + ONTO_WIDTH + LONG_FIELD
        } else if self.switch_branch() {
            CMD_WIDTH + 2. * SHORT_FIELD
        } else {
            CMD_WIDTH + UPSTREAM_FIELD
        };
        let tags = if self.has_tags() { jolt_ui::button::height(cx) } else { 0. };
        size(width, self.rows_height(cx) + tags)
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
    /// `validateBranch` and `validateRebaseInProgress` as Rebase is pressed (`doValidateAll`).
    fn validation(&self, all: bool, cx: &App) -> Option<(Option<Field>, String)> {
        let onto = self.show_onto();
        if !self.options.contains(RebaseOption::Root) {
            let upstream = Self::text(&self.upstream, cx);
            if upstream.is_empty() {
                let message = if onto { "Select an upstream" } else { "Select a new base" };
                return Some((Some(Field::Upstream), message.into()));
            }
        }
        if onto && Self::text(&self.onto, cx).is_empty() && !self.options.contains(RebaseOption::Root) {
            return Some((Some(Field::Onto), "Select a new base".into()));
        }
        if let Some((field, _)) = self.invalid.iter().find(|(field, text)| {
            let current = match field {
                Field::Upstream => Self::text(&self.upstream, cx),
                Field::Onto => Self::text(&self.onto, cx),
                Field::Branch => Self::text(&self.branch, cx),
            };
            current == *text
        }) {
            return Some((Some(*field), "There is no such branch or tag".into()));
        }
        if !all {
            return None;
        }
        if self.repository.state() == jolt_git::RepositoryState::Rebasing {
            return Some((None, "Interactive rebase is already in progress for this Git root".into()));
        }
        if self.switch_branch() {
            let branch = Self::text(&self.branch, cx);
            if branch.is_empty() {
                return Some((Some(Field::Branch), "Select a branch to switch to".into()));
            }
            if !self.local_branches.contains(&branch) {
                return Some((Some(Field::Branch), format!("Branch '{branch}' does not exist")));
            }
        }
        None
    }

    /// `updateOkActionEnabled`.
    pub fn can_rebase(&self, cx: &App) -> bool {
        self.validation(false, cx).is_none()
    }

    /// Rebase was pressed: the revisions checked (`RevValidator`), then everything.
    pub fn try_accept(&mut self, cx: &mut Context<Self>) -> bool {
        self.ok_triggered = true;
        self.invalid.clear();
        let mut fields = vec![(Field::Upstream, Self::text(&self.upstream, cx))];
        if self.show_onto() {
            fields.push((Field::Onto, Self::text(&self.onto, cx)));
        }
        for (field, revision) in fields {
            if !revision.is_empty() && !self.repository.resolves(&revision) {
                self.invalid.push((field, revision));
            }
        }
        cx.notify();
        self.validation(true, cx).is_none()
    }

    /// The rebase it asks for (`getSelectedParams`), its options and base saved for next time
    /// (`saveSettings`).
    pub fn request(&self, cx: &App) -> RebaseRequest {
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
        let mut args: Vec<String> =
            flags.iter().filter(|option| **option != RebaseOption::Root).map(|option| option.flag().to_owned()).collect();
        if let Some(onto) = &onto {
            args.extend(["--onto".to_owned(), onto.clone()]);
        }
        args.push(if root { "--root".to_owned() } else { upstream.clone() });
        args.extend(branch.clone());
        let base = onto.or_else(|| (!root).then_some(upstream));
        RebaseRequest { args, base, branch }
    }

    pub fn link_width(window: &Window, cx: &App) -> f32 {
        Options::<RebaseOption>::link_width(window, cx)
    }

    pub fn render_link(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        self.options.render_link(|this: &mut Self| &mut this.options, POPUP_TITLE, window, cx)
    }

    /// `optionChosen`'s effects: the base moved between the fields as `--onto` toggles, the
    /// placeholders, the upstream field disabled by `--root`, and the fields' lines.
    fn update_fields(&mut self, cx: &mut Context<Self>) {
        let onto = self.show_onto();
        if onto != self.onto_shown {
            self.onto_shown = onto;
            // `moveNewBaseValue`.
            let (from, to) = if onto { (&self.upstream, &self.onto) } else { (&self.onto, &self.upstream) };
            let text = Self::text(from, cx);
            set_text(to, &text, cx);
            set_text(from, "", cx);
        }
        // `updatePlaceholders`.
        let placeholder = if onto { "old base (branch or hash)" } else { "branch or hash" };
        if let Some(editor) = self.upstream.read(cx).editor().cloned() {
            editor.update(cx, |field, _| field.set_placeholder(placeholder));
        }
        // `updateUpstreamField`.
        let root = self.options.contains(RebaseOption::Root);
        self.upstream.update(cx, |combo, cx| combo.set_enabled(!root, cx));
        // The upstream field has no line at its right where the branch's field follows it.
        let switch = self.switch_branch();
        self.upstream.update(cx, |combo, _| combo.set_flat(Flat { right: !switch, ..MIDDLE_FIELD }));
    }

    /// A field at `x`, `width` wide.
    fn field_cell(&self, field: &Entity<ComboBox>, index: usize, x: f32, top: f32, width: f32, cx: &mut App) -> AnyElement {
        field.update(cx, |combo, _| combo.lay_out(width));
        let origin = self.origins[index].clone();
        div()
            .absolute()
            .left(px(x))
            .top(px(top))
            .w(px(width))
            .child(canvas(move |bounds, _, _| origin.set(bounds.origin), |_, _, _, _| {}).absolute().size_full())
            .child(field.clone())
            .into_any_element()
    }
}

fn set_text(field: &Entity<ComboBox>, text: &str, cx: &mut App) {
    if let Some(editor) = field.read(cx).editor().cloned() {
        editor.update(cx, |editor, cx| editor.set_text(text, cx));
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
    fn render_at(&mut self, area: Size<f32>, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        self.update_fields(cx);
        let error = self.ok_triggered.then(|| self.validation(true, cx)).flatten();
        let (onto, switch) = (self.show_onto(), self.switch_branch());
        // `ComponentValidator`: the field with the error outlined, its popup while it has the focus.
        let fields = [(&self.upstream, Field::Upstream), (&self.onto, Field::Onto), (&self.branch, Field::Branch)];
        let mut shown = None;
        for (index, (field, which)) in fields.into_iter().enumerate() {
            let message = error.as_ref().filter(|(field, _)| *field == Some(which)).map(|(_, message)| message.clone());
            field.update(cx, |combo, cx| combo.set_error(message.is_some(), cx));
            let focused = {
                use gpui::Focusable as _;
                field.focus_handle(cx).contains_focused(window, cx)
            };
            if focused && let Some(message) = message {
                shown = Some((message, self.origins[index].get()));
            }
        }
        let origin = shown.as_ref().map_or(Point::default(), |(_, origin)| *origin);
        self.tooltip.show(shown.map(|(message, _)| (message, false)), origin, FIELD_INSET, window, cx);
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
                        .child(div().absolute().left(px(help_x)).top(px(help_y)).child(icon("expui/general/questionMark.svg"))),
                )
                .child(self.field_cell(&self.onto, 1, CMD_WIDTH + ONTO_WIDTH, 0., area.width - CMD_WIDTH - ONTO_WIDTH, cx));
            // The two fields share what the row has to spare (`ColumnsSizeCalculator.calculateResizedWidths`).
            let upstream = if switch { SHORT_FIELD + ((area.width - 2. * SHORT_FIELD) / 2.).trunc() } else { area.width };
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
