// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/formove/PatchApplier.java
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/formove/PathsVerifier.kt
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/apply/ApplyTextFilePatch.java
// - platform/vcs-impl/src/com/intellij/openapi/diff/impl/patch/apply/ApplyBinaryFilePatch.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/history/actions/GetVersionAction.java

//! Changes files as a patch or a revision has them, all as one step to undo.

use std::sync::Arc;

use jolt_diff::patch::PatchHunk;
use jolt_diff::patch_applier::{self, ApplyStatus};
use jolt_editor::document::{self, Opened};
use jolt_protocol::{ContentHash, FileAction, FileContents, IfFileExists};

use super::commands::TextChange;
use super::disk::{Known, Now, Read};
use super::file_steps::{Done, FileStep, Kinds, Operation};
use super::files::Stored;
use super::*;
use crate::main_menu::message;
use crate::workers;

const VCS: &str = "messages.VcsBundle";

/// What becomes of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FilePatch {
    /// Where it is, unless it is a new one.
    pub before: Option<MachinePathBuf>,
    /// Where it is to be, unless it is to go.
    pub after: Option<MachinePathBuf>,
    pub change: ContentChange,
    /// Whether it can be run then, where that is to change.
    pub executable: Option<bool>,
}

impl FilePatch {
    /// The one that it is known by (`chooseNotNull(getAfterName(), getBeforeName())`).
    pub fn path(&self) -> &MachinePath {
        self.after.as_deref().or(self.before.as_deref()).unwrap_or(MachinePath::new(""))
    }

    /// Where the file is now, or is to be if there is none.
    fn source(&self) -> &MachinePath {
        self.before.as_deref().unwrap_or(self.path())
    }

    /// Whether the file only goes, moves or gets another name (`changesContentOrMode`).
    pub fn leaves_content(&self) -> bool {
        self.after.is_none() || self.executable.is_none() && matches!(&self.change, ContentChange::Lines { versions: None, .. })
    }

    /// Whether the change depends on what the file has now.
    fn has_lines(&self) -> bool {
        self.after.is_some() && matches!(&self.change, ContentChange::Lines { versions: Some(_), .. })
            || self.after.is_some() && matches!(&self.change, ContentChange::Lines { hunks, .. } if !hunks.is_empty())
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

/// What a file or link has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Contents {
    File(Arc<[u8]>),
    /// Where it leads.
    Link(MachinePathBuf),
}

/// How it went.
pub(crate) struct Patched {
    /// The command to take back, if there is anything.
    pub command: Option<u64>,
    /// What was done to files, which version control hasn't been told of.
    pub events: FileEvents,
    /// None without anything to do.
    pub status: Option<ApplyStatus>,
    pub failed: Vec<MachinePathBuf>,
    pub messages: Vec<String>,
}

/// Why a file stays as it is, if there is something to say about it.
type Reason = Option<String>;

/// What is to be done for a patch.
#[derive(Default)]
struct Plan {
    actions: Vec<FileAction>,
    /// The new text of a document.
    text: Option<(Entity<Editor>, String)>,
    /// What the file gets otherwise.
    contents: Option<Arc<[u8]>>,
}

/// A file as it is before anything is done.
struct Found {
    is_folder: bool,
    /// Whether it has what the patch has as the first of its versions.
    is_before: bool,
    read: Option<Read>,
}

fn cannot_save(path: &MachinePath) -> String {
    format!("cannot save {}", path.display())
}

impl EditorArea {
    /// `executePatchGroup`'s command, once everything is checked: what can be done is done, and the texts are saved. `then` hears how
    /// it went.
    pub(crate) fn apply_patches(
        &mut self,
        name: &str,
        patches: Vec<FilePatch>,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Patched, &mut Window, &mut Context<Self>) + 'static,
    ) {
        // Those that go first, as another may come to where they were.
        let (gone, others): (Vec<_>, Vec<_>) = patches.into_iter().partition(|patch| patch.after.is_none());
        let patches: Vec<_> = gone.into_iter().chain(others).collect();
        let name = name.to_owned();
        let sources = patches.iter().map(|patch| patch.source().to_owned()).collect();
        self.save_changed(sources, window, cx, move |this, unsaved, window, cx| {
            let sources: Vec<_> = patches.iter().map(|patch| patch.source().to_owned()).collect();
            let known = |patch: &FilePatch| {
                let hash = match &patch.change {
                    ContentChange::Lines { versions: Some([before, _]), .. } => Some(ContentHash::of(before)),
                    _ => None,
                };
                Known { path: patch.source().to_owned(), stamp: None, hash }
            };
            let to_read = patches.iter().filter(|patch| patch.has_lines()).map(known).collect();
            let (kinds, read) = (Kinds::read(&this.root, sources.into_iter().collect(), cx), this.read_unlike(to_read, cx));
            let found = Box::pin(futures::future::join(kinds, read));
            this.go_on(found, window, cx, move |this, (kinds, read), window, cx| {
                let mut read = read.into_iter();
                let mut actions = Vec::new();
                let mut plans = Vec::new();
                for (index, patch) in patches.iter().enumerate() {
                    let path = patch.source();
                    let mut found = Found { is_folder: kinds.is_folder(path) && !kinds.is_link(path), is_before: false, read: None };
                    match patch.has_lines().then(|| read.next()).flatten() {
                        Some(Now::Touched(_)) => found.is_before = true,
                        Some(Now::Other(now)) => found.read = Some(now),
                        Some(Now::Same) | None => {}
                    }
                    let mut plan = match unsaved.contains(&path.to_owned()) {
                        true => Err(Some(cannot_save(path))),
                        false => this.plan_patch(patch, found, window, cx),
                    };
                    if let Ok((plan, _)) = &mut plan {
                        actions.extend(plan.actions.drain(..).map(|action| (index as u32, action)));
                    }
                    plans.push(plan);
                }
                let groups: Vec<_> = actions.iter().map(|(group, _)| *group as usize).collect();
                this.change_files(actions, false, window, cx, move |this, command, done, window, cx| {
                    this.patch_texts(name, patches, plans, (command, groups, done), window, cx, then);
                });
            });
        });
    }

