// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/VcsVFSListener.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/ExternallyAddedFilesProcessorImpl.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/impl/AbstractVcsHelperImpl.java (selectFilesToProcess, selectFilePathsToProcess)
// - platform/vcs-api/src/com/intellij/util/ui/VcsConfirmationUtil.kt
// - plugins/git4idea/backend/src/vfs/GitVFSListener.java

//! Tells git of the files that commands here made, deleted and moved, once the user agreed where the settings say to ask.

use futures::channel::oneshot;
use gpui::{AsyncWindowContext, WeakEntity};

use jolt_lsp::{FileChangeType, FileEvent};
use jolt_settings::vcs_configuration::{self, Confirmation, FileQuestion, VcsOption};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper, DoNotAsk};

use super::*;
use crate::changes_tree::browser_size;
use crate::editor_area::FileEvents;
use crate::main_menu::{git_message, message};
use crate::select_files_dialog::SelectFilesDialog;
use crate::stage_tree::Kind;
use jolt_git::Repository;

/// IdeCoreBundle `dialog.options.do.not.ask`.
const DO_NOT_ASK: &str = "Don't ask again";
/// `Project.DIRECTORY_STORE_FOLDER`.
const CONFIGURATION: &str = ".idea";

/// How many paths one git command gets at most (`VcsFileUtil.chunkPaths` goes by their length).
const MOST_PATHS: usize = 500;

/// A file or folder of a repository, by its path from there.
#[derive(Clone)]
struct RepositoryFile {
    repository: Repository,
    path: PathBuf,
}

impl RepositoryFile {
    /// One under the project's version control: of its repository, or of one in the project.
    fn find(project: &Path, own: Option<&Repository>, path: &Path) -> Option<Self> {
        let repository = Repository::discover(path.parent()?)?;
        let is_mapped = path.starts_with(project) || own.is_some_and(|own| own.root() == repository.root());
        let relative = relative_path(path, repository.root())?;
        is_mapped.then_some(Self { repository, path: relative })
    }

    fn full_path(&self) -> PathBuf {
        self.repository.root().join(&self.path)
    }

    /// The tracked files that it is or has in it.
    fn tracked(&self) -> Vec<PathBuf> {
        self.repository.tracked_files(&self.path).unwrap_or_else(|error| {
            log::error!("cannot list what git tracks of {}: {error}", self.path.display());
            Vec::new()
        })
    }
}

/// The path from a repository's folder, whose own path git resolved, where `path` may go through a link to it.
fn relative_path(path: &Path, root: &Path) -> Option<PathBuf> {
    if let Ok(relative) = path.strip_prefix(root) {
        return Some(relative.to_owned());
    }
    let (folder, real) = path.ancestors().skip(1).find_map(|folder| Some((folder, dunce::canonicalize(folder).ok()?)))?;
    real.join(path.strip_prefix(folder).ok()?).strip_prefix(root).ok().map(Path::to_owned)
}

/// `GitUtil.sortFilePathsByGitRoot`.
fn by_repository(files: Vec<RepositoryFile>) -> Vec<(Repository, Vec<PathBuf>)> {
    let mut sorted: Vec<(Repository, Vec<PathBuf>)> = Vec::new();
    for RepositoryFile { repository, path } in files {
        match sorted.iter_mut().find(|(known, _)| known.root() == repository.root()) {
            Some((_, paths)) => paths.push(path),
            None => sorted.push((repository, vec![path])),
        }
    }
    sorted
}

/// Leaves the files that git neither tracks nor ignores (`GitVFSListener.executeAdd`).
fn untracked(files: Vec<RepositoryFile>) -> Vec<RepositoryFile> {
    let left = std::cell::RefCell::new(Vec::new());
    in_each(files, |repository, paths| {
        let untracked = repository.untracked_files(paths)?;
        let kept = paths.iter().filter(|path| untracked.contains(*path));
        left.borrow_mut().extend(kept.map(|path| RepositoryFile { repository: repository.clone(), path: path.clone() }));
        Ok(())
    });
    left.into_inner()
}

