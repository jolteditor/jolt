// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/configurable/VcsGeneralSettingsConfigurable.kt
// - platform/vcs-impl/src/com/intellij/options/VcsGeneralEditorOptionsExtension.kt
// - plugins/git4idea/backend/src/rebase/log/GitLogCommitEditingConfigurable.kt

//! Version Control | Confirmation: what git is told of created and deleted files, what is asked before some actions, and how
//! changes are marked.

use gpui::{App, AppContext as _, Context, Entity, IntoElement, Render, SharedString, Subscription, Window};
use jolt_editor::{ChangeMarks, EditorSettings};
use jolt_ui::checkbox::CheckBox;
use jolt_ui::combo_box::{ComboBox, ComboBoxEvent};
use jolt_ui::spinner::Spinner;
use jolt_ui::text_field::{TextField, TextFieldEvent};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::editor_general::field;
use crate::form::{Cell, MEDIUM_ROW_GAP, Row, SMALL_GAP, layout};
use crate::text::{control_text, file_manager_name, message, text};
use crate::vcs_configuration::{self as stored, Confirmation, FileQuestion, VcsNumber, VcsOption};

pub const ID: &str = "project.propVCSSupport.Confirmation";

const VCS: &str = "messages.VcsBundle";
const GIT: &str = "messages.GitBundle";
const APPLICATION: &str = "messages.ApplicationBundle";
/// `DEFAULT_COMMENT_WIDTH`.
const COMMENT_COLUMNS: usize = 70;

/// Whether to show a created patch, in the order of `ShowPatchAfterCreationEnum`.
const SHOWS_PATCH: [Option<bool>; 3] = [None, Some(false), Some(true)];

/// The page's check boxes, in its order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Toggle {
    ExternalFiles,
    UpdateOptions,
    DropCommits,
    Server,
    RecentlyChanged,
    DirtyFolders,
    Workspace,
    HistoryLimit,
    Gutter,
    ScrollBar,
    Whitespace,
}

impl Toggle {
    const ALL: [Self; 11] = [
        Self::ExternalFiles,
        Self::UpdateOptions,
        Self::DropCommits,
        Self::Server,
        Self::RecentlyChanged,
        Self::DirtyFolders,
        Self::Workspace,
        Self::HistoryLimit,
        Self::Gutter,
        Self::ScrollBar,
        Self::Whitespace,
    ];

    fn text(self, cx: &App) -> SharedString {
        let (bundle, key) = match self {
            Self::ExternalFiles => {
                let text = text(VCS, "checkbox.including.files.created.outside.ide", &["Jolt"], cx);
                return jolt_ui::mnemonic::replace_mnemonic_ampersand(&text).into();
            }
            Self::UpdateOptions => (VCS, "vcs.command.name.update"),
            Self::DropCommits => (GIT, "settings.show.rebase.log.drop.confirmation"),
            Self::Server => (VCS, "vcs.config.track.changed.on.server"),
            Self::RecentlyChanged => (VCS, "settings.checkbox.show.changed.in.last"),
            Self::DirtyFolders => (VCS, "checkbox.show.dirty.recursively"),
            Self::Workspace => (VCS, "radio.restore.workspace.on.branch.switching"),
            Self::HistoryLimit => (VCS, "settings.checkbox.limit.history.to"),
            Self::Gutter => (APPLICATION, "editor.options.highlight.modified.line"),
            Self::ScrollBar => (APPLICATION, "editor.options.highlight.modified.line.error.stripe"),
            Self::Whitespace => (APPLICATION, "editor.options.whitespace.line.color"),
        };
        control_text(bundle, key, cx)
    }

    /// Whether Jolt has nothing yet that asks for the option.
    fn is_unported(self) -> bool {
        matches!(self, Self::Server | Self::RecentlyChanged | Self::Workspace | Self::HistoryLimit)
    }

    fn option(self) -> Option<VcsOption> {
        Some(match self {
            Self::ExternalFiles => VcsOption::AddsExternalFiles,
            Self::DropCommits => VcsOption::AsksToDropCommits,
            Self::Server => VcsOption::ChecksServer,
            Self::RecentlyChanged => VcsOption::ShowsRecentlyChanged,
            Self::DirtyFolders => VcsOption::ShowsDirtyFolders,
            Self::Workspace => VcsOption::RestoresWorkspace,
            Self::HistoryLimit => VcsOption::LimitsHistory,
            Self::UpdateOptions | Self::Gutter | Self::ScrollBar | Self::Whitespace => return None,
        })
    }
}