    /// What is to be done for a patch, and how much of it, if it can be done.
    fn plan_patch(
        &mut self,
        patch: &FilePatch,
        found: Found,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(Plan, ApplyStatus), Reason> {
        let mut plan = Plan::default();
        let Some(after) = &patch.after else {
            plan.actions.extend(patch.before.as_deref().map(|path| FileAction::Remove(workers::folder(path))));
            return Ok((plan, ApplyStatus::Success));
        };
        let path = patch.source();
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if found.is_folder {
            return Err(Some(message(VCS, "patch.apply.file.type.directory.error", &[&name], cx)));
        }
        let mut status = ApplyStatus::Success;
        let mut contents = None;
        match &patch.change {
            ContentChange::Lines { versions: None, hunks } if hunks.is_empty() => {}
            ContentChange::Lines { versions: Some([_, after]), .. } if found.is_before => contents = Some(Contents::File(after.clone())),
            ContentChange::Lines { hunks, .. } if hunks.is_empty() => {}
            ContentChange::Whole(whole) => contents = Some(whole.clone()),
            ContentChange::Lines { hunks, .. } => {
                let is_binary = matches!(&found.read, Some(Read { opened: Opened::Binary | Opened::Image(_), .. }));
                let Some(editor) = found.read.and_then(|read| self.document_editor(path, read, window, cx)) else {
                    return Err(is_binary.then(|| message(VCS, "patch.apply.file.type.binary.error", &[&name], cx)));
                };
                let now = editor.read(cx).text();
                // Where there is no place for a part, IntelliJ has the user merge the texts.
                let applied = patch_applier::apply(&now, hunks).ok_or(None)?;
                status = applied.status;
                plan.text = (applied.text != now).then_some((editor, applied.text));
            }
        }
        if path != after {
            let (old, new) = (workers::folder(path), workers::folder(after));
            plan.actions.push(FileAction::Rename { old, new, if_exists: IfFileExists::Fail });
        }
        if let Some(contents) = contents {
            let contents = match contents {
                Contents::File(bytes) => {
                    plan.contents = Some(bytes.clone());
                    FileContents::File(bytes.to_vec())
                }
                Contents::Link(target) => FileContents::Link(target.to_string_lossy().into_owned()),
            };
            plan.actions.push(FileAction::Write { path: workers::folder(after), contents });
        }
        if let Some(is_executable) = patch.executable {
            plan.actions.push(FileAction::SetExecutable { path: workers::folder(after), is_executable });
        }
        Ok((plan, status))
    }

    /// Changes the texts, once the files are as they are to be, and tells how everything went.
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    fn patch_texts(
        &mut self,
        name: String,
        patches: Vec<FilePatch>,
        plans: Vec<Result<(Plan, ApplyStatus), Reason>>,
        (on_worker, groups, done): (Option<u64>, Vec<usize>, Vec<Operation>),
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Patched, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let had_focus = self.focus_handle.contains_focused(window, cx);
        let count = patches.len();
        let (mut status, mut failed, mut messages) = (None::<ApplyStatus>, Vec::new(), Vec::new());
        let (mut made, mut steps, mut written) = (Vec::new(), Vec::new(), Vec::new());
        let mut texts: Vec<(Stored, Entity<Editor>, TextChange)> = Vec::new();
        let mut done = groups.into_iter().zip(done).peekable();
        for (index, (patch, plan)) in patches.iter().zip(plans).enumerate() {
            let path = patch.path().to_owned();
            made.extend(patch.before.is_none().then(|| path.clone()));
            let mut plan = plan;
            while let Some((_, (own, error))) = done.next_if(|(group, _)| *group == index) {
                let contents = plan.as_ref().ok().and_then(|(plan, _)| plan.contents.clone());
                for step in &own {
                    let FileStep::Write { path, .. } = step else { continue };
                    let text = contents.as_ref().map(|contents| document::opened(contents, path));
                    if let (Some(editor), Some(Opened::Text(text))) = (self.cached_editor(path), text) {
                        let change: TextChange = Box::new(move |editor, cx| editor.take_contents(&text, cx));
                        texts.push((Stored::Disk(path.clone()), editor, change));
                    }
                    written.push(path.clone());
                }
                steps.extend(own);
                if let Some(error) = error {
                    plan = Err(Some(error));
                }
            }
            let applied = plan.map(|(plan, status)| {
                if let Some((editor, text)) = plan.text {
                    texts.push((Stored::Disk(path.clone()), editor, Box::new(move |editor, cx| editor.take_text(&text, cx))));
                }
                status
            });
            let applied = applied.unwrap_or_else(|reason| {
                messages.extend(reason);
                failed.push(path);
                ApplyStatus::Failure
            });
            status = Some(status.map_or(applied, |status| status.and(applied)));
        }
        let (mut events, has_steps) = (FileEvents::of(&steps), !steps.is_empty());
        // A new file is new to version control too where it overwrote another.
        made.retain(|path| !failed.contains(path) && !events.created.contains(path));
        events.created.extend(made);
        let changed: Vec<MachinePathBuf> = texts.iter().map(|(file, ..)| file.path().to_owned()).collect();
        // No editor is in use, as this is done from a tool window. Beside a failure it has to be a command to take back here, even for
        // a single text, which being done from elsewhere makes it.
        let used = (!failed.is_empty()).then(|| Stored::Disk(MachinePathBuf::new()));
        // `UndoConfirmationPolicy.DEFAULT`: only for what an undo in a single editor wouldn't show.
        let in_place = |step: &FileStep| matches!(step, FileStep::Write { .. } | FileStep::Executable);
        let asks = !steps.iter().all(in_place) || count > 1;
        let command = self.run_command_in(used, &name, asks, Done { command: on_worker, steps }, texts, cx);
        for path in written {
            if self.entry(&path).is_some() {
                self.replace(&path, window, cx);
            }
        }
        self.save_changed(changed, window, cx, move |this, unsaved, window, cx| {
            if !unsaved.is_empty() {
                failed.extend(unsaved);
                status = Some(ApplyStatus::Failure);
            }
            if has_steps {
                this.files_changed(FileEvents::default(), had_focus, window, cx);
            }
            then(this, Patched { command, events, status, failed: failed.into_iter().collect(), messages }, window, cx);
        });
    }

    /// Takes back all that applying patches did (`rollbackUnderProgressIfNeeded`). `then` hears whether that was possible.
    pub(crate) fn roll_back_patches(
        &mut self,
        command: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Result<(), String>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.take_back(command, window, cx, then);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;

    use super::*;
    use crate::change_diff::{ChangeRequest, Revision};
    use crate::change_patches;
    use crate::change_patches::WantedVersion;
    use crate::log_changes::CommitChanges;

    struct Project {
        root: MachinePathBuf,
        area: gpui::WindowHandle<EditorArea>,
    }

    impl Project {
        fn new(name: &str, cx: &mut gpui::TestAppContext) -> Self {
            let root = std::env::temp_dir().join(format!("jolt-patching-{name}-{}", std::process::id()));
            fs::create_dir_all(&root).unwrap();
            let root = dunce::canonicalize(&root).unwrap();
            jolt_worker::use_test_trash(std::env::temp_dir().join(format!("jolt-patching-trash-{}", std::process::id())));
            jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(&root));
            cx.update(|cx| jolt_ui::init("Islands Dark", cx).expect("the theme"));
            let area = cx.add_window(|_, cx| EditorArea::new(root.clone().into(), cx));
            let project = Self { root: root.into(), area };
            project.git(&["init", "-q", "-b", "main"]);
            for (key, value) in [("core.autocrlf", "false"), ("core.safecrlf", "false"), ("user.name", "A"), ("user.email", "a@b")] {
                project.git(&["config", key, value]);
            }
            project
        }

        fn git(&self, args: &[&str]) -> String {
            let output = std::process::Command::new("git").current_dir(&self.root.as_local().unwrap()).args(args).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8_lossy(&output.stdout).trim().to_owned()
        }

        fn write(&self, path: &str, contents: impl AsRef<[u8]>) {
            let path = self.root.join(path);
            fs::create_dir_all(path.parent().unwrap().as_local().unwrap()).unwrap();
            fs::write(path.as_local().unwrap(), contents).unwrap();
        }

        fn commit(&self) -> String {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "-m", "a commit"]);
            self.git(&["rev-parse", "HEAD"])
        }

