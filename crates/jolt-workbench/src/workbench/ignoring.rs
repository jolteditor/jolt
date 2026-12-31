// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ignore/actions/IgnoreFileAction.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/ignore/psi/util/IgnoreFileUtil.kt
// - plugins/git4idea/backend/src/ignore/GitIgnoredFileContentProvider.kt
// - plugins/git4idea/backend/src/ignore/actions/GitExcludeActions.kt
// - plugins/git4idea/backend/src/actions/GitRemoveFromVcsAction.kt

//! Leaving files out of Git: entries for them in a `.gitignore` or `.git/info/exclude`, and taking them out of the repository.

use super::*;
use crate::context_menus::{IGNORE_FILE_ACTION, is_ignore_action};
use crate::editor_area::Kinds;
use crate::main_menu::message;
use jolt_protocol::{ChangeFiles, FileAction, FileOperation, IfFileExists};
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
use jolt_ui::notification_balloon::NotificationType;

const VCS: &str = "messages.VcsBundle";
const GIT: &str = "messages.GitBundle";

/// Whether `id` is an action here.
pub(super) fn is_action(id: &str) -> bool {
    id == "Git.RemoveFromVcs" || is_ignore_action(id)
}

/// An ignore file's `text` with entries for `files` at its end (`addNewElements`), relative to `folder`. Each has whether it
/// is a folder.
fn with_entries(text: &str, folder: &MachinePath, files: &[(MachinePathBuf, bool)]) -> String {
    let mut text = text.to_owned();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    for (file, is_folder) in files {
        // `buildIgnoreEntryContent`; a folder's path ends with a slash (`IgnoredBeanFactory.ignoreUnderDirectory`).
        let Ok(path) = file.strip_prefix(folder) else { continue };
        let path: Vec<_> = path.components().map(|part| part.as_os_str().to_string_lossy()).collect();
        let slash = if *is_folder && !path.is_empty() { "/" } else { "" };
        let path = if path.is_empty() { ".".to_owned() } else { path.join("/") };
        text += &format!("/{path}{slash}\n");
    }
    text
}

