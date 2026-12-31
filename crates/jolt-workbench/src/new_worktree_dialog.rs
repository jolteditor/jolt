// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/git4idea/backend/src/workingTrees/dialog/GitWorkingTreeDialog.kt
// - plugins/git4idea/backend/src/validators/GitBranchValidator.kt (checkRefName)
// - platform/platform-api/src/com/intellij/openapi/ui/DialogPanelValidator.kt (validation on input and on apply)

//! The New Worktree dialog (`GitWorkingTreeDialog`): the branch or tag that the worktree starts from, a new branch for it, and its
//! folder, whose name follows the branch until another one is typed. It says when the worktree will open in safe mode, which IntelliJ
//! hasn't: there every worktree that it makes is trusted.

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, IntoElement, ParentElement as _, Pixels, Render, Size,
    Styled as _, Window, div, px, size,
};
use jolt_editor::{EditorTextField, Outline as EditorOutline};
use jolt_git::{RefKind, ref_name};
use jolt_protocol::FolderState;
use jolt_protocol::{GitRefs, GitRepository, GitWorktree};
use jolt_settings::trusted_projects;
use jolt_ui::ActiveTheme as _;
use jolt_ui::browse_field::{self, Browse, BrowseField};
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::ComboBox;
use jolt_ui::form::{BorderedField, Outline};
use jolt_ui::form_layout::{COMPONENT_GAP, Cell, MEDIUM_ROW_GAP, Padding, Row, layout, layout_dialog};
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_ui::text_metrics::java_string_width;
use jolt_ui::validation_popup::ValidationTooltip;
use jolt_util::home;
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};

use crate::branches_popup::{RefsState, ref_icon};
use crate::files::Inspected;
use crate::new_branch_dialog::same_branch;
use crate::project_widget::path_to_display;
use crate::transfer_dialogs::is_strictly_valid_file_name;

const FROM_LABEL: &str = "From branch:";
const NEW_BRANCH: &str = "New branch:";
const NAME_LABEL: &str = "Project name:";
const LOCATION_LABEL: &str = "Location:";
const IN_USE: &str = "Selected branch is already checked out in another worktree";
const SAFE_MODE: &str = "The worktree will open in safe mode";
/// `newBranchNameField.minimumSize`.
const LEAST_FIELD_WIDTH: f32 = 240.;
/// `createRefComboBox`: how wide the box wants to be at most.
const MOST_BOX_WIDTH: f32 = 300.;
/// `Row.textField`: `COLUMNS_SHORT`, and the width of a `JBTextField` of so many.
const TEXT_FIELD_COLUMNS: f32 = 18.;
/// `DEFAULT_COMMENT_WIDTH`.
const COMMENT_COLUMNS: f32 = 70.;
/// A field's focus room (`Cell::field`).
const FOCUS: f32 = 3.;

/// A branch or tag that a worktree can start from (`RefWithWorkingTree`).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Start {
    kind: RefKind,
    name: String,
    /// The folder that has the branch checked out.
    folder: Option<MachinePathBuf>,
    /// Whether a new branch that starts here has only what the user trusts already: it is the repository's default branch, or one that is
    /// open in a trusted folder.
    is_trusted: bool,
}

/// The fields that can be wrong, from top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    From,
    Branch,
    Name,
    Location,
}

const FIELDS: [Field; 4] = [Field::From, Field::Branch, Field::Name, Field::Location];

/// What the dialog asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Chosen {
    pub folder: MachinePathBuf,
    /// The commit, branch or tag that it starts from, as git is told.
    pub from: String,
    pub branch: Option<String>,
    pub is_trusted: bool,
    /// Whether the worktree is trusted for what it starts from.
    pub is_own: bool,
    /// The folder that it is put into, as it was typed.
    pub location: String,
}