        /// What the files have, and whether they can be run.
        fn files(&self) -> BTreeMap<MachinePathBuf, (Vec<u8>, bool)> {
            fn read(folder: &MachinePath, files: &mut BTreeMap<MachinePathBuf, (Vec<u8>, bool)>) {
                for entry in fs::read_dir(folder.as_local().unwrap()).unwrap() {
                    let path = entry.unwrap().path();
                    // Git's maintenance goes on in there after a commit, with files that come and go.
                    if path.ends_with(".git") {
                        continue;
                    }
                    if path.is_dir() && !path.is_symlink() {
                        read(MachinePath::new(&path), files);
                    } else {
                        let link = fs::read_link(&path).map(|to| to.display().to_string().into_bytes());
                        let is_run = link.is_err() && is_executable(MachinePath::new(&path));
                        files.insert(path.clone().into(), (link.unwrap_or_else(|_| fs::read(&path).unwrap()), is_run));
                    }
                }
            }
            #[cfg(unix)]
            fn is_executable(path: &MachinePath) -> bool {
                use std::os::unix::fs::PermissionsExt;
                fs::metadata(path.as_local().unwrap()).unwrap().permissions().mode() & 0o111 != 0
            }
            #[cfg(not(unix))]
            fn is_executable(_: &MachinePath) -> bool {
                false
            }
            let mut files = BTreeMap::new();
            read(&self.root, &mut files);
            files
        }

