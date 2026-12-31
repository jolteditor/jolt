// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/AnnotateToggleAction.java (doAnnotate, addActionsFromExtensions)
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/ShowDiffFromAnnotation.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/ShowHideAspectAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/ShowAnnotationColorsAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/ShowShortenNames.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/AnnotateDiffOnHoverToggleAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/CopyRevisionNumberFromAnnotateAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/AnnotateCurrentRevisionAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/AnnotatePreviousRevisionAction.java
// - plugins/git4idea/backend/src/actions/GitToggleAnnotationOptionsActionProvider.java
// - platform/diff-api/src/com/intellij/openapi/diff/DiffNavigationContext.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/history/ShowInFileHistoryAnnotationActionProvider.kt

//! The menu of a line's annotation, and what its entries do.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, AppContext as _, ClipboardItem, Context, Entity, Pixels, Point, SharedString, Window};
use jolt_editor::{AnnotatedLine, Editor};
use jolt_git::DetectMovements;
use jolt_settings::{AnnotationColors, AnnotationSettings, LogOption, ShortNameType};
use jolt_ui::popup_menu::{ActionTexts, ContextMenu, MenuEntry, MenuIcon, MenuItem};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::{FileAnnotation, VCS_BUNDLE};
use crate::change_diff::ChangeRequest;
use crate::diff_viewer::Start;

const GIT_BUNDLE: &str = "messages.GitBundle";
const LOG_BUNDLE: &str = "messages.VcsLogBundle";

const CLOSE: &str = "Annotations.Close";
const SHOW_DIFF: &str = "Annotations.ShowDiff";
const COPY_REVISION: &str = "Annotations.CopyRevisionNumber";
const ANNOTATE_REVISION: &str = "Annotations.AnnotateRevision";
const ANNOTATE_PREVIOUS: &str = "Annotations.AnnotatePreviousRevision";
const SHOW_IN_HISTORY: &str = "Annotations.ShowInFileHistory";
const DIFF_ON_HOVER: &str = "Annotations.ShowDiffOnHover";
const COMMIT_DATE: &str = "Annotations.ShowCommitTimestamp";
/// `ShowDiffFromAnnotation.ourVicinity`.
const VICINITY: usize = 5;

/// Shows a change of a commit in a comparison, at a line of it.
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = jolt, no_json)]
pub(crate) struct ShowCommittedChange {
    pub chain: Vec<ChangeRequest>,
    pub index: usize,
    pub start: Option<Start>,
}

/// A line to find again in a comparison, by its text and the texts of lines before it (`DiffNavigationContext`).
#[derive(PartialEq, Debug)]
pub struct LineContext {
    before: Vec<String>,
    text: String,
}

impl LineContext {
    /// `createDiffNavigationContext`: by the lines of the same commit before it, or for a blank line one near it.
    fn of(lines: &[&str], line: usize, is_of_commit: impl Fn(usize) -> bool) -> Option<Self> {
        let is_blank = |line: usize| lines[line].trim().is_empty();
        lines.get(line)?;
        let after = line + 1..(line + VICINITY).min(lines.len());
        let mut near = after.chain((line.saturating_sub(VICINITY)..line).rev());
        let line = if is_blank(line) { near.find(|line| is_of_commit(*line) && !is_blank(*line)).unwrap_or(line) } else { line };
        let before = (0..line).filter(|line| is_of_commit(*line) && !is_blank(*line));
        Some(Self { before: before.map(|line| lines[line].to_owned()).collect(), text: lines[line].to_owned() })
    }

    /// `contextMatchCheck`: the line's number among these, told by their numbers.
    pub fn find(&self, lines: impl Iterator<Item = (usize, String)>) -> Option<usize> {
        let mut lines = lines;
        for expected in &self.before {
            lines.find(|(_, text)| text.trim() == expected.trim())?;
        }
        lines.find(|(_, text)| text.trim() == self.text.trim()).map(|(line, _)| line)
    }
}

fn message(bundle: &str, key: &str, cx: &App) -> SharedString {
    ActionTexts::message(bundle, key, &[], cx).unwrap_or_default()
}