pub(crate) struct NewWorktreeDialog {
    /// The one that has the repository.
    machine: Machine,
    /// The folder that all worktrees share.
    shared: MachinePathBuf,
    /// What the worktree's name starts with.
    base: String,
    starts: Vec<Start>,
    from: Entity<ComboBox>,
    has_branch: bool,
    branch: Entity<EditorTextField>,
    typed_branch: String,
    name: Entity<TextField>,
    /// The name that follows the branch, until another one is typed (`propertyGraph.dependsOn` with `deleteWhenChildModified`).
    suggested: Option<String>,
    location: Entity<TextField>,
    /// OK was pressed: from then on all of it is checked (`DialogWrapper.startTrackingValidation`).
    validating: bool,
    tooltips: [ValidationTooltip; 4],
    inspected: Inspected,
}

/// `computeRefsWithWorkingTrees`: the local branches, the remote ones and the tags, each by name.
fn starts(repository: &GitRepository, state: &RefsState, default: Option<String>) -> Vec<Start> {
    let has_local = |name: &str| state.locals.iter().any(|local| local == name);
    let usual = || ["main", "master"].into_iter().find(|name| has_local(name)).map(str::to_owned);
    let default = default.or_else(usual);
    let is_default = |kind: RefKind, name: &str| {
        default.as_deref().is_some_and(|default| match kind {
            RefKind::LocalBranch => name == default,
            RefKind::RemoteBranch => name.strip_prefix("origin/") == Some(default),
            RefKind::Tag => false,
        })
    };
    let start = |kind: RefKind, name: &str| {
        let has_it = |worktree: &&GitWorktree| kind == RefKind::LocalBranch && worktree.branch.as_deref() == Some(name);
        let checked_out = || repository.worktrees.iter().filter(has_it).filter_map(|worktree| worktree.folder.to_path_buf());
        Start {
            kind,
            name: name.to_owned(),
            folder: checked_out().next().map(Into::into),
            is_trusted: is_default(kind, name) || checked_out().any(|folder| trusted_projects::is_trusted(MachinePath::new(&folder))),
        }
    };
    let mut found = Vec::new();
    for (kind, names) in [(RefKind::LocalBranch, &state.locals), (RefKind::RemoteBranch, &state.remotes), (RefKind::Tag, &state.tags)] {
        let mut names: Vec<&str> = names.iter().map(String::as_str).collect();
        // `getLocalBranchesOrCurrent`.
        if kind == RefKind::LocalBranch && names.is_empty() {
            names.extend(state.current.as_deref());
        }
        names.sort_unstable();
        found.extend(names.into_iter().map(|name| start(kind, name)));
    }
    found
}

/// The name of a remote branch at its remote (`nameForRemoteOperations`).
fn name_at_remote(name: &str) -> &str {
    name.split_once('/').map_or(name, |(_, name)| name)
}

impl NewWorktreeDialog {
    /// For a worktree of `repository` that starts from `from`, or else from the current branch, in a folder in `location`.
    pub fn new(
        machine: Machine,
        repository: &GitRepository,
        refs: GitRefs,
        from: Option<&(RefKind, String)>,
        location: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let default = refs.default_branch.clone();
        let state = RefsState::of(&machine, refs);
        let starts = starts(repository, &state, default);
        let is_wanted = |start: &Start| from.is_some_and(|(kind, name)| start.kind == *kind && start.name == *name);
        let is_current = |start: &Start| state.is_current(start.kind, &start.name);
        let selected = starts.iter().position(is_wanted).or_else(|| starts.iter().position(is_current)).unwrap_or(0);
        let box_ = cx.new(|cx| {
            let names = starts.iter().map(|start| start.name.clone().into()).collect();
            let mut combo = ComboBox::new(names, selected, cx);
            combo.set_colored_renderer();
            combo.set_list_popup();
            combo.set_icons(starts.iter().map(|start| Some(ref_icon(start.kind, &start.name, &state, false, cx).into())).collect(), cx);
            let folder = |start: &Start| Some(start.folder.as_ref()?.file_name()?.to_string_lossy().into_owned().into());
            combo.set_secondary(starts.iter().map(folder).collect(), cx);
            combo
        });
        cx.subscribe(&box_, |this, _, _, cx| this.suggest_name(cx)).detach();
        let branch = cx.new(|cx| EditorTextField::new("", window, cx));
        cx.observe(&branch.read(cx).editor().clone(), |this, _, cx| this.branch_changed(cx)).detach();
        let field = |cx: &mut Context<Self>| {
            let field = cx.new(TextField::new);
            cx.subscribe(&field, |this, _, _: &TextFieldEvent, cx| this.text_changed(cx)).detach();
            field
        };
        let (name, place) = (field(cx), field(cx));
        place.update(cx, |field, cx| field.set_text(location, cx));
        cx.on_release(|this, cx| this.tooltips.iter().for_each(|tooltip| tooltip.close(cx))).detach();
        let mut this = Self {
            shared: machine.path(&repository.shared),
            machine,
            base: repository.name.clone(),
            starts,
            from: box_,
            has_branch: false,
            branch,
            typed_branch: String::new(),
            name,
            suggested: Some(String::new()),
            location: place,
            validating: false,
            tooltips: Default::default(),
            inspected: Inspected::default(),
        };
        this.suggest_name(cx);
        this.inspect(cx);
        this
    }

