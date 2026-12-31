// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/vfs/AbstractVcsVirtualFile.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/vfs/VcsVirtualFile.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/vfs/ContentRevisionVirtualFile.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/vfs/VcsFileEditorTabTitleProvider.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/AnnotateRevisionActionBase.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/actions/OpenRepositoryVersionAction.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/impl/AbstractVcsHelperImpl.java (showAnnotationAsync)

//! Files as a commit has them, in tabs of their own: read-only, and found again by Recent Files, Back and Reopen Closed Tab
//! as long as Jolt runs.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use futures::future::{Either, select};
use jolt_editor::WriteAccess;
use jolt_editor::document::{Opened, opened};

use jolt_ui::popup_menu::ActionTexts;

use super::*;
use crate::annotate::AnnotateRevision;
use crate::change_diff::{ChangeRequest, Revision, short_hash};
use crate::git::Repository;
use crate::repository_browser::BrowsedCommit;

/// `ProgressUIUtil.DEFAULT_PROGRESS_DELAY_MILLIS`.
const PROGRESS_DELAY: Duration = Duration::from_millis(300);

/// A file as a commit has it (`VcsVirtualFile`).
pub(crate) struct RevisionFile {
    hash: String,
    /// Where the file is in that commit, from the root of the file system.
    path: MachinePathBuf,
    opened: Opened,
    encoding: Option<&'static str>,
    /// What it was found in, in the Repositories tool window.
    browsed: Option<Arc<BrowsedCommit>>,
}

/// How the opened revisions are told apart.
#[derive(Clone)]
pub(crate) enum RevisionTab {
    /// Each one opened gets a tab (`VcsVirtualFile`, each equal to itself only).
    New,
    /// The one there is for the commit and path (`ContentRevisionVirtualFile.create`).
    Shared,
    /// The one there is for the path in that tab of the Repositories tool window, whose files are the same ones as long as it
    /// is open.
    Browsed(Arc<BrowsedCommit>),
}

impl RevisionFile {
    pub async fn read(repository: &Repository, hash: String, path: MachinePathBuf) -> Result<Self, String> {
        let bytes = repository.file_content(&hash, &path).await.map_err(|error| error.0)?;
        // `CharsetToolkit.guessEncoding`.
        let encoding = (!bytes.is_empty() && bytes.is_ascii()).then_some("US-ASCII");
        Ok(Self { opened: opened(&bytes, &path), hash, path, encoding, browsed: None })
    }

    pub fn path(&self) -> &MachinePath {
        &self.path
    }

    pub fn hash(&self) -> &str {
        &self.hash
    }

    pub fn browsed(&self) -> Option<&Arc<BrowsedCommit>> {
        self.browsed.as_ref()
    }

    /// The text, unless the file has none.
    pub fn text(&self) -> Option<String> {
        match &self.opened {
            Opened::Text(document) => Some(document.contents().to_string()),
            _ => None,
        }
    }

    pub(super) fn opened(&self) -> Opened {
        self.opened.clone()
    }

    /// What the encoding widget shows instead of the document's encoding.
    pub(super) fn encoding(&self) -> Option<&'static str> {
        self.encoding
    }

    /// `getPresentableName` for one of the file's names.
    pub(super) fn named(&self, name: &str) -> String {
        format!("{name} ({})", short_hash(&self.hash))
    }

    /// The file's name with its commit.
    pub fn name(&self) -> String {
        self.named(&self.path.file_name().unwrap_or_default().to_string_lossy())
    }
}

/// `AbstractVcsVirtualFile.isWritable`: never.
struct NoAccess(MachinePathBuf);

impl WriteAccess for NoAccess {
    fn is_writable(&self) -> bool {
        false
    }

    fn ask(&self, editor: Entity<Editor>, window: &mut Window, cx: &mut App) {
        let answer = Err(crate::read_only_status::failed_message(std::slice::from_ref(&self.0)));
        editor.update(cx, |editor, cx| editor.writing_answered(answer, window, cx));
    }
}

/// `AbstractVcsVirtualFile.showLoadingContentFailedMessage`.
fn cannot_load(path: &MachinePath, error: &str, window: &Window, cx: &mut App) {
    use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};
    let message = |key, args: &[&str]| ActionTexts::message("messages.VcsBundle", key, args, cx).unwrap_or_default();
    let options = AlertOptions {
        title: message("message.title.could.not.load.content", &[]),
        message: message("message.text.could.not.load.virtual.file.content", &[&path.display().to_string(), error]),
        options: vec!["OK".into()],
        default: 0,
        icon: AlertIcon::Information,
        do_not_ask: None,
        help: None,
    };
    AlertDialog::show(options, window, |_, _| {}, cx);
}

/// The revisions opened, by the paths their tabs have.
#[derive(Default)]
pub(super) struct RevisionFiles {
    files: std::collections::HashMap<MachinePathBuf, Rc<RevisionFile>>,
    opened: usize,
}