fn toggle(id: impl Into<SharedString>, text: SharedString, checked: bool) -> MenuEntry {
    MenuEntry::Item(MenuItem { icon: if checked { MenuIcon::Checked } else { MenuIcon::Unchecked }, ..MenuItem::new(id, text) })
}

fn submenu(id: &'static str, text: SharedString, entries: Vec<MenuEntry>) -> MenuEntry {
    MenuEntry::Item(MenuItem { submenu: Some(entries), ..MenuItem::new(id, text) })
}

/// The names of the toggles in the View menu, by which columns they show.
type Column = (&'static str, &'static str, fn(&mut AnnotationSettings) -> &mut bool);
const COLUMNS: [Column; 4] = [
    ("Annotations.Revision", "line.annotation.aspect.revision", |settings| &mut settings.revision),
    ("Annotations.Date", "line.annotation.aspect.date", |settings| &mut settings.date),
    ("Annotations.Author", "line.annotation.aspect.author", |settings| &mut settings.author),
    ("Annotations.CommitNumber", "annotation.commit.number", |settings| &mut settings.commit_number),
];

fn color_mode(colors: AnnotationColors) -> (&'static str, &'static str) {
    match colors {
        AnnotationColors::Author => ("Annotations.Colors.Author", "annotations.color.mode.author"),
        AnnotationColors::Order => ("Annotations.Colors.Order", "annotations.color.mode.order"),
        AnnotationColors::None => ("Annotations.Colors.Hide", "annotations.color.mode.hide"),
    }
}

fn name_type(names: ShortNameType) -> (&'static str, &'static str) {
    match names {
        ShortNameType::Initials => ("Annotations.Names.Initials", "annotations.short.name.type.initials"),
        ShortNameType::LastName => ("Annotations.Names.LastName", "annotations.short.name.type.last.name"),
        ShortNameType::FirstName => ("Annotations.Names.FirstName", "annotations.short.name.type.first.name"),
        ShortNameType::FullName => ("Annotations.Names.FullName", "annotations.short.name.type.full.name"),
        ShortNameType::Email => ("Annotations.Names.Email", "annotations.short.name.type.email"),
    }
}

/// The options that change what Git tells: each with its text, whether it is on, and the options after choosing it.
fn blame_options(options: jolt_git::BlameOptions) -> [(&'static str, &'static str, bool, jolt_git::BlameOptions); 3] {
    let movements = |movements| jolt_git::BlameOptions { movements, ..options };
    let (within, across) = (options.movements != DetectMovements::None, options.movements == DetectMovements::Outer);
    [
        (
            "Annotations.IgnoreWhitespaces",
            "annotations.options.ignore.whitespaces",
            options.ignore_whitespaces,
            jolt_git::BlameOptions { ignore_whitespaces: !options.ignore_whitespaces, ..options },
        ),
        (
            "Annotations.MovementsWithinFile",
            "annotations.options.detect.movements.within.file",
            within,
            movements(if within { DetectMovements::None } else { DetectMovements::Inner }),
        ),
        (
            "Annotations.MovementsAcrossFiles",
            "annotations.options.detect.movements.across.files",
            across,
            movements(if across { DetectMovements::Inner } else { DetectMovements::Outer }),
        ),
    ]
}

/// Shows the menu for a right click on an editor's annotations.
#[allow(clippy::too_many_arguments)]
pub(crate) fn show<V: 'static>(
    host: &mut V,
    menu: fn(&mut V) -> &mut ContextMenu,
    editor: &Entity<Editor>,
    at: AnnotatedLine,
    in_dialog: bool,
    position: Point<Pixels>,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let Some(annotation) = editor.read(cx).annotated_by::<FileAnnotation>() else { return };
    let entries = annotation.menu_entries(at, in_dialog, cx);
    let (editor, shown) = (editor.clone(), annotation.clone());
    let choose = move |_: &mut V, id: SharedString, window: &mut Window, cx: &mut Context<V>| shown.choose(&id, at, &editor, window, cx);
    ContextMenu::show(host, menu, entries, position, choose, window, cx);
    ContextMenu::keep_for_toggles(host, menu, move |_, _, cx| annotation.menu_entries(at, in_dialog, cx), window, cx);
}