    fn start(&self, cx: &App) -> Option<&Start> {
        self.starts.get(self.from.read(cx).selected())
    }

    /// The new branch's field has changed: its text is cleaned up (`cleanBranchNameAndAdjustCursorIfNeeded`), and typing in it asks for
    /// a branch.
    fn branch_changed(&mut self, cx: &mut Context<Self>) {
        let editor = self.branch.read(cx).editor().clone();
        let text = editor.read(cx).text();
        if text == self.typed_branch {
            return;
        }
        let fixed = ref_name::clean_up_on_typing(&text);
        if fixed != text {
            let caret = editor.read(cx).caret_offset();
            let before: String = text.chars().take(caret).collect();
            let caret = ref_name::clean_up_on_typing(&before).chars().count();
            cx.defer(move |cx| editor.update(cx, |editor, cx| editor.set_text(&fixed, caret, cx)));
        }
        self.has_branch = !text.is_empty();
        self.typed_branch = text;
        self.suggest_name(cx);
    }

    fn text_changed(&mut self, cx: &mut Context<Self>) {
        if self.suggested.as_deref().is_some_and(|suggested| suggested != self.name.read(cx).text()) {
            self.suggested = None;
        }
        self.inspect(cx);
        cx.notify();
    }

    /// The folder that the worktree is put into, and its own.
    fn folders(&self, cx: &App) -> Vec<MachinePathBuf> {
        let location = self.location_path(cx);
        vec![location.join(self.name.read(cx).text().trim()), location]
    }

    fn inspect(&mut self, cx: &mut Context<Self>) {
        let folders = self.folders(cx).into_iter().filter(|folder| folder.is_absolute()).collect();
        Inspected::ask(self, folders, |this| &mut this.inspected, |_, _| {}, cx);
    }

    /// Whether the worker has told what there is at the location.
    fn is_inspected(&self, cx: &App) -> bool {
        self.folders(cx).iter().all(|folder| !folder.is_absolute() || self.inspected.get(folder).is_some())
    }

    /// `suggestProjectName`: the repository's name and the last part of the branch's.
    fn suggest_name(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if self.suggested.is_none() {
            return;
        }
        let from = self.start(cx).map(|start| start.name.as_str()).unwrap_or_default();
        let branch = if self.has_branch && !self.typed_branch.is_empty() { &self.typed_branch } else { from };
        let last = branch.rsplit('/').next().unwrap_or_default();
        let name = if branch.is_empty() { String::new() } else { format!("{}-{last}", self.base) };
        self.suggested = Some(name.clone());
        self.name.update(cx, |field, cx| field.set_text(&name, cx));
    }

    /// The folder for the worktree, by the system's name for the one it is put into.
    fn folder(&self, cx: &App) -> Option<MachinePathBuf> {
        let (location, name) = (self.location_path(cx), self.name.read(cx).text().trim().to_owned());
        if location.as_os_str().is_empty() || name.is_empty() {
            return None;
        }
        let real = self.inspected.get(&location).and_then(|folder| Some(self.machine.path(folder.real_path.as_ref()?)));
        Some(real.unwrap_or(location).join(name))
    }

    fn location_path(&self, cx: &App) -> MachinePathBuf {
        home::typed(self.location.read(cx).text().trim(), &self.shared)
    }