impl RevisionFiles {
    pub fn get(&self, key: &MachinePath) -> Option<&Rc<RevisionFile>> {
        self.files.get(key)
    }

    /// The path among the tabs for a file: there is nothing at it on the disk, and it ends in the file's name.
    fn add(&mut self, mut file: RevisionFile, tab: RevisionTab) -> MachinePathBuf {
        let number = match tab {
            RevisionTab::New => {
                self.opened += 1;
                self.opened.to_string()
            }
            RevisionTab::Shared => "0".to_owned(),
            RevisionTab::Browsed(commit) => {
                // Its files keep it, so no other one gets its address.
                let number = format!("{:p}", Arc::as_ptr(&commit));
                file.browsed = Some(commit);
                number
            }
        };
        let path = file.path.components().filter(|part| matches!(part, std::path::Component::Normal(_)));
        let folder = MachinePath::new(std::path::MAIN_SEPARATOR_STR).join(format!("revision:{number}:{}", file.hash));
        let key = path.fold(folder.to_path_buf(), |key, part| key.join(part));
        self.files.entry(key.clone()).or_insert_with(|| Rc::new(file));
        key
    }
}

impl EditorTab {
    /// Whether it shows a file on the disk: neither a comparison or the log nor a file's revision.
    pub(super) fn is_file(&self) -> bool {
        self.has_file() && self.revision.is_none()
    }

    /// Where its file is, or was.
    pub(super) fn file_path(&self) -> &MachinePath {
        self.revision.as_ref().map_or(&self.path, |revision| &revision.path)
    }

    /// Whether nothing can be written into its file (`VirtualFile.isWritable`).
    pub(super) fn is_read_only(&self) -> bool {
        self.revision.is_some() || matches!(self.content, TabContent::Log(_)) || self.stamp.is_some_and(|stamp| stamp.is_read_only)
    }

    /// Has the editors of a revision refuse changes; false for another tab.
    pub(super) fn refuse_changes(&self, cx: &mut App) -> bool {
        let Some(revision) = &self.revision else { return false };
        for content in std::iter::once(&self.content).chain(self.mirrors.values()) {
            if let TabContent::Editor(editor) = content {
                let access = NoAccess(revision.path.clone());
                editor.update(cx, |editor, _| editor.set_write_access(Some(Rc::new(access))));
            }
        }
        true
    }
}

impl EditorArea {
    /// Whether `path` is a file on the disk, as far as is known, or a revision opened before (`VirtualFile.isValid`).
    pub(crate) fn has_file(&self, path: &MachinePath, cx: &App) -> bool {
        self.revisions.get(path).is_some() || (!super::is_key_of_other(path) && crate::files::is_file(path, cx))
    }

    /// The revision that the selected tab shows, with the tab's path.
    pub(crate) fn active_revision(&self) -> Option<(&MachinePath, &RevisionFile)> {
        let tab = self.tabs.get(self.active?)?;
        Some((&tab.path, tab.revision.as_deref()?))
    }