impl FileAnnotation {
    fn line(&self, at: AnnotatedLine) -> Option<usize> {
        let AnnotatedLine::Line(line) = at else { return None };
        Some(line).filter(|line| *line < self.lines.len())
    }

    fn menu_entries(&self, at: AnnotatedLine, in_dialog: bool, cx: &App) -> Vec<MenuEntry> {
        let mut settings = AnnotationSettings::get(cx);
        let line = self.line(at);
        // EditorBundle `close.editor.annotations.action.name`.
        let mut entries = vec![MenuEntry::Item(MenuItem::new(CLOSE, "Close Annotations"))];
        let mut show_diff = MenuItem::new(SHOW_DIFF, ActionTexts::text("Diff.ShowDiff", None, cx).unwrap_or_default());
        show_diff.icon = MenuIcon::Path("expui/vcs/diff.svg".into());
        show_diff.enabled = line.is_some();
        // Comparisons of a commit's files open in the editor's tabs only.
        show_diff.unported = in_dialog;
        entries.push(MenuEntry::Item(show_diff));
        entries.push(submenu("Annotations.View", message(VCS_BUNDLE, "annotate.action.view.group.text", cx), {
            let columns = COLUMNS.iter().filter(|(_, key, _)| *key != "annotation.commit.number" || self.has_numbers());
            let mut view: Vec<_> = columns.map(|(id, key, of)| toggle(*id, message(VCS_BUNDLE, key, cx), *of(&mut settings))).collect();
            view.push(MenuEntry::Separator);
            let colors = AnnotationColors::ALL.map(|(colors, _)| {
                let (id, key) = color_mode(colors);
                toggle(id, message(VCS_BUNDLE, key, cx), settings.colors == colors)
            });
            view.push(submenu("Annotations.Colors", message(VCS_BUNDLE, "annotations.color.mode.group.colors", cx), colors.into()));
            let names = ShortNameType::ALL.map(|(names, _)| {
                let (id, key) = name_type(names);
                toggle(id, message(VCS_BUNDLE, key, cx), settings.names == names)
            });
            view.push(submenu("Annotations.Names", message(VCS_BUNDLE, "annotations.short.name.type.group.names", cx), names.into()));
            view.push(MenuEntry::Separator);
            let on_hover = message(VCS_BUNDLE, "action.annotate.show.diff.preview.on.hover.text", cx);
            view.push(toggle(DIFF_ON_HOVER, on_hover, settings.diff_on_hover));
            view
        }));
        if line.is_some() {
            let copy = MenuItem::new(COPY_REVISION, message(VCS_BUNDLE, "copy.revision.number.action", cx));
            entries.push(MenuEntry::Item(MenuItem { icon: MenuIcon::Path("expui/general/copy.svg".into()), ..copy }));
        }
        entries.push(MenuEntry::Separator);
        if !in_dialog {
            for (id, key) in
                [(ANNOTATE_REVISION, "action.annotate.revision.text"), (ANNOTATE_PREVIOUS, "action.annotate.previous.revision.text")]
            {
                let icon = MenuIcon::Path("expui/general/listFiles.svg".into());
                let enabled = self.revision_to_annotate(id, at).is_some();
                entries.push(MenuEntry::Item(MenuItem { icon, enabled, ..MenuItem::new(id, message(VCS_BUNDLE, key, cx)) }));
            }
        }
        if line.is_some() {
            let text = message(LOG_BUNDLE, "vcs.log.action.show.in.file.history.text", cx);
            entries.push(MenuEntry::Item(MenuItem::new(SHOW_IN_HISTORY, text)));
        }
        entries.push(submenu("Annotations.Options", message(GIT_BUNDLE, "annotations.options.group", cx), {
            let options = blame_options(settings.blame);
            let mut options: Vec<_> = options.map(|(id, key, checked, _)| toggle(id, message(GIT_BUNDLE, key, cx), checked)).into();
            let commit_date = message(LOG_BUNDLE, "prefer.commit.timestamp.action.text.show", cx);
            options.push(toggle(COMMIT_DATE, commit_date, LogOption::CommitDate.is_on(cx)));
            options
        }));
        entries
    }

