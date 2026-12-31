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

use jolt_lsp::FileChangeType;
use jolt_protocol::{FindGitFileChanges, GitFile, GitFileChanges, GitMovedFile, MovedPath, TellGitOfFiles, WorkerPath};
use jolt_settings::vcs_configuration::{self, Confirmation, FileQuestion, VcsOption};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper, DoNotAsk};

use super::*;
use crate::changes_tree::browser_size;
use crate::editor_area::FileEvents;
use crate::file_watcher::FileEvent;
use crate::main_menu::{git_message, message};
use crate::select_files_dialog::SelectFilesDialog;
use crate::stage_tree::Kind;
use crate::workers::ProjectWorker;
use jolt_git::Progress;

/// IdeCoreBundle `dialog.options.do.not.ask`.
const DO_NOT_ASK: &str = "Don't ask again";
fn worker_paths(paths: &[MachinePathBuf]) -> Vec<WorkerPath> {
    paths.iter().map(|path| crate::workers::folder(path)).collect()
}

/// Asks what git has to be told after these events.
fn changes_of(folder: WorkerPath, events: FileEvents) -> FindGitFileChanges {
    let FileEvents { created, deleted, moved } = events;
    let moved = moved.iter().map(|(from, to)| MovedPath { from: crate::workers::folder(from), to: crate::workers::folder(to) }).collect();
    FindGitFileChanges { folder, created: worker_paths(&created), deleted: worker_paths(&deleted), moved }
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
fn common_folder(files: &[GitFile], project: &MachinePath) -> MachinePathBuf {
    let shortest = files.iter().map(|file| MachinePath::new(&file.repository)).min_by_key(|root| root.as_os_str().len());
    let has_all = |folder: &&MachinePath| files.iter().all(|file| MachinePath::new(&file.full_path()).starts_with(folder));
    shortest.into_iter().chain([project]).find(has_all).unwrap_or(MachinePath::new("/")).to_owned()
}

/// What to do with the files made, deleted and moved, one question after another (`StateProcessor.executePendingTasks`). When it
/// `is_silent`, those made and deleted are told of without a question (`TriggerAdditionOrDeletion.processIt`).
async fn process(
    this: &WeakEntity<Workbench>,
    worker: &ProjectWorker,
    pending: GitFileChanges,
    is_silent: bool,
    cx: &mut AsyncWindowContext,
) -> Option<()> {
    let GitFileChanges { added, deleted, moved, changed_case } = pending;
    let stages = this.read_with(cx, |_, cx| crate::VcsSettings::get(cx).staging_area).ok()?;
    let added = if is_silent { added } else { choose(this, FileQuestion::Add, added, true, cx).await? };
    // With the staging area the text is left to be staged (`executeAddingToIndex`).
    let as_empty = stages && !is_silent;
    let telling = |added, as_empty, deleted, changed_case| {
        let folder = worker.folder();
        let (worker, request) = (worker.clone(), TellGitOfFiles { folder, added, as_empty, deleted, changed_case });
        async move {
            if let Err(error) = worker.change(request, &Progress::default()).await {
                log::error!("cannot tell git of files: {error}");
            }
        }
    };
    run(this, "add.adding", !added.is_empty(), telling(added, as_empty, Vec::new(), Vec::new()), cx).await?;
    let deleted = if is_silent { deleted } else { choose(this, FileQuestion::Remove, deleted, false, cx).await? };
    run(this, "remove.removing", !deleted.is_empty(), telling(Vec::new(), false, deleted, Vec::new()), cx).await?;

    // `performMoveRename`.
    let (mut old, mut new): (Vec<_>, Vec<_>) = moved.into_iter().map(|GitMovedFile { from, to }| (from, to)).unzip();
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
    run(this, "progress.title.moving.files", is_moved, telling(new, false, old, changed_case), cx).await?;
    this.update(cx, |this, cx| this.refresh_vcs(cx)).ok()
}

/// Does `work` in the background if there is any.
async fn run(
    this: &WeakEntity<Workbench>,
    title: &str,
    has_work: bool,
    work: impl Future<Output = ()> + Send + 'static,
    cx: &mut AsyncWindowContext,
) -> Option<()> {
    if has_work {
        this.update(cx, |this, cx| this.run_in_background(git_message(title, cx), String::new(), work, cx)).ok()?.await;
    }
    Some(())
}

/// The files that the settings or the user want it done to (`selectFilePathsForOption`). `as_files` tells `VirtualFile`s from `FilePath`s, which
/// look different in the questions.
async fn choose(
    this: &WeakEntity<Workbench>,
    question: FileQuestion,
    files: Vec<GitFile>,
    as_files: bool,
    cx: &mut AsyncWindowContext,
) -> Option<Vec<GitFile>> {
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
        let worker = crate::workers::of_project(&self.root, cx);
        let pending = crate::workers::ask(&self.root, |folder| changes_of(folder, events), cx);
        cx.spawn_in(window, async move |this, cx| {
            let pending = pending.await.unwrap_or_default();
            if !pending.is_empty() {
                process(&this, &worker, pending, is_silent, cx).await;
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
        let is_new = |file: &&FileEvent| file.kind == FileChangeType::CREATED;
        let created: Vec<MachinePathBuf> = changes.files.iter().filter(is_new).map(|file| file.path.clone()).collect();
        if created.is_empty() {
            return;
        }
        let stages = crate::VcsSettings::get(cx).staging_area;
        let worker = crate::workers::of_project(&self.root, cx);
        let added = cx.background_spawn(async move {
            let created = FindGitFileChanges { created: worker_paths(&created), ..changes_of(worker.folder(), FileEvents::default()) };
            let added = worker.ask(created).await.unwrap_or_default().added;
            let has_added = !added.is_empty();
            let (deleted, changed_case) = Default::default();
            let request = TellGitOfFiles { folder: worker.folder(), added, as_empty: stages, deleted, changed_case };
            has_added && worker.change(request, &Progress::default()).await.is_ok()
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
        files: Vec<GitFile>,
        as_files: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> oneshot::Receiver<Vec<GitFile>> {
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
            let shown =
                if as_files { crate::search_everywhere::user_home_relative(MachinePath::new(&path)) } else { path.display().to_string() };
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
        let relative =
            |file: &GitFile| MachinePath::new(&file.full_path()).strip_prefix(&folder).map(MachinePath::to_path_buf).unwrap_or_default();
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
            let is_chosen = |file: &GitFile| {
                let path = file.full_path();
                chosen.iter().any(|chosen| folder.join(chosen) == path)
            };
            answer.send(files.into_iter().filter(is_chosen).collect()).ok();
        };
        DialogWrapper::open(options, window, done, cx);
        answered
    }
}