    /// Whether what the worktree has is the user's own, for what it starts from. A branch that is there already can be anyone's.
    fn is_own(&self, cx: &App) -> bool {
        self.has_branch && self.start(cx).is_some_and(|start| start.is_trusted)
    }

    fn will_be_trusted(&self, cx: &App) -> bool {
        self.is_own(cx) || self.folder(cx).is_some_and(|folder| trusted_projects::trusts_new_worktree(&folder, &self.shared))
    }

    /// `getWorkTreeData`.
    pub fn chosen(&self, cx: &App) -> Option<Chosen> {
        let start = self.start(cx)?;
        let whole = |folder: &str| format!("refs/{folder}/{}", start.name);
        let (branch, from) = match start.kind {
            _ if self.has_branch => {
                let folder = match start.kind {
                    RefKind::LocalBranch => "heads",
                    RefKind::RemoteBranch => "remotes",
                    RefKind::Tag => "tags",
                };
                (Some(self.typed_branch.clone()), whole(folder))
            }
            RefKind::LocalBranch => (None, start.name.clone()),
            // As `git checkout` would name it.
            RefKind::RemoteBranch => (Some(name_at_remote(&start.name).to_owned()), whole("remotes")),
            RefKind::Tag => (None, whole("tags")),
        };
        let location = self.location_path(cx).display().to_string();
        let (folder, is_trusted, is_own) = (self.folder(cx)?, self.will_be_trusted(cx), self.is_own(cx));
        Some(Chosen { folder, from, branch, is_trusted, is_own, location })
    }

    /// What is wrong in a field. Until OK is pressed, only what is typed is checked, and the folder isn't looked at.
    fn problem(&self, field: Field, cx: &App) -> Option<String> {
        let has_local = |name: &str| self.starts.iter().any(|start| start.kind == RefKind::LocalBranch && same_branch(&start.name, name));
        let is_blank = |field: &Entity<TextField>| field.read(cx).text().trim().is_empty();
        match field {
            Field::From if !self.validating => None,
            // `validateExistingRefOnApply`.
            Field::From => {
                let Some(start) = self.start(cx) else { return Some("Select a branch to create the worktree".into()) };
                let is_taken = start.kind == RefKind::RemoteBranch && !self.has_branch && has_local(name_at_remote(&start.name));
                let name = &start.name;
                is_taken.then(|| format!("Local branch {name} already exists, provide explicit name for the branch in the worktree"))
            }
            // `validateNewBranchNameField`.
            Field::Branch => {
                let name = &self.typed_branch;
                match () {
                    _ if !self.has_branch || !self.validating && name.trim().is_empty() => None,
                    _ if name.trim().is_empty() => Some("Specify name for the new branch".into()),
                    _ if name.eq_ignore_ascii_case("HEAD") => Some("HEAD is a reserved keyword".into()),
                    _ if !ref_name::is_valid(name) => Some(format!("Branch name {name} is not valid")),
                    _ if has_local(name) => Some(format!("Local branch {name} already exists")),
                    _ => None,
                }
            }
            Field::Name if !self.validating && is_blank(&self.name) => None,
            Field::Name => {
                let is_valid = is_strictly_valid_file_name(self.name.read(cx).text().trim());
                (!is_valid).then(|| "Name should contain only letters, digits, spaces, '_', '-', '.' characters".into())
            }
            Field::Location if !self.validating && is_blank(&self.location) => None,
            Field::Location => {
                location_problem(&self.location_path(cx), self.name.read(cx).text().trim(), self.validating.then_some(&self.inspected))
            }
        }
    }

    /// `setOKActionEnabled`: OK waits for what is wrong to be fixed.
    pub fn is_ok_enabled(&self, cx: &App) -> bool {
        (!self.validating || self.is_inspected(cx)) && FIELDS.into_iter().all(|field| self.problem(field, cx).is_none())
    }