/// Has git do something in each repository; what fails is only logged, as IntelliJ's console has it.
fn in_each(files: Vec<RepositoryFile>, run: impl Fn(&Repository, &[PathBuf]) -> jolt_git::Result<()>) {
    for (repository, paths) in by_repository(files) {
        for paths in paths.chunks(MOST_PATHS) {
            run(&repository, paths).unwrap_or_else(|error| log::error!("git in {}: {error}", repository.root().display()));
        }
    }
}

/// What there is to tell git.
#[derive(Default)]
struct Pending {
    added: Vec<RepositoryFile>,
    deleted: Vec<RepositoryFile>,
    /// Tracked files, from where to where.
    moved: Vec<(RepositoryFile, RepositoryFile)>,
    /// Those of which only the case of the path changed, where that is no other file.
    changed_case: Vec<(RepositoryFile, RepositoryFile)>,
}

impl Pending {
    fn is_empty(&self) -> bool {
        self.added.is_empty() && self.deleted.is_empty() && self.moved.is_empty() && self.changed_case.is_empty()
    }

    /// `StateProcessor.processAfterEvents` and `executePendingTasks`. What git knew of a file before the command its index tells still.
    fn find(project: &Path, events: FileEvents) -> Self {
        let own = Repository::discover(project);
        let find = |path: &Path| RepositoryFile::find(project, own.as_ref(), path);
        let FileEvents { mut created, mut deleted, moved } = events;
        // `doNotDeleteAddedCopiedOrMovedFiles`: they were overwritten.
        deleted.retain(|path| !created.contains(path) && !moved.iter().any(|(_, new)| new == path));
        let mut pending = Self::default();
        for (old, new) in moved {
            let Some(source) = find(&old) else {
                // It came from outside.
                created.extend(new.is_file().then_some(new));
                continue;
            };
            let tracked = source.tracked();
            let Some(target) = find(&new) else {
                pending.deleted.extend((!tracked.is_empty()).then_some(source));
                continue;
            };
            for path in tracked {
                let rest = path.strip_prefix(&source.path).unwrap_or(Path::new("")).to_owned();
                let at = |folder: &Path| if rest.as_os_str().is_empty() { folder.to_owned() } else { folder.join(&rest) };
                let to = RepositoryFile { repository: target.repository.clone(), path: at(&target.path) };
                let from = RepositoryFile { repository: source.repository.clone(), path };
                // `checkMovedAddedSourceBack`: another file is where it was.
                if let Some(index) = created.iter().position(|created| *created == at(&old)) {
                    created.remove(index);
                    pending.added.push(to);
                } else if is_same_file(&from.full_path(), &to.full_path()) {
                    pending.changed_case.push((from, to));
                } else {
                    pending.moved.push((from, to));
                }
            }
        }
        // `ProjectConfigurationFilesProcessorImpl` has a notification for them.
        let configuration = project.join(CONFIGURATION);
        let created = created.iter().filter(|path| !path.starts_with(&configuration));
        pending.added.extend(created.filter_map(|path| find(path)));
        pending.added = untracked(std::mem::take(&mut pending.added));
        pending.deleted.extend(deleted.iter().filter_map(|path| find(path)).filter(|file| !file.tracked().is_empty()));
        pending
    }
}

/// `getSingleFileAddTitle` and the like.
struct QuestionTexts {
    single_title: &'static str,
    single_prompt: &'static str,
    title: &'static str,
    /// CommonBundle `button.add.a`, `button.delete`.
    button: &'static str,
}

fn question_texts(question: FileQuestion) -> QuestionTexts {
    match question {
        FileQuestion::Add => QuestionTexts {
            single_title: "vfs.listener.add.single.title",
            single_prompt: "vfs.listener.add.single.prompt",
            title: "vfs.listener.add.title",
            button: "&Add",
        },
        FileQuestion::Remove => QuestionTexts {
            single_title: "vfs.listener.delete.single.title",
            single_prompt: "vfs.listener.delete.single.prompt",
            title: "vfs.listener.delete.title",
            button: "Delete",
        },
    }
}