        fn changes(&self, commit: &str, cx: &mut gpui::TestAppContext) -> Vec<ChangeRequest> {
            let repository = cx.update(|cx| crate::git::Repository::in_folder(&self.root, cx));
            let parent = self.git(&["rev-parse", &format!("{commit}^")]);
            let changes = cx.foreground_executor().block_on(CommitChanges::read(&repository, commit, &[parent])).unwrap();
            changes.own.iter().map(|change| ChangeRequest::revisions(repository.root(), change)).collect()
        }

        fn patches(&self, commit: &str, reverse: bool, cx: &mut gpui::TestAppContext) -> Vec<FilePatch> {
            let repository = cx.update(|cx| crate::git::Repository::in_folder(&self.root, cx));
            let changes = self.changes(commit, cx);
            let patches = cx.foreground_executor().block_on(change_patches::of_changes(&repository, changes, reverse, &self.root)).unwrap();
            let worker = cx.update(|cx| crate::workers::of_project(&self.root, cx));
            let checked = cx.foreground_executor().block_on(change_patches::check(patches, &[&self.root], &worker));
            assert_eq!((checked.failed.len(), checked.overwriting.len(), checked.skipped), (0, 0, 0), "{checked:?}");
            checked.ready
        }

        fn apply(&self, patches: Vec<FilePatch>, cx: &mut gpui::TestAppContext) -> Patched {
            let (done, patched) = futures::channel::oneshot::channel();
            let then = |_: &mut EditorArea, patched, _: &mut Window, _: &mut Context<EditorArea>| _ = done.send(patched);
            self.area.update(cx, |area, window, cx| area.apply_patches("Apply Patch", patches, window, cx, then)).unwrap();
            crate::test_support::told(patched, cx)
        }