    /// OK was pressed: whether the dialog may close. If not, the first field that is wrong has the focus.
    pub fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.validating = true;
        cx.notify();
        let Some(wrong) = FIELDS.into_iter().find(|field| self.problem(*field, cx).is_some()) else {
            return self.is_inspected(cx);
        };
        let focus = self.focus_of(wrong, cx);
        window.focus(&focus, cx);
        false
    }

    fn focus_of(&self, field: Field, cx: &App) -> FocusHandle {
        match field {
            Field::From => self.from.focus_handle(cx),
            Field::Branch => self.branch.focus_handle(cx),
            Field::Name => self.name.focus_handle(cx),
            Field::Location => self.location.focus_handle(cx),
        }
    }

    /// Opens the system's chooser for the folder that the worktree is put into.
    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // UIBundle: `file.chooser.default.title`'s button is the system's own.
        browse_field::browse(&self.location, Browse::Folder, None, &self.shared, window, cx, |_, _| {});
    }

    /// `updateExistingRefComment`.
    fn from_comment(&self, cx: &App) -> Option<&'static str> {
        (!self.has_branch && self.start(cx).is_some_and(|start| start.folder.is_some())).then_some(IN_USE)
    }

    /// `updateParentPathCellComment`: where the worktree goes, and how it opens.
    fn location_comment(&self, cx: &App) -> Vec<String> {
        let location = self.location_path(cx);
        if location.as_os_str().is_empty() {
            return Vec::new();
        }
        let name = self.name.read(cx).text().trim();
        let folder = if name.is_empty() { location } else { location.join(name) };
        let mut lines = vec!["The worktree will be created in:".to_owned(), path_to_display(&folder)];
        lines.extend((!self.will_be_trusted(cx)).then(|| SAFE_MODE.to_owned()));
        lines
    }

    /// The rows with fields `field` wide, their focus room included, which start at `labels`.
    fn rows(&self, field: f32, labels: f32, window: &Window, cx: &mut Context<Self>) -> Vec<Row> {
        let visible = (field - 2. * FOCUS).max(0.);
        let wrong = FIELDS.map(|field| self.problem(field, cx));
        let [from_error, branch_error, name_error, location_error] = &wrong;
        let over = |place: Field, cx: &App| {
            let index = FIELDS.iter().position(|field| *field == place).unwrap_or_default();
            let error = wrong[index].clone().map(|error| (error, false));
            self.tooltips[index].over(error, self.focus_of(place, cx), "", 0.)
        };
        let outline = |error: &Option<String>| error.is_some().then_some(Outline::Error);
        let with = |content: AnyElement, over: AnyElement| div().relative().size_full().child(content).child(over);

        self.from.update(cx, |combo, cx| {
            combo.set_error(from_error.is_some(), cx);
            combo.lay_out(field);
        });
        let from = with(self.from.clone().into_any_element(), over(Field::From, cx).into_any_element());
        let from = Row::labeled(FROM_LABEL, vec![Cell::combo(from, field).filled()]);

        let branch_outline = branch_error.is_some().then_some(EditorOutline::Error);
        self.branch.update(cx, |branch, cx| branch.set_outline(branch_outline, cx));
        let height = EditorTextField::height(cx);
        let branch = with(self.branch.clone().into_any_element(), over(Field::Branch, cx).into_any_element());
        let branch = Cell::new(branch, field, height, Padding::all(FOCUS), None).filled();
        let this = cx.weak_entity();
        let check = CheckBox::new("new-worktree-branch", NEW_BRANCH, self.has_branch).on_toggle(move |checked, _, cx| {
            this.update(cx, |this, cx| {
                this.has_branch = checked;
                this.suggest_name(cx);
            })
            .ok();
        });
        let check = Cell::checkbox(check, CheckBox::width(NEW_BRANCH, window, cx));

        let name = BorderedField::new(self.name.clone(), field).outline(outline(name_error));
        let name = with(name.into_any_element(), over(Field::Name, cx).into_any_element());
        let this = cx.weak_entity();
        let location = BrowseField::new(self.location.clone(), field, Browse::Folder)
            .near(&self.shared)
            .outline(outline(location_error))
            .on_browse(move |window, cx| _ = this.update(cx, |this, cx| this.browse(window, cx)));
        let location = with(location.into_any_element(), over(Field::Location, cx).into_any_element());

        let comment = |lines: Vec<String>| {
            let lines: Vec<String> = lines.iter().flat_map(|line| wrapped(line, visible, window, cx)).collect();
            Row::comment_at(lines.join("\n"), labels)
        };
        let mut rows = vec![from];
        match self.from_comment(cx) {
            Some(text) => rows.push(comment(vec![text.to_owned()])),
            // The gap under a comment without a text.
            None => rows[0].bottom_gap = COMPONENT_GAP,
        }
        rows.push(Row::headed(check, vec![branch]).bottom_gap(MEDIUM_ROW_GAP));
        rows.push(Row::labeled(NAME_LABEL, vec![Cell::field(name, field).filled()]));
        rows.push(Row::labeled(LOCATION_LABEL, vec![Cell::field(location, field).filled()]));
        let place = self.location_comment(cx);
        rows.extend((!place.is_empty()).then(|| comment(place)));
        rows
    }

    /// The form as wide as `width`, and its height.
    fn form(&self, width: f32, window: &Window, cx: &mut Context<Self>) -> (AnyElement, f32) {
        let none = 2. * FOCUS;
        let (_, labels, _) = layout(self.rows(none, 0., window, cx), None, window, cx);
        let (_, least, _) = layout_dialog(self.rows(none, labels, window, cx), window, cx);
        let (form, _, height) = layout_dialog(self.rows(none + (width - least).max(0.), labels, window, cx), window, cx);
        (form, height)
    }

    /// How wide the form is with fields of a width.
    fn width_with(&self, field: f32, window: &Window, cx: &mut Context<Self>) -> f32 {
        layout_dialog(self.rows(field, 0., window, cx), window, cx).1
    }

    /// The panel's preferred size when the dialog opens, at least `least` wide, with room for the comments that come later.
    pub fn preferred_size(&self, least: f32, window: &Window, cx: &mut Context<Self>) -> Size<f32> {
        let theme = cx.theme();
        let font = jolt_ui::fonts::ui_font(&theme.ui_font_family);
        let width = |text: &str, size: Pixels| f32::from(java_string_width(text, &font, size, window));
        let small = theme.ui_font_size - px(1.);
        let widest = self.location_comment(cx).iter().map(|line| width(line, small)).fold(0., f32::max);
        let comment = widest.min(COMMENT_COLUMNS * width("0", small)) + 2. * FOCUS;
        let combo = self.from.read(cx).natural_width(window, cx).min(MOST_BOX_WIDTH);
        let text_field = TEXT_FIELD_COLUMNS * width("m", theme.ui_font_size);
        let field = comment.max(combo).max(text_field).max(LEAST_FIELD_WIDTH);
        let width = self.width_with(field, window, cx).max(least);
        let (_, mut height) = self.form(width, window, cx);
        let line = jolt_ui::form_layout::comment("", cx).1;
        height += if self.from_comment(cx).is_none() { line } else { 0. };
        height += if self.will_be_trusted(cx) { line } else { 0. };
        size(width, height)
    }

    pub fn least_width(&self, window: &Window, cx: &mut Context<Self>) -> f32 {
        self.width_with(LEAST_FIELD_WIDTH, window, cx)
    }
}