    /// The commit whose version of the file one of the two actions annotates, and the file's path there
    /// (`AnnotateRevisionAction.getFileRevision`).
    fn revision_to_annotate(&self, id: &str, at: AnnotatedLine) -> Option<(String, MachinePathBuf)> {
        match (id, at) {
            (ANNOTATE_REVISION, _) => self.commit(self.line(at)?).map(|commit| (commit.hash.clone(), commit.path.clone().into())),
            // `GitPreviousFileRevisionProvider.getLastRevision`.
            (_, AnnotatedLine::Changed(_)) => Some((self.revision.clone()?, self.path.clone())),
            _ => self.previous_revision(self.line(at)?),
        }
    }

    /// `AnnotateRevisionActionBase.actionPerformed`. The line is one of the text annotated, but is looked for as one of the
    /// editor's text, as IntelliJ does.
    fn annotate_revision(&self, id: &str, at: AnnotatedLine, editor: &Entity<Editor>, window: &mut Window, cx: &mut App) {
        let Some((hash, path)) = self.revision_to_annotate(id, at) else { return };
        let (AnnotatedLine::Line(line) | AnnotatedLine::Changed(line)) = at else { return };
        let text = editor.read(cx).document().contents().to_string().into();
        let root = self.repository.root().to_owned();
        window.dispatch_action(Box::new(super::AnnotateRevision { path: root.join(path), root: root, hash, line, text }), cx);
    }

    fn choose(self: &Rc<Self>, id: &str, at: AnnotatedLine, editor: &Entity<Editor>, window: &mut Window, cx: &mut App) {
        let line = self.line(at);
        match id {
            CLOSE => return editor.update(cx, |editor, cx| editor.set_annotation(None, cx)),
            ANNOTATE_REVISION | ANNOTATE_PREVIOUS => return self.annotate_revision(id, at, editor, window, cx),
            SHOW_DIFF => return line.map_or((), |line| self.show_diff(line, window, cx)),
            // The history of what is annotated, at the line's commit.
            SHOW_IN_HISTORY => {
                if let Some(commit) = line.and_then(|line| self.commit(line)) {
                    let (path, revision) = (self.repository.root().join(&self.path), self.revision.clone());
                    window
                        .dispatch_action(Box::new(super::ShowFileHistory { path: path, revision, commit: Some(commit.hash.clone()) }), cx);
                }
                return;
            }
            COPY_REVISION => {
                if let Some(commit) = line.and_then(|line| self.commit(line)) {
                    cx.write_clipboard(gpui::ClipboardKind::Standard, ClipboardItem::new_string(commit.hash.clone()));
                }
                return;
            }
            COMMIT_DATE => return LogOption::CommitDate.toggle(cx),
            _ => {}
        }
        let mut settings = AnnotationSettings::get(cx);
        if let Some((.., options)) = blame_options(settings.blame).into_iter().find(|option| option.0 == id) {
            settings.blame = options;
            cx.set_global(settings);
            jolt_settings::save(cx);
            return super::reload_all(cx);
        }
        if id == DIFF_ON_HOVER {
            settings.diff_on_hover = !settings.diff_on_hover;
        } else if let Some((.., column)) = COLUMNS.iter().find(|column| column.0 == id) {
            let shown = column(&mut settings);
            *shown = !*shown;
        } else if let Some((colors, _)) = AnnotationColors::ALL.into_iter().find(|(colors, _)| color_mode(*colors).0 == id) {
            settings.colors = colors;
        } else if let Some((names, _)) = ShortNameType::ALL.into_iter().find(|(names, _)| name_type(*names).0 == id) {
            settings.names = names;
        } else {
            return;
        }
        cx.set_global(settings);
        jolt_settings::save(cx);
        // `revalidateMarkupInAllEditors`.
        for editor in jolt_editor::annotated_editors(cx) {
            editor.update(cx, |editor, cx| editor.refresh_annotation(cx));
        }
    }