        fn repeat(&self, redo: bool, cx: &mut gpui::TestAppContext) {
            self.area.update(cx, |area, window, cx| area.repeat_last(redo, window, cx)).unwrap();
            cx.run_until_parked();
            self.save(cx);
        }

        /// As it is done a little after a change.
        fn save(&self, cx: &mut gpui::TestAppContext) {
            self.area
                .update(cx, |area, window, cx| {
                    let paths = area.document_paths();
                    area.save_changed(paths, window, cx, |_, unsaved, _, _| assert_eq!(unsaved, Vec::<MachinePathBuf>::new()));
                })
                .unwrap();
            cx.run_until_parked();
        }

        fn text(&self, path: &str, cx: &mut gpui::TestAppContext) -> String {
            let path = self.root.join(path);
            let (done, text) = futures::channel::oneshot::channel();
            let then = |_: &mut EditorArea, editor: Option<Entity<Editor>>, _: &mut Window, cx: &mut Context<EditorArea>| {
                _ = done.send(editor.expect("a text").read(cx).text());
            };
            self.area.update(cx, |area, window, cx| area.with_document(&path, window, cx, then)).unwrap();
            crate::test_support::told(text, cx)
        }

        fn open(&self, path: &str, cx: &mut gpui::TestAppContext) {
            let path = self.root.join(path);
            self.area.update(cx, |area, window, cx| area.open_at_path(path, OpenMode::Select, window, cx)).unwrap();
            cx.run_until_parked();
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.root.as_local().unwrap()).ok();
        }
    }

    fn lines(numbers: std::ops::RangeInclusive<u32>) -> String {
        numbers.map(|number| format!("line {number}\n")).collect()
    }

    /// Two commits, the second of which changes something of every kind, with what there was after each.
    #[allow(clippy::type_complexity)]
    fn changed(name: &str, cx: &mut gpui::TestAppContext) -> (Project, String, [BTreeMap<MachinePathBuf, (Vec<u8>, bool)>; 2]) {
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
        fs::remove_file(project.root.join("old").as_local().unwrap()).unwrap();
        project.write("in/a/new", lines(1..=21));
        fs::rename(project.root.join("moved only").as_local().unwrap(), project.root.join("in/moved").as_local().unwrap()).unwrap();
        fs::remove_file(project.root.join("gone").as_local().unwrap()).unwrap();
        project.write("made/of/bytes", [0, 159, 146, 150]);
        project.write("made/text", "\u{feff}made\r\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(project.root.join("run").as_local().unwrap(), fs::Permissions::from_mode(0o755)).unwrap();
            std::os::unix::fs::symlink("text", project.root.join("made/link").as_local().unwrap()).unwrap();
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
        assert_eq!(String::from_utf8(fs::read(project.root.join("text").as_local().unwrap()).unwrap()).unwrap(), expected);
        assert_eq!(fs::read_to_string(project.root.join("old").as_local().unwrap()).unwrap(), format!("mine\n{}", lines(1..=20)));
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
        let roll_back = |cx: &mut gpui::TestAppContext| {
            let (done, result) = futures::channel::oneshot::channel();
            let then = |_: &mut EditorArea, result, _: &mut Window, _: &mut Context<EditorArea>| _ = done.send(result);
            project.area.update(cx, |area, window, cx| area.roll_back_patches(command, window, cx, then)).unwrap();
            crate::test_support::told(result, cx)
        };
        assert_eq!(roll_back(cx), Ok(()));
        assert_eq!(project.files(), files);
        assert!(roll_back(cx).is_err());

        // It alone: nothing was done.
        let patches = project.patches(&commit, true, cx).into_iter().filter(|patch| patch.path() == project.root.join("text")).collect();
        let applied = project.apply(patches, cx);
        assert_eq!((applied.status, applied.command), (Some(ApplyStatus::Failure), None));
        assert_eq!(project.files(), files);
    }

    #[gpui::test]
    fn files_are_as_a_commit_has_them(cx: &mut gpui::TestAppContext) {
        let (project, commit, [before, _]) = changed("versions", cx);
        let repository = cx.update(|cx| crate::git::Repository::in_folder(&project.root, cx));
        let worker = cx.update(|cx| crate::workers::of_project(&project.root, cx));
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
        let patches = crate::test_support::wait(change_patches::of_versions(&repository, &files, &project.root, &worker), cx).unwrap();
        assert_eq!(patches.len(), 5);
        let files = project.files();
        let done = project.apply(patches, cx);
        assert_eq!((done.status, done.failed.len()), (Some(ApplyStatus::Success), 0));
        let now = project.files();
        for (path, was) in [("windows", "windows"), ("text", "text"), ("in/a/new", "old"), ("gone", "gone")] {
            assert_eq!(now[&at(path)], before[&at(was)], "{path}");
        }
        assert!(!at("made/text").as_local().unwrap().exists() && !at("never").as_local().unwrap().exists());
        assert_eq!((done.events.created, done.events.deleted), (vec![at("gone")], vec![at("made/text")]));
        assert_eq!(project.text("windows", cx), "one\ntwo\n");
        project.repeat(false, cx);
        assert_eq!(project.files(), files);
    }

    #[gpui::test]
    fn a_file_goes_back_to_where_a_commit_has_it(cx: &mut gpui::TestAppContext) {
        let (project, commit, [before, _]) = changed("moved-back", cx);
        let repository = cx.update(|cx| crate::git::Repository::in_folder(&project.root, cx));
        let worker = cx.update(|cx| crate::workers::of_project(&project.root, cx));
        let at = |path: &str| project.root.join(path);
        let version = Some((Revision::Commit(format!("{commit}^")), at("old")));
        let wanted = [WantedVersion { path: at("in/a/new"), version, moves_back: true }];
        let files = project.files();
        let patches = crate::test_support::wait(change_patches::of_versions(&repository, &wanted, &project.root, &worker), cx).unwrap();
        let done = project.apply(patches.clone(), cx);
        assert_eq!((done.status, done.messages), (Some(ApplyStatus::Success), Vec::new()));
        assert_eq!(project.files()[&at("old")], before[&at("old")]);
        assert!(!at("in/a/new").as_local().unwrap().exists());
        project.repeat(false, cx);
        assert_eq!(project.files(), files);
        // Another file that is there now stays.
        project.write("old", "mine\n");
        let files = project.files();
        for is_there in [true, false] {
            if !is_there {
                std::fs::remove_file(at("in/a/new").as_local().unwrap()).unwrap();
            }
            let patches = crate::test_support::wait(change_patches::of_versions(&repository, &wanted, &project.root, &worker), cx).unwrap();
            let done = project.apply(patches, cx);
            assert_eq!((done.status, done.command), (Some(ApplyStatus::Failure), None));
            assert_eq!(done.messages, [format!("Target \"{}\" already exists", at("old").display())]);
            assert_eq!(project.files()[&at("old")], files[&at("old")]);
        }
    }
}