/// The lines of a comment `width` wide. A path is broken where it has to be (`ExtendableHTMLViewFactory.WORD_WRAP`).
fn wrapped(text: &str, width: f32, window: &Window, cx: &App) -> Vec<String> {
    let theme = cx.theme();
    let (font, size) = (jolt_ui::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size - px(1.));
    let fits = |text: &str| f32::from(java_string_width(text, &font, size, window)) <= width;
    let (mut lines, mut rest) = (Vec::new(), text);
    // Before there is a width.
    while width > 0. && !fits(rest) {
        let ends = rest.char_indices().map(|(at, _)| at).skip(1);
        let end = ends.take_while(|end| fits(&rest[..*end])).last();
        let end = end.or_else(|| rest.char_indices().nth(1).map(|(at, _)| at)).unwrap_or(rest.len());
        let end = if rest[end..].starts_with(' ') { end } else { rest[..end].rfind(' ').unwrap_or(end) };
        let (line, after) = rest.split_at(end.max(1));
        lines.push(line.to_owned());
        rest = after.trim_start_matches(' ');
    }
    lines.push(rest.to_owned());
    lines
}

/// `validateWorktreePath`: why no worktree can be made in `location`, which `inspected` tells of if that counts.
fn location_problem(location: &MachinePath, name: &str, inspected: Option<&Inspected>) -> Option<String> {
    if location.as_os_str().is_empty() {
        return Some("Provide a location for the worktree".into());
    }
    // Java's `Path` can't have it. A relative one would be Jolt's own folder's.
    if location.to_string_lossy().contains('\0') || !location.is_absolute() {
        return Some("Invalid directory path".into());
    }
    let inspected = inspected?;
    let folder = location.join(name);
    if !name.is_empty()
        && let Some(own) = inspected.get(&folder)
    {
        match own.state {
            FolderState::Empty => return None,
            FolderState::NotEmpty => return Some(format!("'{}' is not empty", path_to_display(&folder))),
            FolderState::NotAFolder if own.real_path.is_some() => return Some(format!("'{}' is a file", path_to_display(&folder))),
            _ => {}
        }
    }
    let parent = inspected.get(location)?;
    match parent.state {
        FolderState::Empty | FolderState::NotEmpty if !parent.is_writable => {
            Some(format!("'{}' is not writable", path_to_display(location)))
        }
        FolderState::NotAFolder => Some(format!("'{}' is not a directory", path_to_display(location))),
        _ => None,
    }
}

