//! Files as the project's worker has them, for the editors.

use std::collections::HashMap;
use std::sync::Arc;

use futures::FutureExt as _;
use futures::future::BoxFuture;
use gpui::{App, AppContext as _};
use jolt_editor::document::{CONTENT_LOAD_LIMIT, Document, Opened, opened};
use jolt_git::Progress;
use jolt_protocol::{
    ContentHash, FileChange, FileOnDisk, FileSaved, FileStamp, FileToSave, FileToggled, KnownFile, ReadChangedFiles, ReadFile, SaveFiles,
    ToggleFilesReadOnly,
};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::workers;

/// IdeCoreBundle has nothing for a file that went before it was read.
const MISSING: &str = "The file does not exist";

/// A file as it was read.
#[derive(Clone)]
pub(crate) struct Read {
    pub opened: Opened,
    /// None for a file that is missing or can't be read.
    pub stamp: Option<FileStamp>,
    /// None for one that wasn't read.
    pub hash: Option<ContentHash>,
    pub is_missing: bool,
}

impl Read {
    /// A text that the caller has read some time ago.
    pub fn text(document: Arc<Document>) -> Self {
        Self { opened: Opened::Text(document), stamp: None, hash: None, is_missing: false }
    }

    fn of(file: FileOnDisk, path: &MachinePath) -> Self {
        let error = |error| Self { opened: Opened::Error(error), stamp: None, hash: None, is_missing: false };
        match file {
            FileOnDisk::Content { stamp, content } => {
                Self { opened: opened(&content, path), stamp: Some(stamp), hash: Some(ContentHash::of(&content)), is_missing: false }
            }
            FileOnDisk::TooLarge(stamp) => {
                Self { opened: Opened::TooLarge { size: stamp.size }, stamp: Some(stamp), hash: None, is_missing: false }
            }
            FileOnDisk::Missing => Self { is_missing: true, ..error(MISSING.into()) },
            FileOnDisk::Failed(reason) => error(reason),
        }
    }

    pub fn document(&self) -> Option<&Arc<Document>> {
        match &self.opened {
            Opened::Text(document) => Some(document),
            _ => None,
        }
    }
}

/// Reads a file of the project at `root`. `None` if there is no answer.
pub(crate) fn read(root: &MachinePath, path: &MachinePath, cx: &mut App) -> BoxFuture<'static, Option<Read>> {
    let request = ReadFile { path: workers::folder(path), most: CONTENT_LOAD_LIMIT };
    let answer = workers::ask(root, |_| request, cx);
    let path = path.to_owned();
    cx.background_spawn(async move { Some(Read::of(answer.await?, &path)) }).boxed()
}

/// Reads the texts of files, without those that have none.
pub(crate) fn texts(
    root: &MachinePath,
    paths: Vec<MachinePathBuf>,
    cx: &mut App,
) -> BoxFuture<'static, HashMap<MachinePathBuf, Arc<Document>>> {
    let read: Vec<_> = paths.iter().map(|path| read(root, path, cx)).collect();
    let text = |(path, read): (MachinePathBuf, Option<Read>)| Some((path, read?.document()?.clone()));
    async move { paths.into_iter().zip(futures::future::join_all(read).await).filter_map(text).collect() }.boxed()
}

/// A file as it was when it was read last.
#[derive(Clone)]
pub(super) struct Known {
    pub path: MachinePathBuf,
    pub stamp: Option<FileStamp>,
    pub hash: Option<ContentHash>,
}

/// What a file is like now.
pub(super) enum Now {
    Same,
    /// Only its stamp is another one.
    Touched(FileStamp),
    Other(Read),
}

/// Reads those files again that have changed. Nothing if there is no answer.
pub(super) fn read_changed(root: &MachinePath, files: &[Known], is_thorough: bool, cx: &mut App) -> BoxFuture<'static, Vec<Now>> {
    let paths: Vec<MachinePathBuf> = files.iter().map(|file| file.path.clone()).collect();
    let files = files.iter().map(|file| KnownFile { path: workers::folder(&file.path), stamp: file.stamp, hash: file.hash }).collect();
    let answer = workers::ask(root, |_| ReadChangedFiles { files, most: CONTENT_LOAD_LIMIT, is_thorough }, cx);
    let now = |(change, path): (FileChange, MachinePathBuf)| match change {
        FileChange::None => Now::Same,
        FileChange::Stamp(stamp) => Now::Touched(stamp),
        FileChange::File(file) => Now::Other(Read::of(file, &path)),
    };
    cx.background_spawn(async move { answer.await.unwrap_or_default().into_iter().zip(paths).map(now).collect() }).boxed()
}

/// A content for a file, and the hash of what it replaces.
pub(super) struct ToSave {
    pub path: MachinePathBuf,
    pub expected: Option<ContentHash>,
    pub content: Vec<u8>,
}

/// Saves files. What the worker is asked for later waits until they are saved.
pub(super) fn save(root: &MachinePath, files: Vec<ToSave>, cx: &mut App) -> BoxFuture<'static, Vec<FileSaved>> {
    let count = files.len();
    let file = |file: ToSave| FileToSave { path: workers::folder(&file.path), expected: file.expected, content: file.content };
    let files = files.into_iter().map(file).collect();
    let answer = workers::change(root, |_| SaveFiles { files, most: CONTENT_LOAD_LIMIT }, &Progress::default(), cx);
    async move { answer.await.unwrap_or_else(|error| vec![FileSaved::Failed(error.0); count]) }.boxed()
}

/// Makes files read-only, or those that are writable again: each file's stamp, or what is wrong.
pub(crate) fn toggle_read_only(
    root: &MachinePath,
    paths: &[MachinePathBuf],
    cx: &mut App,
) -> BoxFuture<'static, Vec<Result<FileStamp, String>>> {
    let (paths, count) = (workers::folders(paths), paths.len());
    let answer = workers::change(root, |_| ToggleFilesReadOnly { paths }, &Progress::default(), cx);
    let stamp = |file| match file {
        FileToggled::Toggled(stamp) => Ok(stamp),
        FileToggled::Failed(error) => Err(error),
    };
    async move { answer.await.map_or_else(|error| vec![Err(error.0); count], |files| files.into_iter().map(stamp).collect()) }.boxed()
}