/// The folder that all the files are in: the repository's, or the project's when they are in several.
fn common_folder(files: &[RepositoryFile], project: &Path) -> PathBuf {
    let shortest = files.iter().map(|file| file.repository.root()).min_by_key(|root| root.as_os_str().len());
    let has_all = |folder: &&Path| files.iter().all(|file| file.full_path().starts_with(folder));
    shortest.into_iter().chain([project]).find(has_all).unwrap_or(Path::new("/")).to_owned()
}

/// What to do with the files made, deleted and moved, one question after another (`StateProcessor.executePendingTasks`). When it
/// `is_silent`, those made and deleted are told of without a question (`TriggerAdditionOrDeletion.processIt`).
async fn process(this: &WeakEntity<Workbench>, pending: Pending, is_silent: bool, cx: &mut AsyncWindowContext) -> Option<()> {
    let Pending { added, deleted, moved, changed_case } = pending;
    let stages = this.read_with(cx, |_, cx| crate::VcsSettings::get(cx).staging_area).ok()?;
    let added = if is_silent { added } else { choose(this, FileQuestion::Add, added, true, cx).await? };
    let add = move |repository: &Repository, paths: &[PathBuf]| {
        // With the staging area the text is left to be staged (`executeAddingToIndex`).
        if stages && !is_silent { repository.add_as_empty(paths) } else { repository.add(paths) }
    };
    run(this, "add.adding", !added.is_empty(), move || in_each(added, add), cx).await?;
    let deleted = if is_silent { deleted } else { choose(this, FileQuestion::Remove, deleted, false, cx).await? };
    let remove = |repository: &Repository, paths: &[PathBuf]| repository.remove_from_index(paths, true);
    run(this, "remove.removing", !deleted.is_empty(), move || in_each(deleted, remove), cx).await?;

    // `performMoveRename`.
    let (mut old, mut new): (Vec<_>, Vec<_>) = moved.into_iter().unzip();
    if stages {
        new = choose(this, FileQuestion::Add, new, false, cx).await?;
        old = choose(this, FileQuestion::Remove, old, false, cx).await?;
    } else {
        let is_never = |this: &Workbench, question| vcs_configuration::confirmation(&this.root, question) == Confirmation::Never;
        if this.read_with(cx, |this, _| is_never(this, FileQuestion::Add) && is_never(this, FileQuestion::Remove)).ok()? {
            (old, new) = Default::default();
        }
    }
    let is_moved = !old.is_empty() || !new.is_empty() || !changed_case.is_empty();
    let record = move || {
        in_each(new, |repository, paths| repository.add(paths));
        in_each(old, remove);
        for (old, new) in changed_case {
            in_each(vec![old], |repository, old| repository.record_case_change(&old[0], &new.path));
        }
    };
    run(this, "progress.title.moving.files", is_moved, record, cx).await?;
    this.update(cx, |this, cx| this.refresh_vcs(cx)).ok()
}

/// Does `work` in the background if there is any.
async fn run(
    this: &WeakEntity<Workbench>,
    title: &str,
    has_work: bool,
    work: impl FnOnce() + Send + 'static,
    cx: &mut AsyncWindowContext,
) -> Option<()> {
    if has_work {
        this.update(cx, |this, cx| this.run_in_background(git_message(title, cx), String::new(), async move { work() }, cx)).ok()?.await;
    }
    Some(())
}