    /// `ShowDiffFromAnnotation.loadRequests`: a comparison of all that a line's commit changed, at the line.
    fn show_diff(self: &Rc<Self>, line: usize, window: &mut Window, cx: &mut App) {
        let Some(commit) = self.commit(line).cloned() else { return };
        let (repository, file, lines) = (self.repository.clone(), self.file.clone(), self.lines.clone());
        let revision = self.asked.clone().unwrap_or_else(|| "HEAD".to_owned());
        let path = self.path.clone();
        let task = cx.background_spawn(async move {
            let mut changes = repository.commit_changes(&commit.hash).await?;
            changes.sort_by(|a, b| {
                crate::changes_comparator::compare_paths(MachinePath::new(&a.path), false, MachinePath::new(&b.path), false, true)
            });
            let remains = |change: &jolt_git::Change| change.status != jolt_git::FileStatus::Deleted;
            let same_file = changes.iter().position(|change| remains(change) && change.path == commit.path);
            let has_name = |change: &jolt_git::Change| remains(change) && change.path.file_name() == commit.path.file_name();
            let index = same_file.or_else(|| changes.iter().position(has_name));
            let bytes = match repository.file_content(&revision, &repository.root().join(&path)).await {
                Ok(bytes) => Some(bytes),
                Err(_) => repository.local_content(&file).await.ok(),
            };
            let text = match bytes.filter(|_| index.is_some()) {
                Some(bytes) => Some(crate::encodings::text_of_revision(&repository, &bytes, &file).await),
                None => None,
            };
            let start = text.and_then(|text| {
                let is_of_commit =
                    |line: usize| lines.get(line).and_then(Option::as_ref).is_some_and(|line| line.commit.hash == commit.hash);
                LineContext::of(&text.lines().collect::<Vec<_>>(), line, is_of_commit)
            });
            let parent = repository.resolve(&format!("{}^", commit.hash)).await;
            let request = |change| ChangeRequest::committed(repository.root(), change, &commit.hash, parent.as_deref());
            Ok::<_, jolt_git::Error>((changes.iter().map(request).collect::<Vec<_>>(), index.unwrap_or(0), start))
        });
        let window = window.window_handle();
        cx.spawn(async move |cx| match task.await {
            Ok((chain, index, start)) if !chain.is_empty() => {
                let show = ShowCommittedChange { chain, index, start: start.map(|context| Start::Context(Arc::new(context))) };
                window.update(cx, |_, window, cx| window.dispatch_action(Box::new(show), cx)).ok();
            }
            Ok(_) => {}
            Err(error) => log::error!("cannot show the commit's changes: {error}"),
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_line_by_its_neighbors() {
        let lines = ["fn a() {", "}", "", "fn b() {", "}", ""];
        let own = [true, true, true, false, true, true];
        let context = |line| LineContext::of(&lines, line, |line| own[line]);
        let texts = |context: &LineContext| (context.before.join("|"), context.text.clone());
        assert_eq!(texts(&context(4).unwrap()), ("fn a() {|}".to_owned(), "}".to_owned()));
        // A blank line stands for one near it of its commit: below first, then above.
        assert_eq!(texts(&context(2).unwrap()), ("fn a() {|}".to_owned(), "}".to_owned()));
        assert_eq!(texts(&context(5).unwrap()), ("fn a() {|}".to_owned(), "}".to_owned()));
        assert_eq!(context(6), None);

        let numbered = |lines: &[&str]| lines.iter().map(|line| line.to_string()).enumerate().collect::<Vec<_>>().into_iter();
        let context = context(4).unwrap();
        assert_eq!(context.find(numbered(&lines)), Some(4));
        assert_eq!(context.find(numbered(&["fn a() {", "  }  ", "}"])), Some(2));
        assert_eq!(context.find(numbered(&["fn a() {", "}"])), None);
        assert_eq!(context.find(numbered(&[])), None);
    }

    #[test]
    fn detecting_movements_across_files_includes_those_within() {
        let after = |movements, id: &str| {
            let options = jolt_git::BlameOptions { movements, ..Default::default() };
            blame_options(options).into_iter().find(|option| option.0 == id).unwrap().3.movements
        };
        use DetectMovements::*;
        assert_eq!([None, Inner, Outer].map(|now| after(now, "Annotations.MovementsWithinFile")), [Inner, None, None]);
        assert_eq!([None, Inner, Outer].map(|now| after(now, "Annotations.MovementsAcrossFiles")), [Outer, Outer, Inner]);
    }
}