    /// Opens a file's revision in a tab, with the caret at the start of `line` if that is given
    /// (`OpenFileDescriptor.navigate`). Gives the tab's path.
    pub(crate) fn open_revision(
        &mut self,
        file: RevisionFile,
        tab: RevisionTab,
        line: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> MachinePathBuf {
        let key = self.revisions.add(file, tab);
        self.show_revision(key.clone(), line, window, cx);
        key
    }

    /// `OpenRepositoryVersionAction`: the files as their changes left them, each in a tab.
    pub(crate) fn open_repository_versions(&mut self, changes: Vec<ChangeRequest>, window: &mut Window, cx: &mut Context<Self>) {
        let of_change = |change: ChangeRequest| {
            let (Revision::Commit(hash), path) = change.after? else { return None };
            Some((Repository::discover(&change.root, cx)?, hash, path))
        };
        let versions: Vec<_> = changes.into_iter().filter_map(of_change).collect();
        let files = async move {
            let mut files = Vec::new();
            for (repository, hash, path) in versions {
                let file = RevisionFile::read(&repository, hash, path.clone()).await.map_err(|error| (path, error));
                // `ContentRevisionVirtualFile` takes every text for UTF-8.
                files.push(file.map(|file| RevisionFile { encoding: None, ..file }));
            }
            files
        };
        self.open_read(files, RevisionTab::Shared, window, cx);
    }

    /// Opens files of a commit that the Repositories tool window shows, by their paths from the repository's root
    /// (`RepositoryBrowserPanel`'s OK action).
    pub(crate) fn open_browsed(
        &mut self,
        commit: Arc<BrowsedCommit>,
        paths: Vec<MachinePathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tab = RevisionTab::Browsed(commit.clone());
        let files = async move {
            let mut files = Vec::new();
            for path in paths {
                let path = commit.root().join(path);
                let file = RevisionFile::read(commit.repository(), commit.hash().to_owned(), path.clone()).await;
                files.push(file.map_err(|error| (path, error)));
            }
            files
        };
        self.open_read(files, tab, window, cx);
    }

    /// Opens what `files` reads in the background: files, or the path of one that can't be read and why.
    fn open_read(
        &mut self,
        files: impl Future<Output = Vec<Result<RevisionFile, (MachinePathBuf, String)>>> + Send + 'static,
        tab: RevisionTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let files = cx.background_spawn(files);
        cx.spawn_in(window, async move |area, cx| {
            for file in files.await {
                super::floating::update_here(&area, cx, |area, window, cx| match file {
                    Ok(file) => _ = area.open_revision(file, tab.clone(), None, window, cx),
                    Err((path, error)) => cannot_load(&path, &error, window, cx),
                })
                .ok();
            }
        })
        .detach();
    }

    /// Opens the file that a change has after it, with its lines annotated (`AnnotateRevisionFromHistoryAction`).
    pub(crate) fn annotate_version(&mut self, version: ChangeRequest, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((Revision::Commit(hash), path)) = version.after {
            self.annotate_revision(AnnotateRevision { root: version.root, hash, path, line: 0, text: "".into() }, window, cx);
        }
    }

    fn show_revision(&mut self, key: MachinePathBuf, line: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        match line {
            Some(line) => self.jump(key, Some(line), window, cx),
            None => self.open(key, window, cx),
        }
    }

    /// Opens a file as a commit has it, with its lines annotated. Its text comes first when git takes long.
    pub(crate) fn annotate_revision(&mut self, asked: AnnotateRevision, window: &mut Window, cx: &mut Context<Self>) {
        let AnnotateRevision { root, hash, path, line, text } = asked;
        let repository = Repository::discover(&root, cx);
        let file = cx.background_spawn({
            let (hash, path) = (hash.clone(), path.clone());
            async move {
                let repository = repository.ok_or("Not a Git repository")?;
                let file = RevisionFile::read(&repository, hash, path).await?;
                let line = file.text().map_or(line, |new| jolt_editor::line_status::approximate_line(&text, &new, line));
                Ok::<_, String>((file, line))
            }
        });
        let options = jolt_settings::AnnotationSettings::get(cx).blame;
        cx.spawn_in(window, async move |area, cx| {
            let (file, line) = match file.await {
                Ok(read) => read,
                Err(error) => {
                    cx.update(|window, cx| cannot_load(&path, &error, window, cx)).ok();
                    return;
                }
            };
            let Ok(key) = area.update(cx, |area, _| area.revisions.add(file, RevisionTab::New)) else { return };
            let show = |area: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                if area.cached_editor(&key).is_none() {
                    area.show_revision(key.clone(), Some(line), window, cx);
                }
            };
            let repository = cx.update(|_, cx| Repository::discover(&path, cx)).ok().flatten();
            let lines = cx.background_spawn({
                let path = path.clone();
                async move { crate::annotate::read(repository?, &path, Some(hash), options).await }
            });
            let lines = match select(lines, cx.background_executor().timer(PROGRESS_DELAY)).await {
                Either::Left((lines, _)) => lines,
                Either::Right((_, lines)) => {
                    super::floating::update_here(&area, cx, show).ok();
                    lines.await
                }
            };
            let lines = match lines {
                Some(Ok(lines)) => lines,
                Some(Err(error)) => return log::error!("cannot annotate: {error}"),
                None => return,
            };
            super::floating::update_here(&area, cx, |area, window, cx| {
                show(area, window, cx);
                if let Some(editor) = area.cached_editor(&key) {
                    crate::annotate::show(&editor, path, lines, cx);
                }
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(hash: &str) -> RevisionFile {
        let path = MachinePath::new("/work/src/lib.rs");
        RevisionFile { opened: opened(b"a\n", path), hash: hash.into(), path: path.into(), encoding: None, browsed: None }
    }

    #[test]
    fn each_revision_opened_has_a_path_of_its_own() {
        let mut files = RevisionFiles::default();
        let first = files.add(file("0123456789"), RevisionTab::New);
        let second = files.add(file("0123456789"), RevisionTab::New);
        assert_ne!(first, second);
        assert_eq!(first.file_name(), Some("lib.rs".as_ref()));
        assert!(files.get(&first).is_some() && !first.as_local().unwrap().exists());
        let shared = files.add(file("0123456789"), RevisionTab::Shared);
        assert_eq!(files.add(file("0123456789"), RevisionTab::Shared), shared);
        assert_ne!(files.add(file("9876543210"), RevisionTab::Shared), shared);
    }

    #[test]
    fn its_name_tells_the_commit() {
        assert_eq!(file("0123456789").name(), "lib.rs (01234567)");
        assert_eq!(file("0123456789").named("src/lib"), "src/lib (01234567)");
    }
}