/// The files that the settings or the user want it done to (`selectFilePathsForOption`). `as_files` tells `VirtualFile`s from `FilePath`s, which
/// look different in the questions.
async fn choose(
    this: &WeakEntity<Workbench>,
    question: FileQuestion,
    files: Vec<RepositoryFile>,
    as_files: bool,
    cx: &mut AsyncWindowContext,
) -> Option<Vec<RepositoryFile>> {
    if files.is_empty() {
        return Some(files);
    }
    let confirmation = this.read_with(cx, |this, cx| {
        let confirmation = vcs_configuration::confirmation(&this.root, question);
        // "For git asking about vcs delete does not make much sense": without the staging area a deleted file is one to commit
        // either way.
        let is_asked = question == FileQuestion::Add || crate::VcsSettings::get(cx).staging_area;
        if confirmation == Confirmation::Ask && !is_asked { Confirmation::Always } else { confirmation }
    });
    match confirmation.ok()? {
        Confirmation::Always => Some(files),
        Confirmation::Never => Some(Vec::new()),
        Confirmation::Ask => {
            let answer = this.update_in(cx, |this, window, cx| this.ask_about(question, files, as_files, window, cx)).ok()?;
            Some(answer.await.unwrap_or_default())
        }
    }
}

impl Workbench {
    /// `VcsVFSListener.commandFinished`.
    pub(super) fn tell_git(&mut self, events: FileEvents, window: &mut Window, cx: &mut Context<Self>) {
        self.tell_git_with(events, false, window, cx).detach();
    }

    /// What a patch did (`TriggerAdditionOrDeletion`): files that it made are added, and those that it deleted taken out, unasked.
    /// The task ends once git knows.
    pub(super) fn tell_git_of_patch(&mut self, events: FileEvents, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        self.refresh_vcs(cx);
        self.tell_git_with(events, true, window, cx)
    }

    fn tell_git_with(&mut self, events: FileEvents, is_silent: bool, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        if events.is_empty() || !self.trusted {
            return Task::ready(());
        }
        // `saveUnsavedVcsIgnoreFiles`.
        self.editors.update(cx, |editors, cx| editors.save_files_named(".gitignore", window, cx));
        let project = self.root.clone();
        let pending = cx.background_spawn(async move { Pending::find(&project, events) });
        cx.spawn_in(window, async move |this, cx| {
            let pending = pending.await;
            if !pending.is_empty() {
                process(&this, pending, is_silent, cx).await;
            }
        })
    }

    /// Adds files that something else made in the project (`ExternallyAddedFilesProcessorImpl`).
    pub(super) fn add_external_files(&mut self, changes: &crate::file_watcher::Changes, cx: &mut Context<Self>) {
        let is_wanted = vcs_configuration::confirmation(&self.root, FileQuestion::Add) == Confirmation::Always
            && vcs_configuration::is_on(&self.root, VcsOption::AddsExternalFiles);
        if !is_wanted || !self.trusted {
            return;
        }
        let (project, configuration) = (self.root.clone(), self.root.join(CONFIGURATION));
        let is_new = |file: &&FileEvent| file.kind == FileChangeType::CREATED && !file.path.starts_with(&configuration);
        let created: Vec<PathBuf> = changes.files.iter().filter(is_new).map(|file| file.path.clone()).collect();
        if created.is_empty() {
            return;
        }
        let stages = crate::VcsSettings::get(cx).staging_area;
        let added = cx.background_spawn(async move {
            let own = Repository::discover(&project);
            let files = created.iter().filter_map(|path| RepositoryFile::find(&project, own.as_ref(), path)).collect();
            let has_added = std::cell::Cell::new(false);
            in_each(files, |repository, paths| {
                let untracked: Vec<PathBuf> = repository.untracked_files(paths)?.into_iter().collect();
                has_added.set(has_added.get() || !untracked.is_empty());
                if stages { repository.add_as_empty(&untracked) } else { repository.add(&untracked) }
            });
            has_added.get()
        });
        cx.spawn(async move |this, cx| {
            if added.await {
                this.update(cx, |this, cx| this.refresh_vcs(cx)).ok();
            }
        })
        .detach();
    }

