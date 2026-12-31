//! What there is at a path, as the worker of its project tells. The user interface doesn't look at the disk itself.

use std::collections::HashMap;

use futures::future::{BoxFuture, FutureExt as _};
use gpui::{App, Context};
use jolt_editor::{PathStart, References};
use jolt_protocol::{
    Ask, FileOnDisk, FindReferencedFiles, InspectFolders, InspectedFolder, ListedFolder, LookAroundPath, MeasurePictures, PathKind,
    PathType, ReadFile, ReadPathKinds, ReferenceStart,
};
use jolt_text::references::ReferencedFile;
use jolt_ui::files::{Child, FileKind, Files, Surroundings};
use jolt_util::machine_path::{Machine, MachinePath, MachinePathBuf};

use crate::project_files::ProjectFiles;
use crate::workers::{self, ProjectWorker};

/// What there is now, if the worker tells in time.
fn kind(path: &MachinePath, cx: &App) -> Option<PathKind> {
    let request = ReadPathKinds { paths: vec![workers::folder(path)] };
    let kind = workers::now(&path.machine(), request, cx).and_then(|mut kinds| kinds.pop());
    if kind.is_none() {
        let path = path.to_owned();
        // It is known the next time.
        cx.spawn(async move |cx| cx.update(|cx| ProjectFiles::learn(&path, cx))).detach();
    }
    kind
}

fn file_kind(kind: PathKind) -> FileKind {
    match kind.r#type {
        PathType::Missing => FileKind::Missing,
        _ if kind.is_folder() => FileKind::Folder,
        _ => FileKind::File,
    }
}

/// What there is at a path, as the open projects know it, for what is asked often. `None` without an answer in time.
pub(crate) fn known(path: &MachinePath, cx: &App) -> Option<FileKind> {
    let known = ProjectFiles::find(cx, |folders| {
        let is_folder = || folders.is_folder(path) == Some(true);
        folders.exists(path).map(|exists| match exists {
            false => FileKind::Missing,
            true if is_folder() => FileKind::Folder,
            true => FileKind::File,
        })
    });
    known.or_else(|| kind(path, cx).map(file_kind))
}

/// `Path::is_dir`, as far as it is [`known`].
pub(crate) fn is_folder(path: &MachinePath, cx: &App) -> bool {
    known(path, cx) == Some(FileKind::Folder)
}

/// `Path::is_file`. Without an answer in time a path counts as one: what is then done with it fails if it isn't.
pub(crate) fn is_file(path: &MachinePath, cx: &App) -> bool {
    matches!(known(path, cx), None | Some(FileKind::File))
}

/// `Path::exists`, true without an answer in time.
pub(crate) fn exists(path: &MachinePath, cx: &App) -> bool {
    known(path, cx) != Some(FileKind::Missing)
}