impl Workbench {
    /// Does the action `id` to `files`, if it is one of these.
    pub(super) fn perform_ignoring(
        &mut self,
        id: &str,
        repository: &crate::git::Repository,
        files: &[MachinePathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let root = repository.root().to_path_buf();
        let files: Vec<MachinePathBuf> = files.iter().filter(|file| file.starts_with(&root)).cloned().collect();
        match id {
            "Git.RemoveFromVcs" => self.remove_from_repository(repository.clone(), &files, window, cx),
            "AddToGitExcludeAction" => {
                let repository = repository.clone();
                let worker = crate::workers::of_project(&self.root, cx);
                let exclude = Box::pin(async move {
                    let file = repository.exclude_file().await?;
                    Kinds::ask(&worker, vec![file.clone()]).await.exists(&file).then_some(file)
                });
                crate::workers::detach(crate::workers::then_in(exclude, self, window, cx, move |this, exclude, window, cx| {
                    if let Some(exclude) = exclude {
                        this.add_ignore_entries(exclude, &root, &files, window, cx);
                    }
                }));
            }
            "CreateNewIgnoreFileAction" => self.create_ignore_file(root, files, window, cx),
            _ => {
                let Some(ignore_file) = id.strip_prefix(IGNORE_FILE_ACTION) else { return false };
                let ignore_file = root.join(ignore_file);
                let folder = ignore_file.parent().unwrap_or(&root).to_path_buf();
                self.add_ignore_entries(ignore_file, &folder, &files, window, cx);
            }
        }
        true
    }

    /// `writeIgnoreFileEntries`: the file is saved and opened.
    fn add_ignore_entries(
        &mut self,
        ignore_file: MachinePathBuf,
        folder: &MachinePath,
        files: &[MachinePathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if files.is_empty() {
            return;
        }
        let (folder, files) = (folder.to_owned(), files.to_vec());
        let kinds = Kinds::read(&self.root, files.clone(), cx);
        crate::workers::detach(crate::workers::then_in(kinds, self, window, cx, move |this, kinds, window, cx| {
            let files = files.into_iter().map(|file| (kinds.is_folder(&file), file)).map(|(is_folder, file)| (file, is_folder)).collect();
            this.write_ignore_entries(ignore_file, folder, files, window, cx);
        }));
    }

    fn write_ignore_entries(
        &mut self,
        ignore_file: MachinePathBuf,
        folder: MachinePathBuf,
        files: Vec<(MachinePathBuf, bool)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (commit_view, file) = (self.commit_view.clone(), ignore_file.clone());
        let written = move |_: &mut EditorArea, written: Result<bool, String>, _: &mut Window, cx: &mut Context<EditorArea>| {
            if let Err(error) = written {
                log::error!("cannot write {}: {error}", file.display());
            }
            cx.defer(move |cx| commit_view.update(cx, |view, cx| view.refresh(cx)));
        };
        self.editors.update(cx, |editors, cx| {
            editors.open(ignore_file.clone(), window, cx);
            let add = move |text: Option<&str>| (with_entries(text.unwrap_or_default(), &folder, &files), true);
            editors.rewrite(&ignore_file, add, window, cx, written);
        });
    }

    /// `CreateNewIgnoreFileAction`: asks over `window`, then makes the file in `root`.
    fn create_ignore_file(&mut self, root: MachinePathBuf, files: Vec<MachinePathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        const NAME: &str = ".gitignore";
        let place = crate::search_everywhere::user_home_relative(&root);
        let options = AlertOptions {
            title: message(VCS, "vcs.add.to.ignore.file.create.ignore.file.confirmation.title", &[NAME], cx).into(),
            message: message(VCS, "vcs.add.to.ignore.file.create.ignore.file.confirmation.message", &[NAME, &place], cx).into(),
            options: vec![ActionTexts::message("messages.IdeBundle", "button.create", &[], cx).unwrap_or_default(), "Cancel".into()],
            default: 0,
            icon: AlertIcon::Question,
            do_not_ask: None,
            help: None,
        };
        let (workbench, handle) = (cx.weak_entity(), self.main_window);
        let answered = move |choice, cx: &mut App| {
            if choice != Some(0) {
                return;
            }
            let ignore_file = root.join(NAME);
            let action =
                FileAction::Create { path: crate::workers::folder(&ignore_file), content: Vec::new(), if_exists: IfFileExists::Fail };
            let create = ChangeFiles { operations: vec![FileOperation { group: 0, action }], is_all_or_nothing: true };
            let created = crate::workers::change(&root, |_| create, &jolt_git::Progress::default(), cx);
            let add = move |window: &mut Window, cx: &mut App| {
                let added =
                    workbench.update(cx, |this, cx| {
                        crate::workers::detach(crate::workers::then_in(created, this, window, cx, move |this, created, window, cx| {
                            match created.map(|created| created.operations.into_iter().find_map(|done| done.error)) {
                                Ok(None) => this.add_ignore_entries(ignore_file, &root, &files, window, cx),
                                failed => log::error!("cannot create {}: {failed:?}", ignore_file.display()),
                            }
                        }));
                    });
                added.ok();
            };
            handle.update(cx, |_, window, cx| add(window, cx)).ok();
        };
        AlertDialog::show(options, window, answered, cx);
    }

    /// `GitRemoveFromVcsAction`: out of the index, kept on disk.
    fn remove_from_repository(
        &mut self,
        repository: crate::git::Repository,
        files: &[MachinePathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let recursive = files.iter().any(|file| crate::files::is_folder(file, cx));
        let paths: Vec<MachinePathBuf> =
            files.iter().filter_map(|file| Some(file.strip_prefix(repository.root()).ok()?.to_path_buf())).collect();
        if paths.is_empty() {
            return;
        }
        let title = message(GIT, "action.Git.RemoveFromVcs.progress", &[], cx);
        let task = self.run_in_background(title, String::new(), async move { repository.remove_from_index(&paths, recursive).await }, cx);
        cx.spawn_in(window, async move |this, cx| {
            let removed = task.await;
            this.update(cx, |this, cx| {
                if let Err(error) = removed {
                    let title = message(GIT, "action.Git.RemoveFromVcs.error.title", &[], cx);
                    let text = jolt_ui::notification_balloon::escape_html(&error.to_string());
                    let mut notification = Notification::new("Vcs Important Notifications", title, text, NotificationType::Error);
                    notification.display_id = Some("git.remove.from.vcs.failed".into());
                    notification.sticky = true;
                    notify(&cx.weak_entity(), notification, cx);
                }
                this.commit_view.update(cx, |view, cx| view.refresh(cx));
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_go_to_the_end_of_the_file() {
        let folder = MachinePathBuf::from("/project");
        let files = [(folder.join("a.txt"), false), (folder.join("some dir"), true), (MachinePathBuf::from("/elsewhere/b.txt"), false)];
        assert_eq!(with_entries("", &folder, &files), "/a.txt\n/some dir/\n");
        assert_eq!(with_entries("*.log", &folder, &files[..1]), "*.log\n/a.txt\n");
        assert_eq!(with_entries("*.log\n", &folder, &[(folder.join("some dir/x"), false)]), "*.log\n/some dir/x\n");
    }
}