    /// `selectFilesToProcess`, `selectFilePathsToProcess`: a question about one file, or a list of several to choose from.
    fn ask_about(
        &mut self,
        question: FileQuestion,
        files: Vec<RepositoryFile>,
        as_files: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Vec<RepositoryFile>> {
        let (answer, answered) = oneshot::channel();
        let texts = question_texts(question);
        let project = self.root.clone();
        // `VcsDoNotAskOption`, `MyDoNotAskOption`: a refusal is remembered, too.
        let remember = move |do_not_ask: bool, agreed: bool| {
            if do_not_ask {
                let confirmation = if agreed { Confirmation::Always } else { Confirmation::Never };
                vcs_configuration::set_confirmation(&project, question, confirmation);
            }
        };
        if let [file] = &files[..] {
            let path = file.full_path();
            let shown = if as_files { crate::search_everywhere::user_home_relative(&path) } else { path.display().to_string() };
            let options = AlertOptions {
                title: git_message(texts.single_title, cx).into(),
                message: message("messages.GitBundle", texts.single_prompt, &[&shown], cx).into(),
                options: vec![texts.button.into(), "Cancel".into()],
                default: 0,
                icon: AlertIcon::Question,
                do_not_ask: Some(DO_NOT_ASK.into()),
                help: None,
            };
            let done = move |chosen, do_not_ask, _: &mut App| {
                let agreed = chosen == Some(0);
                remember(do_not_ask, agreed);
                answer.send(if agreed { files } else { Vec::new() }).ok();
            };
            AlertDialog::show_checked(options, window, done, cx);
            return answered;
        }
        let folder = common_folder(&files, &self.root);
        let relative = |file: &RepositoryFile| file.full_path().strip_prefix(&folder).map(Path::to_path_buf).unwrap_or_default();
        // `SelectFilesDialog` shows files by their status, `SelectFilePathsDialog` paths, which have none.
        let kind = if as_files { Kind::Unversioned } else { Kind::Paths };
        let content = cx.new(|cx| SelectFilesDialog::new(kind, files.iter().map(relative).collect(), &folder, &self.root, cx));
        let do_not_ask = DoNotAsk { text: DO_NOT_ASK.into(), checked: Default::default() };
        let options = DialogOptions {
            buttons: vec![DialogButton::new("Cancel"), DialogButton::default(jolt_ui::mnemonic::replace_mnemonic_ampersand(texts.button))],
            focus: Some(content.read(cx).tree_focus(cx)),
            do_not_ask: Some(do_not_ask.clone()),
            ..DialogOptions::new(git_message(texts.title, cx), content.clone(), browser_size(cx))
        };
        let done = move |result, cx: &mut App| {
            let agreed = result == DialogResult::Button(1);
            remember(do_not_ask.checked.get(), agreed);
            let chosen = if agreed { content.read(cx).chosen() } else { Vec::new() };
            let is_chosen = |file: &RepositoryFile| {
                let path = file.full_path();
                chosen.iter().any(|chosen| folder.join(chosen) == path)
            };
            answer.send(files.into_iter().filter(is_chosen).collect()).ok();
        };
        DialogWrapper::open(options, window, done, cx);
        answered
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn finds_what_to_tell_git() {
        let project = std::env::temp_dir().join(format!("jolt-vcs-listener-{}", std::process::id()));
        fs::create_dir_all(project.join("dir")).unwrap();
        fs::create_dir_all(project.join(CONFIGURATION)).unwrap();
        let project = dunce::canonicalize(&project).unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git").current_dir(&project).args(args).output().unwrap();
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
            String::from_utf8_lossy(&output.stdout).into_owned()
        };
        let at = |path: &str| project.join(path);
        let write = |path: &str| fs::write(project.join(path), path).unwrap();
        git(&["init", "-q", "-b", "main"]);
        [".gitignore", "a.txt", "b.txt", "case.txt", "dir/one", "dir/two", "gone.txt"].into_iter().for_each(write);
        fs::write(at(".gitignore"), "*.log").unwrap();
        git(&["add", "-A"]);
        let find = |created: &[&str], deleted: &[&str], moved: &[(&str, &str)]| {
            let all = |paths: &[&str]| paths.iter().map(|path| at(path)).collect();
            let moved = moved.iter().map(|(old, new)| (at(old), at(new))).collect();
            Pending::find(&project, FileEvents { created: all(created), deleted: all(deleted), moved })
        };
        let paths = |files: &[RepositoryFile]| files.iter().map(|file| file.path.to_string_lossy().replace('\\', "/")).collect::<Vec<_>>();
        let pairs = |moved: &[(RepositoryFile, RepositoryFile)]| {
            let (old, new): (Vec<_>, Vec<_>) = moved.iter().cloned().unzip();
            paths(&old).into_iter().zip(paths(&new)).collect::<Vec<_>>()
        };
        let pair = |old: &str, new: &str| (old.to_owned(), new.to_owned());

        // Neither ignored files nor the project's settings, nor what git has already.
        ["new.txt", "new.log", ".idea/new.xml"].into_iter().for_each(write);
        let pending = find(&["new.txt", "new.log", ".idea/new.xml", "a.txt"], &["a.txt", "gone.txt", "never.txt"], &[]);
        assert_eq!(paths(&pending.added), ["new.txt"]);
        assert_eq!(paths(&pending.deleted), ["gone.txt"]);

        // A folder with a file that git doesn't know, and one moved over another.
        write("dir/new");
        fs::rename(at("dir"), at("moved")).unwrap();
        fs::rename(at("a.txt"), at("b.txt")).unwrap();
        let pending = find(&[], &["b.txt"], &[("dir", "moved"), ("a.txt", "b.txt"), ("new.txt", "old.txt")]);
        assert_eq!(pairs(&pending.moved), [pair("dir/one", "moved/one"), pair("dir/two", "moved/two"), pair("a.txt", "b.txt")]);
        assert!(pending.added.is_empty() && pending.deleted.is_empty());

        // Another file is where the moved one was.
        fs::rename(at("b.txt"), at("c.txt")).unwrap();
        write("b.txt");
        let pending = find(&["b.txt"], &[], &[("b.txt", "c.txt")]);
        assert_eq!((paths(&pending.added), pending.moved.len()), (vec!["c.txt".to_owned()], 0));

        // Out of the project, and into it.
        let outside = project.with_extension("outside");
        fs::rename(at("c.txt"), &outside).unwrap();
        let moved = vec![(at("b.txt"), outside.clone())];
        let pending = Pending::find(&project, FileEvents { moved, ..Default::default() });
        assert_eq!(paths(&pending.deleted), ["b.txt"]);
        fs::rename(&outside, at("back.txt")).unwrap();
        let moved = vec![(outside, at("back.txt"))];
        assert_eq!(paths(&Pending::find(&project, FileEvents { moved, ..Default::default() }).added), ["back.txt"]);

        // Only the case changed: git needs another command where these are one file.
        fs::rename(at("case.txt"), at("CASE.txt")).unwrap();
        let pending = find(&[], &[], &[("case.txt", "CASE.txt")]);
        let ignores_case = at("case.txt").exists();
        assert_eq!(pairs(if ignores_case { &pending.changed_case } else { &pending.moved }), [pair("case.txt", "CASE.txt")]);
        for (old, new) in pending.changed_case {
            old.repository.record_case_change(&old.path, &new.path).unwrap();
            assert!(git(&["ls-files"]).lines().any(|path| path == "CASE.txt"));
        }

        #[cfg(unix)]
        {
            let link = project.with_extension("link");
            std::os::unix::fs::symlink(&project, &link).unwrap();
            let events =
                FileEvents { created: vec![link.join("back.txt")], deleted: vec![link.join("moved/gone/one")], ..Default::default() };
            assert_eq!(paths(&Pending::find(&link, events).added), ["back.txt"]);
            assert_eq!(relative_path(&link.join("no/such/file"), &project), Some("no/such/file".into()));
            fs::remove_file(&link).ok();
        }
        fs::remove_dir_all(&project).ok();
    }
}