impl Render for NewWorktreeDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        jolt_ui::size_aware(
            cx.processor(|this, area: Size<Pixels>, window, cx| div().size_full().child(this.form(f32::from(area.width), window, cx).0)),
        )
    }
}

#[cfg(test)]
mod tests {
    use jolt_util::machine_path::MachinePath;

    use gpui::{Entity, TestAppContext, VisualTestContext};
    use jolt_git::RefKind;
    use jolt_protocol::ReadGitRefs;

    use super::{Field, NewWorktreeDialog};

    use crate::workers;

    fn git(folder: &MachinePath, args: &[&str]) {
        let identity = ["-c", "user.name=A", "-c", "user.email=a@a", "-c", "commit.gpgsign=false"];
        let output =
            std::process::Command::new("git").current_dir(folder.as_local().unwrap()).args(identity).args(args).output().expect("git runs");
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    }

    #[gpui::test]
    fn asks_for_a_worktree(cx: &mut TestAppContext) {
        cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
        let folder = tempfile::tempdir().expect("a folder");
        let place = dunce::canonicalize(folder.path()).expect("its path");
        git(MachinePath::new(&place), &["init", "-q", "-b", "main", "app"]);
        let app = place.join("app");
        git(MachinePath::new(&app), &["commit", "-q", "--allow-empty", "-m", "One"]);
        git(MachinePath::new(&app), &["branch", "review/42"]);
        git(MachinePath::new(&app), &["update-ref", "refs/remotes/origin/review/42", "main"]);
        git(MachinePath::new(&app), &["update-ref", "refs/remotes/origin/theirs", "main"]);
        git(MachinePath::new(&app), &["tag", "--no-sign", "v1"]);
        let open = |kind: RefKind, name: &str, cx: &mut TestAppContext| {
            let (from, location) = ((kind, name.to_owned()), place.display().to_string());
            let read = cx.update(|cx| {
                let refs = workers::ask(MachinePath::new(&app), |folder| ReadGitRefs { folder }, cx);
                futures::future::join(workers::repository(MachinePath::new(&app), false, cx), refs)
            });
            let (repository, refs) = cx.foreground_executor().block_on(read);
            let (repository, refs) = (repository.expect("a repository"), refs.flatten().expect("its branches"));
            let (dialog, mut cx) = cx.add_window_view(move |window, cx| {
                NewWorktreeDialog::new(Default::default(), &repository, refs, Some(&from), &location, window, cx)
            });
            cx.run_until_parked_with_frame();
            (dialog, cx.update(|window, _| window.window_handle()))
        };
        // The folder, the branch that is made, what it starts from, and whether that is the user's own.
        type Chosen = (String, Option<String>, String, bool);
        let chosen = |dialog: &Entity<NewWorktreeDialog>, cx: &mut TestAppContext| -> Chosen {
            let new = cx.read(|cx| dialog.read(cx).chosen(cx)).expect("it is whole");
            let name = new.folder.strip_prefix(&place).expect("it is there").display().to_string();
            (name, new.branch, new.from, new.is_own)
        };
        let expected = |name: &str, branch: Option<&str>, from: &str, is_own: bool| {
            (name.to_owned(), branch.map(str::to_owned), from.to_owned(), is_own)
        };
        let type_branch = |dialog: &Entity<NewWorktreeDialog>, text: &str, cx: &mut TestAppContext| {
            let editor = cx.read(|cx| dialog.read(cx).branch.read(cx).editor().clone());
            editor.update(cx, |editor, cx| editor.set_text(text, text.len(), cx));
            cx.run_until_parked_with_frame();
        };
        let problem = |dialog: &Entity<NewWorktreeDialog>, field: Field, cx: &mut TestAppContext| {
            cx.read(|cx| dialog.read(cx).problem(field, cx)).unwrap_or_default()
        };

        // What is there already is not trusted for being there, whoever made it.
        let (dialog, _) = open(RefKind::LocalBranch, "review/42", cx);
        assert_eq!(chosen(&dialog, cx), expected("app-42", None, "review/42", false));
        type_branch(&dialog, "fix it", cx);
        assert_eq!(chosen(&dialog, cx), expected("app-fix-it", Some("fix-it"), "refs/heads/review/42", false));
        let (dialog, _) = open(RefKind::Tag, "v1", cx);
        assert_eq!(chosen(&dialog, cx), expected("app-v1", None, "refs/tags/v1", false));
        let (dialog, _) = open(RefKind::RemoteBranch, "origin/theirs", cx);
        assert_eq!(chosen(&dialog, cx), expected("app-theirs", Some("theirs"), "refs/remotes/origin/theirs", false));

        // A new branch from the default one is. The folder follows its name until another one is typed.
        let (dialog, window) = open(RefKind::LocalBranch, "main", cx);
        assert_eq!(chosen(&dialog, cx), expected("app-main", None, "main", false));
        type_branch(&dialog, "fix/one", cx);
        assert_eq!(chosen(&dialog, cx), expected("app-one", Some("fix/one"), "refs/heads/main", true));
        let name = cx.read(|cx| dialog.read(cx).name.clone());
        name.update(cx, |name, cx| name.set_text("mine", cx));
        cx.run_until_parked_with_frame();
        type_branch(&dialog, "fix/two", cx);
        assert_eq!(chosen(&dialog, cx), expected("mine", Some("fix/two"), "refs/heads/main", true));

        // What is typed is checked at once, and what is missing with OK.
        type_branch(&dialog, "review/42", cx);
        assert_eq!(problem(&dialog, Field::Branch, cx), "Local branch review/42 already exists");
        type_branch(&dialog, "fix/two", cx);
        name.update(cx, |name, cx| name.set_text("a/b", cx));
        cx.run_until_parked_with_frame();
        assert!(problem(&dialog, Field::Name, cx).starts_with("Name should contain only"));
        name.update(cx, |name, cx| name.set_text("", cx));
        cx.run_until_parked_with_frame();
        assert!(cx.read(|cx| dialog.read(cx).is_ok_enabled(cx)));
        let mut visual = VisualTestContext::from_window(window, cx);
        assert!(!dialog.update_in(&mut visual, |dialog, window, cx| dialog.apply(window, cx)));
        assert!(!cx.read(|cx| dialog.read(cx).is_ok_enabled(cx)));

        // The remote branch's own name is taken.
        let (dialog, window) = open(RefKind::RemoteBranch, "origin/review/42", cx);
        let mut visual = VisualTestContext::from_window(window, cx);
        assert!(!dialog.update_in(&mut visual, |dialog, window, cx| dialog.apply(window, cx)));
        assert!(problem(&dialog, Field::From, cx).contains("already exists, provide explicit name"));
        type_branch(&dialog, "review/43", cx);
        assert!(cx.read(|cx| dialog.read(cx).is_ok_enabled(cx)));
    }
}