/// The page's numbers, each with its least, its most and its step.
const NUMBERS: [(VcsNumber, i64, i64, i64); 3] =
    [(VcsNumber::ServerInterval, 5, 48 * 10 * 60, 5), (VcsNumber::RecentDays, 1, 31, 1), (VcsNumber::HistoryRows, 10, 1_000_000, 10)];

fn confirmation_text(question: FileQuestion, confirmation: Confirmation, cx: &mut App) -> SharedString {
    let key = match (question, confirmation) {
        (FileQuestion::Add, Confirmation::Ask) => "radio.after.creation.show.options",
        (FileQuestion::Add, Confirmation::Always) => "radio.after.creation.add.silently",
        (FileQuestion::Add, Confirmation::Never) => "radio.after.creation.do.not.add",
        (FileQuestion::Remove, Confirmation::Ask) => "radio.after.deletion.show.options",
        (FileQuestion::Remove, Confirmation::Always) => "radio.after.deletion.remove.silently",
        (FileQuestion::Remove, Confirmation::Never) => "radio.after.deletion.do.not.remove",
    };
    message(VCS, key, cx)
}

fn patch_text(shows: Option<bool>, cx: &mut App) -> SharedString {
    match shows {
        None => message(VCS, "show.patch.in.explorer.after.creation.combobox.text.ask", cx),
        Some(false) => message(VCS, "show.patch.in.explorer.after.creation.combobox.text.no", cx),
        Some(true) => text(VCS, "show.patch.in.explorer.after.creation.combobox.text.show.in.file.manager", &[file_manager_name()], cx),
    }
}

/// What the page shows, or a project has.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Values {
    boxes: [bool; Toggle::ALL.len()],
    added: Confirmation,
    removed: Confirmation,
    shows_patch: Option<bool>,
    numbers: [i64; NUMBERS.len()],
}

impl Values {
    fn read(root: Option<&MachinePath>, cx: &App) -> Self {
        let marks = cx.try_global::<EditorSettings>().map(|settings| settings.change_marks).unwrap_or_default();
        let on = |toggle: Toggle| match (toggle, root) {
            (Toggle::UpdateOptions, root) => root.is_none_or(stored::shows_update_options),
            (Toggle::Gutter, _) => marks.in_gutter,
            (Toggle::ScrollBar, _) => marks.on_scroll_bar,
            (Toggle::Whitespace, _) => marks.whitespace,
            (_, root) => toggle.option().is_some_and(|option| root.map_or(option.default(), |root| stored::is_on(root, option))),
        };
        let confirmation = |question| root.map(|root| stored::confirmation(root, question)).unwrap_or_default();
        Self {
            boxes: Toggle::ALL.map(on),
            added: confirmation(FileQuestion::Add),
            removed: confirmation(FileQuestion::Remove),
            shows_patch: root.and_then(stored::shows_created_patch),
            numbers: NUMBERS.map(|(which, ..)| root.map_or(which.default(), |root| stored::number(root, which))),
        }
    }

    fn is_on(&self, toggle: Toggle) -> bool {
        self.boxes[toggle as usize]
    }

    fn write(&self, root: &MachinePath) {
        for toggle in Toggle::ALL {
            if let Some(option) = toggle.option() {
                stored::set_on(root, option, self.is_on(toggle));
            }
        }
        stored::set_shows_update_options(root, self.is_on(Toggle::UpdateOptions));
        stored::set_confirmation(root, FileQuestion::Add, self.added);
        stored::set_confirmation(root, FileQuestion::Remove, self.removed);
        stored::set_shows_created_patch(root, self.shows_patch);
        for ((which, ..), value) in NUMBERS.into_iter().zip(self.numbers) {
            stored::set_number(root, which, value);
        }
    }
}

