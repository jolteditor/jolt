// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/formove/PatchApplier.java
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/formove/PathsVerifier.kt
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/apply/ApplyTextFilePatch.java
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/apply/ApplyBinaryFilePatch.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/history/actions/GetVersionAction.java

//! Changes files as a patch or a revision has them, all as one step to undo.

use std::fs;
use std::sync::Arc;

use jolt_diff::patch::PatchHunk;
use jolt_diff::patch_applier::{self, ApplyStatus};
use jolt_editor::document::{self, Opened};

use super::commands::{Contents, FileStep, TextChange};
use super::files::{SaveOutcome, Stored};
use super::*;
use crate::create_patch::is_executable;
use crate::main_menu::message;

const VCS: &str = "messages.VcsBundle";
/// The most that is kept of what a file had, to undo a change of it.
const MOST_KEPT: usize = 20 << 20;

/// What becomes of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FilePatch {
    /// Where it is, unless it is a new one.
    pub before: Option<PathBuf>,
    /// Where it is to be, unless it is to go.
    pub after: Option<PathBuf>,
    pub change: ContentChange,
    /// Whether it can be run then, where that is to change.
    pub executable: Option<bool>,
}

impl FilePatch {
    /// The one that it is known by (`chooseNotNull(getAfterName(), getBeforeName())`).
    pub fn path(&self) -> &Path {
        self.after.as_deref().or(self.before.as_deref()).unwrap_or(Path::new(""))
    }