/// Those of the paths that [`exists`] is true of. Each worker is asked once for all.
pub(crate) fn existing(paths: Vec<MachinePathBuf>, cx: &App) -> Vec<MachinePathBuf> {
    let is_known = |path: &MachinePathBuf| ProjectFiles::find(cx, |folders| folders.exists(path));
    let mut there: HashMap<_, _> = paths.iter().map(|path| (path.clone(), is_known(path))).collect();
    let unknown = there.iter().filter(|(_, there)| there.is_none()).map(|(path, _)| path.clone());
    for (machine, unknown) in workers::by_machine(unknown) {
        let kinds = workers::now(&machine, ReadPathKinds { paths: workers::folders(&unknown) }, cx).unwrap_or_default();
        there.extend(unknown.into_iter().zip(kinds.into_iter().map(|kind| Some(kind.r#type != PathType::Missing))));
    }
    paths.into_iter().filter(|path| there[path] != Some(false)).collect()
}

/// Whether a file can't be written.
pub(crate) fn is_read_only(path: &MachinePath, cx: &App) -> bool {
    kind(path, cx).is_some_and(|kind| kind.is_read_only)
}

/// The folder of a path, or the path itself if it is one.
pub(crate) fn folder_of(path: &MachinePath, cx: &App) -> Option<MachinePathBuf> {
    if is_folder(path, cx) { Some(path.to_owned()) } else { path.parent().map(MachinePath::to_owned) }
}

/// What the workers tell fields and settings pages.
pub(crate) struct OfWorkers;

impl OfWorkers {
    /// Asks the worker of the computer that has `path`. There is no answer without a connection to it.
    fn ask<R: Ask>(path: &MachinePath, request: R) -> impl Future<Output = Option<R::Answer>> + Send + use<R> {
        let answer = workers::from_anywhere(&path.machine()).map(|worker| worker.ask(request));
        async move { answer?.await.ok() }
    }
}

impl Files for OfWorkers {
    fn kinds(&self, paths: Vec<MachinePathBuf>) -> BoxFuture<'static, Vec<FileKind>> {
        let Some(first) = paths.first() else { return std::future::ready(Vec::new()).boxed() };
        let kinds = Self::ask(first, ReadPathKinds { paths: workers::folders(&paths) });
        async move { kinds.await.into_iter().flatten().map(file_kind).collect() }.boxed()
    }

    fn around(&self, path: MachinePathBuf) -> BoxFuture<'static, Surroundings> {
        let around = Self::ask(&path, LookAroundPath { path: workers::folder(&path) });
        let machine = path.machine();
        let folder = |machine: &Machine, listed: ListedFolder| {
            let children = listed.children.into_iter();
            let child = |child: jolt_protocol::FolderChild| Child {
                name: child.name.into(),
                is_folder: child.is_folder,
                is_hidden: child.is_hidden,
            };
            jolt_ui::files::ListedFolder { folder: machine.path(&listed.folder), children: children.map(child).collect() }
        };
        async move {
            let Some(around) = around.await else { return Surroundings::default() };
            let folders = around.folders.into_iter().map(|listed| folder(&machine, listed)).collect();
            Surroundings { closest: machine.path(&around.closest), is_folder: around.is_folder, folders }
        }
        .boxed()
    }

    fn read(&self, path: MachinePathBuf) -> BoxFuture<'static, Option<Vec<u8>>> {
        let file = Self::ask(&path, ReadFile { path: workers::folder(&path), most: jolt_editor::document::CONTENT_LOAD_LIMIT });
        async move { file.await.and_then(content) }.boxed()
    }
}

/// What the worker tells of the folders that a dialog's fields name.
#[derive(Default)]
pub(crate) struct Inspected {
    folders: HashMap<MachinePathBuf, InspectedFolder>,
    order: workers::Order,
}

impl Inspected {
    /// None until the worker has answered.
    pub fn get(&self, folder: &MachinePath) -> Option<&InspectedFolder> {
        self.folders.get(folder)
    }

    /// Has folders of one computer looked at in the place of those before. `then` runs once they are.
    pub fn ask<T: 'static>(
        this: &mut T,
        folders: Vec<MachinePathBuf>,
        inspected: fn(&mut T) -> &mut Self,
        then: fn(&mut T, &mut Context<T>),
        cx: &mut Context<T>,
    ) {
        let number = inspected(this).order.next();
        let machine = folders.first().map(|folder| folder.machine()).unwrap_or_default();
        let answer = workers::ask_on(&machine, InspectFolders { folders: workers::folders(&folders) }, cx);
        workers::detach(workers::then(answer, this, cx, move |this, answer, cx| {
            let inspected = inspected(this);
            if let Some(answer) = answer.filter(|_| inspected.order.is_current(number)) {
                inspected.folders = folders.into_iter().zip(answer).collect();
                then(this, cx);
                cx.notify();
            }
        }));
    }
}

/// The files that a path in a text can go on with.
pub(crate) fn referenced(worker: &ProjectWorker, asked: References) -> BoxFuture<'static, Vec<ReferencedFile>> {
    let start = |start: PathStart| match start {
        PathStart::Folder(folder) => ReferenceStart::Folder(workers::folder(&folder)),
        PathStart::Home => ReferenceStart::Home,
        PathStart::Variable(name) => ReferenceStart::Variable(name),
    };
    let starts = asked.starts.into_iter().map(start).collect();
    let request = FindReferencedFiles { starts, path: asked.path, with_pictures: asked.with_pictures };
    let machine = worker.machine().clone();
    let file = move |file: jolt_protocol::ReferencedFile| ReferencedFile {
        path: machine.path(&file.path),
        is_folder: file.is_folder,
        picture: file.picture.map(|size| (size.width, size.height)),
    };
    let worker = worker.clone();
    async move { worker.ask(request).await.into_iter().flatten().map(file).collect() }.boxed()
}

pub(crate) fn picture_sizes(worker: &ProjectWorker, paths: Vec<MachinePathBuf>) -> BoxFuture<'static, Vec<Option<(u32, u32)>>> {
    let (worker, request) = (worker.clone(), MeasurePictures { paths: workers::folders(&paths) });
    let size = |picture: jolt_protocol::MeasuredPicture| picture.size.map(|size| (size.width, size.height));
    async move { worker.ask(request).await.into_iter().flatten().map(size).collect() }.boxed()
}

pub(crate) fn content(file: FileOnDisk) -> Option<Vec<u8>> {
    match file {
        FileOnDisk::Content { content, .. } => Some(content),
        _ => None,
    }
}