/// `VcsGeneralSettingsConfigurable`.
pub struct ConfirmationPage {
    root: Option<MachinePathBuf>,
    shown: Values,
    saved: Values,
    added: Entity<ComboBox>,
    removed: Entity<ComboBox>,
    shows_patch: Entity<ComboBox>,
    numbers: [Entity<TextField>; NUMBERS.len()],
    width: f32,
    preferred_width: f32,
    _subscriptions: Vec<Subscription>,
}

pub fn search_hits(cx: &mut App) -> Vec<SharedString> {
    let mut hits: Vec<SharedString> = [
        (VCS, "settings.general.confirmation.group.title"),
        (VCS, "settings.border.when.files.are.created"),
        (VCS, "settings.when.files.are.deleted"),
        (VCS, "settings.general.show.options.before.command.label"),
        (VCS, "settings.general.changes.group.title"),
        (VCS, "show.patch.in.explorer.after.creation.label"),
        (APPLICATION, "editor.options.gutter.group"),
    ]
    .map(|(bundle, key)| message(bundle, key, cx))
    .into();
    hits.extend(Toggle::ALL.map(|toggle| jolt_ui::mnemonic::without_marker(&toggle.text(cx)).into()));
    hits
}

impl ConfirmationPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let root = cx.try_global::<crate::ProjectRoot>().and_then(|root| root.0.clone());
        let saved = Values::read(root.as_deref(), cx);
        let question = |question, chosen, cx: &mut Context<Self>| {
            let texts = Confirmation::ALL.map(|confirmation| confirmation_text(question, confirmation, cx)).to_vec();
            cx.new(|cx| ComboBox::new(texts, place(&Confirmation::ALL, chosen), cx))
        };
        let (added, removed) = (question(FileQuestion::Add, saved.added, cx), question(FileQuestion::Remove, saved.removed, cx));
        let texts = SHOWS_PATCH.map(|shows| patch_text(shows, cx)).to_vec();
        let shows_patch = cx.new(|cx| {
            let mut combo = ComboBox::new(texts, place(&SHOWS_PATCH, saved.shows_patch), cx);
            combo.set_default_renderer();
            combo
        });
        let numbers = saved.numbers.map(|number| field(&number.to_string(), cx));
        let mut subscriptions = vec![
            cx.subscribe(&added, |page, _, ComboBoxEvent::Changed(index), cx| {
                page.change(|values| values.added = Confirmation::ALL[*index], cx);
            }),
            cx.subscribe(&removed, |page, _, ComboBoxEvent::Changed(index), cx| {
                page.change(|values| values.removed = Confirmation::ALL[*index], cx);
            }),
            cx.subscribe(&shows_patch, |page, _, ComboBoxEvent::Changed(index), cx| {
                page.change(|values| values.shows_patch = SHOWS_PATCH[*index], cx);
            }),
        ];
        subscriptions.extend(numbers.iter().zip(NUMBERS).enumerate().map(|(index, (field, (_, least, most, _)))| {
            cx.subscribe(field, move |page, field, _: &TextFieldEvent, cx| {
                if let Some(number) = Spinner::value(&field, least as f64, most as f64, cx) {
                    page.change(|values| values.numbers[index] = number as i64, cx);
                }
            })
        }));
        Self {
            root,
            shown: saved,
            saved,
            added,
            removed,
            shows_patch,
            numbers,
            width: 0.,
            preferred_width: 0.,
            _subscriptions: subscriptions,
        }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = width;
    }

    pub fn preferred_width(&self) -> f32 {
        self.preferred_width
    }

    pub fn is_modified(&self, _: &App) -> bool {
        self.shown != self.saved
    }

    pub fn apply(&mut self, cx: &mut Context<Self>) {
        if self.is_modified(cx) {
            if let Some(root) = self.root.as_deref() {
                self.shown.write(root);
            }
            let (in_gutter, on_scroll_bar) = (self.shown.is_on(Toggle::Gutter), self.shown.is_on(Toggle::ScrollBar));
            let marks = ChangeMarks { in_gutter, on_scroll_bar, whitespace: self.shown.is_on(Toggle::Whitespace) };
            let mut settings = cx.try_global::<EditorSettings>().cloned().unwrap_or_default();
            if settings.change_marks != marks {
                settings.change_marks = marks;
                cx.set_global(settings);
            }
            cx.refresh_windows();
        }
        self.saved = self.shown;
        cx.notify();
    }

    pub fn reset(&mut self, cx: &mut Context<Self>) {
        *self = Self::new(cx);
        cx.notify();
    }

    fn change(&mut self, change: impl FnOnce(&mut Values), cx: &mut Context<Self>) {
        change(&mut self.shown);
        cx.notify();
    }

    fn check_box(&self, toggle: Toggle, enabled: bool, window: &Window, cx: &mut Context<Self>) -> Cell {
        let text = toggle.text(cx);
        let width = CheckBox::width(&text, window, cx);
        let page = cx.weak_entity();
        let check_box = CheckBox::new(("confirmation", toggle as usize), text.clone(), self.shown.is_on(toggle))
            .enabled(enabled)
            .unported_when(toggle.is_unported())
            .on_toggle(move |on, _, cx| {
                page.update(cx, |page, cx| page.change(|values| values.boxes[toggle as usize] = on, cx)).ok();
            });
        Cell::checkbox(check_box, width).searchable(text)
    }

    /// A check box, the number that goes with it, and what the number is of.
    fn numbered(&self, toggle: Toggle, which: VcsNumber, unit: &str, window: &Window, cx: &mut Context<Self>) -> Row {
        let index = which as usize;
        let (_, least, most, step) = NUMBERS[index];
        let spinner = Spinner::new(self.numbers[index].clone(), least, most).step(step).enabled(self.shown.is_on(toggle));
        Row::new(vec![
            self.check_box(toggle, true, window, cx).gap(SMALL_GAP),
            Cell::field(spinner, Spinner::width(most, window, cx)).unported().gap(SMALL_GAP),
            Cell::label(message(VCS, unit, cx), window, cx),
        ])
    }

    /// The row of what is asked about created or deleted files, its label and combo box with the names of the version controls.
    fn question(&self, label: &str, combo: &Entity<ComboBox>, ids: [&'static str; 2], window: &Window, cx: &mut Context<Self>) -> Row {
        let tooltip = applicable(cx);
        let label = Cell::label(control_text(VCS, label, cx), window, cx).tooltip(ids[0], tooltip.clone());
        Row::headed(label, vec![combo_cell(combo, window, cx).tooltip(ids[1], tooltip)])
    }
}