    /// Whether the file only goes, moves or gets another name (`changesContentOrMode`).
    pub fn leaves_content(&self) -> bool {
        self.after.is_none() || self.executable.is_none() && matches!(&self.change, ContentChange::Lines { versions: None, .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ContentChange {
    /// Changed lines of a text, which may have changed itself since, and what the file has before and after. A file that still has
    /// the first gets the second as it is, with its line separators and encoding. Without either, everything stays.
    Lines { hunks: Vec<PatchHunk>, versions: Option<[Arc<[u8]>; 2]> },
    /// Everything, whatever there is now.
    Whole(Contents),
}

/// How it went.
pub(crate) struct Patched {
    /// The command to take back, if there is anything.
    pub command: Option<u64>,
    /// What was done to files, which version control hasn't been told of.
    pub events: FileEvents,
    /// None without anything to do.
    pub status: Option<ApplyStatus>,
    pub failed: Vec<PathBuf>,
    pub messages: Vec<String>,
}

/// Why a file stays as it is, if there is something to say about it.
type Reason = Option<String>;

/// What is done so far.
#[derive(Default)]
struct Done {
    steps: Vec<FileStep>,
    texts: Vec<(PathBuf, Entity<Editor>, TextChange)>,
    /// Files that were written to, whose documents and editors have to follow.
    written: Vec<PathBuf>,
}

fn message_of(path: &Path) -> impl FnOnce(std::io::Error) -> String {
    move |error| format!("{}: {error}", path.display())
}

impl EditorArea {
    /// `executePatchGroup`'s command, once everything is checked: what can be done is done, and the texts are saved.
    pub(crate) fn apply_patches(&mut self, name: &str, patches: Vec<FilePatch>, window: &mut Window, cx: &mut Context<Self>) -> Patched {
        let had_focus = self.focus_handle.contains_focused(window, cx);
        let (count, mut done) = (patches.len(), Done::default());
        let (mut status, mut failed, mut messages) = (None::<ApplyStatus>, Vec::new(), Vec::new());
        // Those that go first, as another may come to where they were.
        let (gone, others): (Vec<_>, Vec<_>) = patches.into_iter().partition(|patch| patch.after.is_none());
        let mut made = Vec::new();
        for patch in gone.into_iter().chain(others) {
            let path = patch.path().to_owned();
            made.extend(patch.before.is_none().then(|| path.clone()));
            let applied = self.apply_patch(patch, &mut done, window, cx).unwrap_or_else(|reason| {
                messages.extend(reason);
                failed.push(path);
                ApplyStatus::Failure
            });
            status = Some(status.map_or(applied, |status| status.and(applied)));
        }
        let Done { steps, texts, written } = done;
        let (mut events, has_steps) = (FileEvents::of(&steps), !steps.is_empty());
        // A new file is new to version control too where it overwrote another.
        made.retain(|path| !failed.contains(path) && !events.created.contains(path));
        events.created.extend(made);
        let changed: Vec<PathBuf> = texts.iter().map(|(path, ..)| path.clone()).collect();
        // No editor is in use, as this is done from a tool window. Beside a failure it has to be a command to take back here, even for
        // a single text, which being done from elsewhere makes it.
        let used = (!failed.is_empty()).then(|| Stored::Disk(PathBuf::new()));
        // `UndoConfirmationPolicy.DEFAULT`: only for what an undo in a single editor wouldn't show.
        let in_place = |step: &FileStep| matches!(step, FileStep::Write { .. } | FileStep::Executable(..));
        let asks = !steps.iter().all(in_place) || count > 1;
        let texts = texts.into_iter().map(|(path, editor, change)| (Stored::Disk(path), editor, change)).collect();
        let command = self.run_command_in(used, name, asks, steps, texts, cx);
        for path in written {
            if self.entry(&path).is_some() {
                self.replace(&path, window, cx);
            }
        }
        for path in changed {
            if !matches!(self.save_now(&path, window, cx), SaveOutcome::Saved) {
                failed.push(path);
                status = Some(ApplyStatus::Failure);
            }
        }
        if has_steps {
            self.files_changed(FileEvents::default(), had_focus, window, cx);
        }
        Patched { command, events, status, failed, messages }
    }

    fn apply_patch(
        &mut self,
        patch: FilePatch,
        done: &mut Done,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<ApplyStatus, Reason> {
        let FilePatch { before, after, change, executable } = patch;
        let Some(after) = after else {
            if let Some(path) = before {
                self.remove(&path, done, window, cx)?;
            }
            return Ok(ApplyStatus::Success);
        };
        let path = before.unwrap_or_else(|| after.clone());
        // On a disk that ignores case, it may be the file itself.
        let real = |path: &Path| dunce::canonicalize(path).ok();
        if path != after && (after.is_symlink() || after.exists()) && real(&path) != real(&after) {
            // IdeCoreBundle `vfs.target.already.exists.error`.
            return Err(Some(format!("Target \"{}\" already exists", after.display())));
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if path.is_dir() && !path.is_symlink() {
            return Err(Some(message(VCS, "patch.apply.file.type.directory.error", &[&name], cx)));
        }
        let mut status = ApplyStatus::Success;
        let mut text = None;
        let mut contents = None;
        if !matches!(self.save_now(&path, window, cx), SaveOutcome::Saved) {
            return Err(Some(format!("cannot save {}", path.display())));
        }
        match change {
            ContentChange::Lines { versions: None, .. } => {}
            ContentChange::Lines { versions: Some([before, after]), .. } if fs::read(&path).is_ok_and(|now| now[..] == before[..]) => {
                contents = Some(Contents::File(after));
            }
            ContentChange::Lines { hunks, .. } if hunks.is_empty() => {}
            ContentChange::Whole(whole) => contents = Some(whole),
            ContentChange::Lines { hunks, .. } => {
                let Some(editor) = self.document_editor(&path, None, window, cx) else {
                    let is_binary = matches!(document::open(&path), Opened::Binary);
                    return Err(is_binary.then(|| message(VCS, "patch.apply.file.type.binary.error", &[&name], cx)));
                };
                let now = editor.read(cx).text();
                // Where there is no place for a part, IntelliJ has the user merge the texts.
                let applied = patch_applier::apply(&now, &hunks).ok_or(None)?;
                status = applied.status;
                text = (applied.text != now).then_some((editor, applied.text));
            }
        }
        if path != after {
            self.create_folders(&after, &mut done.steps)?;
            self.make_step(FileStep::Rename { old: path, new: after.clone() }, &mut done.steps, cx)?;
        }
        if let Some((editor, text)) = text {
            done.texts.push((after.clone(), editor, Box::new(move |editor, cx| editor.take_text(&text, cx))));
        }
        if let Some(contents) = contents {
            self.write_contents(&after, contents, done, window, cx)?;
        }
        if let Some(executable) = executable.filter(|executable| cfg!(unix) && is_executable(&after) != *executable) {
            self.make_step(FileStep::Executable(after, executable), &mut done.steps, cx)?;
        }
        Ok(status)
    }

    /// Takes a file away, its unsaved text saved first, to come back with an undo.
    fn remove(&mut self, path: &Path, done: &mut Done, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        if !matches!(self.save_document(path, window, cx), SaveOutcome::Saved) {
            return Err(format!("cannot save {}", path.display()));
        }
        done.steps.push(FileStep::make_room(path)?);
        self.close_missing(cx);
        Ok(())
    }

    /// Gives a file these contents, or makes it (`GetVersionAction.write`).
    fn write_contents(
        &mut self,
        path: &Path,
        contents: Contents,
        done: &mut Done,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let is_there = path.is_symlink() || path.exists();
        let after = match contents {
            Contents::File(bytes) if is_there && !path.is_symlink() => bytes,
            // A link has nothing to write to.
            contents => {
                if is_there {
                    self.remove(path, done, window, cx)?;
                }
                self.create_folders(path, &mut done.steps)?;
                return self.make_step(FileStep::Make(path.to_owned(), contents), &mut done.steps, cx);
            }
        };
        if !matches!(self.save_document(path, window, cx), SaveOutcome::Saved) {
            return Err(format!("cannot save {}", path.display()));
        }
        let before = fs::read(path).map_err(message_of(path))?;
        if before[..] == after[..] {
            return Ok(());
        }
        if let (Some(editor), Opened::Text(text)) = (self.cached_editor(path), document::opened(&after, path)) {
            done.texts.push((path.to_owned(), editor, Box::new(move |editor, cx| editor.take_contents(&text, cx))));
        }
        done.written.push(path.to_owned());
        let before = (before.len() <= MOST_KEPT).then(|| Arc::from(before));
        self.make_step(FileStep::Write { path: path.to_owned(), before, after }, &mut done.steps, cx)
    }

    /// Saves a document whose change it hasn't told of yet.
    pub(super) fn save_now(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) -> SaveOutcome {
        if let Some(tab) = self.entry_mut(path) {
            tab.record(None, cx);
        }
        self.save_document(path, window, cx)
    }

    /// Takes back all that applying patches did (`rollbackUnderProgressIfNeeded`).
    pub(crate) fn roll_back_patches(&mut self, command: u64, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        self.take_back(command, window, cx)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::change_diff::{ChangeRequest, Revision};
    use crate::change_patches;
    use crate::change_patches::WantedVersion;
    use crate::log_changes::CommitChanges;

    struct Project {
        root: PathBuf,
        area: gpui::WindowHandle<EditorArea>,
    }

    impl Project {
        fn new(name: &str, cx: &mut gpui::TestAppContext) -> Self {
            let root = std::env::temp_dir().join(format!("jolt-patching-{name}-{}", std::process::id()));
            fs::create_dir_all(&root).unwrap();
            let root = dunce::canonicalize(&root).unwrap();
            crate::dialogs::use_test_trash(std::env::temp_dir().join(format!("jolt-patching-trash-{}", std::process::id())));
            jolt_settings::ProjectProperties::keep_in_memory(&root);
            cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
            let area = cx.add_window(|_, cx| EditorArea::new(root.clone(), cx));
            let project = Self { root, area };
            project.git(&["init", "-q", "-b", "main"]);
            for (key, value) in [("core.autocrlf", "false"), ("core.safecrlf", "false"), ("user.name", "A"), ("user.email", "a@b")] {
                project.git(&["config", key, value]);
            }
            project
        }

        fn git(&self, args: &[&str]) -> String {
            let output = std::process::Command::new("git").current_dir(&self.root).args(args).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        }

        fn write(&self, path: &str, contents: impl AsRef<[u8]>) {
            let path = self.root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }

        fn commit(&self) -> String {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", "a commit"]);
            self.git(&["rev-parse", "HEAD"])
        }

        /// What the files have, and whether they can be run.
        fn files(&self) -> BTreeMap<PathBuf, (Vec<u8>, bool)> {
            fn read(folder: &Path, files: &mut BTreeMap<PathBuf, (Vec<u8>, bool)>) {
                for entry in fs::read_dir(folder).unwrap() {
                    let path = entry.unwrap().path();
                    // Git's maintenance goes on in there after a commit, with files that come and go.
                    if path.ends_with(".git") {
                        continue;
                    }
                    if path.is_dir() && !path.is_symlink() {
                        read(&path, files);
                    } else {
                        let link = fs::read_link(&path).map(|to| to.display().to_string().into_bytes());
                        let is_run = link.is_err() && is_executable(&path);
                        files.insert(path.clone(), (link.unwrap_or_else(|_| fs::read(&path).unwrap()), is_run));
                    }
                }
            }
            let mut files = BTreeMap::new();
            read(&self.root, &mut files);
            files
        }

        fn changes(&self, commit: &str, cx: &mut gpui::TestAppContext) -> Vec<ChangeRequest> {
            let repository = cx.update(|cx| crate::git::Repository::discover(&self.root, cx)).unwrap();
            let parent = self.git(&["rev-parse", &format!("{commit}^")]);
            let changes = cx.foreground_executor().block_on(CommitChanges::read(&repository, commit, &[parent])).unwrap();
            changes.own.iter().map(|change| ChangeRequest::revisions(repository.root(), change)).collect()
        }

        fn patches(&self, commit: &str, reverse: bool, cx: &mut gpui::TestAppContext) -> Vec<FilePatch> {
            let repository = cx.update(|cx| crate::git::Repository::discover(&self.root, cx)).unwrap();
            let changes = self.changes(commit, cx);
            let patches = cx.foreground_executor().block_on(change_patches::of_changes(&repository, changes, reverse, &self.root)).unwrap();
            let checked = change_patches::check(patches, &[&self.root]);
            assert_eq!((checked.failed.len(), checked.overwriting.len(), checked.skipped), (0, 0, 0), "{checked:?}");
            checked.ready
        }

        fn apply(&self, patches: Vec<FilePatch>, cx: &mut gpui::TestAppContext) -> Patched {
            self.area.update(cx, |area, window, cx| area.apply_patches("Apply Patch", patches, window, cx)).unwrap()
        }

        fn repeat(&self, redo: bool, cx: &mut gpui::TestAppContext) {
            self.area.update(cx, |area, window, cx| area.repeat_last(redo, window, cx)).unwrap();
            self.save(cx);
        }

        /// As it is done a little after a change.
        fn save(&self, cx: &mut gpui::TestAppContext) {
            self.area
                .update(cx, |area, window, cx| {
                    for path in area.document_paths() {
                        assert!(matches!(area.save_now(&path, window, cx), SaveOutcome::Saved), "{}", path.display());
                    }
                })
                .unwrap();
        }

        fn text(&self, path: &str, cx: &mut gpui::TestAppContext) -> String {
            let path = self.root.join(path);
            let text = |area: &mut EditorArea, window: &mut Window, cx: &mut Context<EditorArea>| {
                area.document_editor(&path, None, window, cx).expect("a text").read(cx).text()
            };
            self.area.update(cx, text).unwrap().to_string()
        }

        fn open(&self, path: &str, cx: &mut gpui::TestAppContext) {
            let path = self.root.join(path);
            self.area.update(cx, |area, window, cx| area.open_at_path(path, OpenMode::Select, window, cx)).unwrap();
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.root).ok();
        }
    }

    fn lines(numbers: std::ops::RangeInclusive<u32>) -> String {
        numbers.map(|number| format!("line {number}\n")).collect()
    }

    /// Two commits, the second of which changes something of every kind, with what there was after each.
    #[allow(clippy::type_complexity)]
    fn changed(name: &str, cx: &mut gpui::TestAppContext) -> (Project, String, [BTreeMap<PathBuf, (Vec<u8>, bool)>; 2]) {
        let project = Project::new(name, cx);
        project.write("text", lines(1..=30));
        project.write("windows", "one\r\ntwo\r\n");
        project.write("wide", [0xff, 0xfe, b'a', 0, b'\n', 0]);
        project.write("picture", [0xff, 0xfe, 0, 0, 1]);
        project.write("becomes text", [0, 1, 0, 2]);
        project.write("old", lines(1..=20));
        project.write("moved only", lines(40..=60));
        project.write("run", "echo\n");
        project.write("gone", "gone\n");
        project.commit();
        let before = project.files();
        project.write("text", lines(1..=30).replace("line 12\n", "line twelve\n"));
        project.write("windows", "one\r\n2\r\n");
        project.write("wide", [0xff, 0xfe, b'b', 0, b'\n', 0]);
        project.write("picture", [0xff, 0xfe, 0, 0, 2]);
        project.write("becomes text", "a text now\n");
        fs::remove_file(project.root.join("old")).unwrap();
        project.write("in/a/new", lines(1..=21));
        fs::rename(project.root.join("moved only"), project.root.join("in/moved")).unwrap();
        fs::remove_file(project.root.join("gone")).unwrap();
        project.write("made/of/bytes", [0, 159, 146, 150]);
        project.write("made/text", "\u{feff}made\r\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(project.root.join("run"), fs::Permissions::from_mode(0o755)).unwrap();
            std::os::unix::fs::symlink("text", project.root.join("made/link")).unwrap();
        }
        let commit = project.commit();
        let after = project.files();
        (project, commit, [before, after])
    }

    #[gpui::test]
    fn every_kind_of_change_is_reverted_and_made_again(cx: &mut gpui::TestAppContext) {
        let (project, commit, [before, after]) = changed("kinds", cx);
        // Some have an editor.
        for path in ["windows", "text", "in/a/new"] {
            project.open(path, cx);
        }
        let reverted = project.apply(project.patches(&commit, true, cx), cx);
        assert_eq!((reverted.status, reverted.failed, reverted.messages), (Some(ApplyStatus::Success), vec![], vec![]));
        assert_eq!(project.files(), before);
        assert_eq!((project.text("windows", cx), project.text("text", cx)), ("one\ntwo\n".to_owned(), lines(1..=30)));
        assert_eq!(project.git(&["status", "--porcelain", "--no-renames", "gone", "in", "old"]).lines().count(), 4);

        project.repeat(false, cx);
        assert_eq!(project.files(), after);
        assert_eq!(project.text("windows", cx), "one\n2\n");
        project.repeat(true, cx);
        assert_eq!(project.files(), before);

        let applied = project.apply(project.patches(&commit, false, cx), cx);
        assert_eq!(applied.status, Some(ApplyStatus::Success));
        assert_eq!(project.files(), after);
        assert_eq!(project.git(&["status", "--porcelain"]), "");
    }

    #[gpui::test]
    fn what_changed_since_stays(cx: &mut gpui::TestAppContext) {
        let (project, commit, _) = changed("since", cx);
        let mine = lines(1..=30).replace("line 12\n", "line twelve\n").replace("line 1\n", "mine\nline 1\n");
        project.write("text", mine.replace('\n', "\r\n"));
        project.write("in/a/new", format!("mine\n{}", lines(1..=21)));
        let applied = project.apply(project.patches(&commit, true, cx), cx);
        assert_eq!(applied.status, Some(ApplyStatus::Success));
        let expected = lines(1..=30).replace("line 1\n", "mine\nline 1\n").replace('\n', "\r\n");
        assert_eq!(String::from_utf8(fs::read(project.root.join("text")).unwrap()).unwrap(), expected);
        assert_eq!(fs::read_to_string(project.root.join("old")).unwrap(), format!("mine\n{}", lines(1..=20)));
    }

    #[gpui::test]
    fn what_was_done_beside_a_failure_can_be_taken_back(cx: &mut gpui::TestAppContext) {
        let (project, commit, _) = changed("failure", cx);
        project.write("text", "nothing of it\n");
        project.open("text", cx);
        let files = project.files();
        let applied = project.apply(project.patches(&commit, true, cx), cx);
        assert_eq!((applied.status, applied.failed), (Some(ApplyStatus::Failure), vec![project.root.join("text")]));
        assert_ne!(project.files(), files);
        assert_eq!(project.text("text", cx), "nothing of it\n");
        let command = applied.command.expect("a command");
        project.area.update(cx, |area, window, cx| area.roll_back_patches(command, window, cx)).unwrap().unwrap();
        assert_eq!(project.files(), files);
        assert!(project.area.update(cx, |area, window, cx| area.roll_back_patches(command, window, cx)).unwrap().is_err());

        // It alone: nothing was done.
        let patches = project.patches(&commit, true, cx).into_iter().filter(|patch| patch.path() == project.root.join("text")).collect();
        let applied = project.apply(patches, cx);
        assert_eq!((applied.status, applied.command), (Some(ApplyStatus::Failure), None));
        assert_eq!(project.files(), files);
    }

    #[gpui::test]
    fn files_are_as_a_commit_has_them(cx: &mut gpui::TestAppContext) {
        let (project, commit, [before, _]) = changed("versions", cx);
        let repository = cx.update(|cx| crate::git::Repository::discover(&project.root, cx)).unwrap();
        let at = |path: &str| project.root.join(path);
        let old = |path: &str| Some((Revision::Commit(format!("{commit}^")), at(path)));
        project.open("windows", cx);
        project.write("text", "other\n");
        // One that has moved since keeps its place, one that is there no more comes back, and one without a version goes.
        let files = [
            (at("windows"), old("windows")),
            (at("text"), old("text")),
            (at("in/a/new"), old("old")),
            (at("gone"), old("gone")),
            (at("made/text"), None),
            (at("never"), None),
        ];
        let files = files.map(|(path, version)| WantedVersion::in_place(path, version));
        let patches = crate::test_support::wait(change_patches::of_versions(&repository, &files, &project.root), cx).unwrap();
        assert_eq!(patches.len(), 5);
        let files = project.files();
        let done = project.apply(patches, cx);
        assert_eq!((done.status, done.failed.len()), (Some(ApplyStatus::Success), 0));
        let now = project.files();
        for (path, was) in [("windows", "windows"), ("text", "text"), ("in/a/new", "old"), ("gone", "gone")] {
            assert_eq!(now[&at(path)], before[&at(was)], "{path}");
        }
        assert!(!at("made/text").exists() && !at("never").exists());
        assert_eq!((done.events.created, done.events.deleted), (vec![at("gone")], vec![at("made/text")]));
        assert_eq!(project.text("windows", cx), "one\ntwo\n");
        project.repeat(false, cx);
        assert_eq!(project.files(), files);
    }

    #[gpui::test]
    fn a_file_goes_back_to_where_a_commit_has_it(cx: &mut gpui::TestAppContext) {
        let (project, commit, [before, _]) = changed("moved-back", cx);
        let repository = cx.update(|cx| crate::git::Repository::discover(&project.root, cx)).unwrap();
        let at = |path: &str| project.root.join(path);
        let version = Some((Revision::Commit(format!("{commit}^")), at("old")));
        let wanted = [WantedVersion { path: at("in/a/new"), version, moves_back: true }];
        let files = project.files();
        let patches = crate::test_support::wait(change_patches::of_versions(&repository, &wanted, &project.root), cx).unwrap();
        let done = project.apply(patches.clone(), cx);
        assert_eq!((done.status, done.messages), (Some(ApplyStatus::Success), Vec::new()));
        assert_eq!(project.files()[&at("old")], before[&at("old")]);
        assert!(!at("in/a/new").exists());
        project.repeat(false, cx);
        assert_eq!(project.files(), files);
        // Another file that is there now stays.
        project.write("old", "mine\n");
        let files = project.files();
        for is_there in [true, false] {
            if !is_there {
                std::fs::remove_file(at("in/a/new")).unwrap();
            }
            let patches = crate::test_support::wait(change_patches::of_versions(&repository, &wanted, &project.root), cx).unwrap();
            let done = project.apply(patches, cx);
            assert_eq!((done.status, done.command), (Some(ApplyStatus::Failure), None));
            assert_eq!(done.messages, [format!("Target \"{}\" already exists", at("old").display())]);
            assert_eq!(project.files()[&at("old")], files[&at("old")]);
        }
    }
}