fn place<T: PartialEq>(all: &[T], one: T) -> usize {
    all.iter().position(|each| *each == one).unwrap_or(0)
}

fn combo_cell(combo: &Entity<ComboBox>, window: &Window, cx: &App) -> Cell {
    let width = combo.read(cx).preferred_width(window, cx);
    Cell::combo(combo.clone(), width).searchable_items(super::appearance::items(combo, cx))
}

/// `updateApplicableVcsesTooltip`.
fn applicable(cx: &App) -> SharedString {
    text(VCS, "description.text.option.applicable.to.vcses", &["Git"], cx)
}

impl Render for ConfirmationPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut created = self.question("settings.border.when.files.are.created", &self.added, ["created", "created-choice"], window, cx);
        created.cells.push(self.check_box(Toggle::ExternalFiles, self.shown.added == Confirmation::Always, window, cx));
        let deleted = self.question("settings.when.files.are.deleted", &self.removed, ["deleted", "deleted-choice"], window, cx);
        let update = self.check_box(Toggle::UpdateOptions, true, window, cx).tooltip("update-options", applicable(cx));
        let marked = self.shown.is_on(Toggle::Gutter);
        let recent_comment = message(VCS, "settings.checkbox.show.changed.in.last.comment", cx);
        let workspace_comment = message(VCS, "radio.restore.workspace.on.branch.switching.comment", cx);
        let patch = combo_cell(&self.shows_patch, window, cx);
        let rows = vec![
            Row::group(message(VCS, "settings.general.confirmation.group.title", cx)).top_gap(0.),
            created.indent(1),
            deleted.indent(1),
            Row::labeled(control_text(VCS, "settings.general.show.options.before.command.label", cx), vec![update]).indent(1),
            Row::new(vec![self.check_box(Toggle::DropCommits, true, window, cx)]).indent(1),
            Row::comment(message(GIT, "settings.show.rebase.log.drop.confirmation.description", cx), true).indent(1),
            Row::group(message(VCS, "settings.general.changes.group.title", cx)),
            self.numbered(Toggle::Server, VcsNumber::ServerInterval, "settings.check.every.minutes", window, cx).indent(1),
            self.numbered(Toggle::RecentlyChanged, VcsNumber::RecentDays, "settings.checkbox.measure.days", window, cx).indent(1),
            Row::comment_wrapped(&recent_comment, COMMENT_COLUMNS, true, window, cx).indent(1),
            Row::new(vec![self.check_box(Toggle::DirtyFolders, true, window, cx)]).indent(1),
            Row::labeled(control_text(VCS, "show.patch.in.explorer.after.creation.label", cx), vec![patch]).top_gap(MEDIUM_ROW_GAP),
            Row::new(vec![self.check_box(Toggle::Workspace, true, window, cx)]),
            Row::comment_wrapped(&workspace_comment, COMMENT_COLUMNS, true, window, cx),
            self.numbered(Toggle::HistoryLimit, VcsNumber::HistoryRows, "settings.checkbox.rows", window, cx),
            Row::group(message(APPLICATION, "editor.options.gutter.group", cx)),
            Row::new(vec![self.check_box(Toggle::Gutter, true, window, cx)]).indent(1),
            Row::new(vec![self.check_box(Toggle::ScrollBar, marked, window, cx)]).indent(2),
            Row::new(vec![self.check_box(Toggle::Whitespace, marked, window, cx)]).indent(2),
        ];
        let (page, preferred_width, _) = layout(rows, Some(self.width), window, cx);
        self.preferred_width = preferred_width;
        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn keeps_what_is_applied(cx: &mut gpui::TestAppContext) {
        let root = MachinePath::new("/nowhere/confirmation-page");
        crate::ProjectProperties::keep_in_memory(root);
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            cx.set_global(EditorSettings::default());
            cx.set_global(crate::ProjectRoot(Some(root.to_path_buf())));
        });
        let page = cx.new(ConfirmationPage::new);
        page.update(cx, |page, cx| {
            assert!(!page.is_modified(cx));
            assert_eq!((page.shown.added, page.shown.removed, page.shown.shows_patch), (Confirmation::Ask, Confirmation::Ask, None));
            assert_eq!(page.shown.numbers, [60, 31, 1000]);
            let on: Vec<_> = Toggle::ALL.into_iter().filter(|toggle| page.shown.is_on(*toggle)).collect();
            use Toggle::*;
            assert_eq!(on, [UpdateOptions, DropCommits, Workspace, HistoryLimit, Gutter, ScrollBar, Whitespace]);
        });
        let (added, limit) = page.read_with(cx, |page, _| (page.added.clone(), page.numbers[2].clone()));
        added.update(cx, |_, cx| cx.emit(ComboBoxEvent::Changed(1)));
        limit.update(cx, |field, cx| field.set_text("20", cx));
        page.update(cx, |page, cx| {
            let shown = &mut page.shown;
            for toggle in [Toggle::ExternalFiles, Toggle::DirtyFolders, Toggle::Whitespace, Toggle::UpdateOptions] {
                shown.boxes[toggle as usize] = !shown.boxes[toggle as usize];
            }
            shown.shows_patch = Some(true);
            assert_eq!(page.shown.added, Confirmation::Never);
            assert!(page.is_modified(cx));
            page.apply(cx);
            assert!(!page.is_modified(cx));
            let applied = page.shown;
            assert_eq!(applied.numbers, [60, 31, 20]);
            page.reset(cx);
            assert_eq!(page.shown, applied);
            let marks = cx.global::<EditorSettings>().change_marks;
            assert_eq!(marks, ChangeMarks { in_gutter: true, on_scroll_bar: true, whitespace: false });
        });
        assert!(!stored::shows_update_options(root));
        assert!(stored::is_on(root, VcsOption::ShowsDirtyFolders));
        assert_eq!(stored::confirmation(root, FileQuestion::Add), Confirmation::Never);
        assert_eq!(stored::confirmation(root, FileQuestion::Remove), Confirmation::Ask);
    }
}
