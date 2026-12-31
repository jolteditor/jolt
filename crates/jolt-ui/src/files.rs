//! What fields and pages know of the files that paths name. Jolt has the worker of the project asked ([`set`]). Without that, as in
//! the gallery, this computer's disk is looked at.

use std::path::Path;
use std::sync::Arc;

use futures::future::{BoxFuture, FutureExt as _};
use gpui::App;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};
pub use jolt_util::path_lookup::{Child, ListedFolder, Surroundings};

use crate::answers;

/// What there is at a path, or where a link leads.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FileKind {
    #[default]
    Missing,
    File,
    Folder,
}

pub trait Files: Send + Sync {
    /// In the order of the paths.
    fn kinds(&self, paths: Vec<MachinePathBuf>) -> BoxFuture<'static, Vec<FileKind>>;
    /// What a path that is being typed can go on with.
    fn around(&self, path: MachinePathBuf) -> BoxFuture<'static, Surroundings>;
    /// None if it can't be read.
    fn read(&self, path: MachinePathBuf) -> BoxFuture<'static, Option<Vec<u8>>>;
}

struct Source(Arc<dyn Files>);

impl gpui::Global for Source {}

struct ThisDisk;

/// Nothing is there for a path on a server.
fn on_this_disk(path: &MachinePath) -> &Path {
    path.as_local().unwrap_or(Path::new(""))
}

impl Files for ThisDisk {
    fn kinds(&self, paths: Vec<MachinePathBuf>) -> BoxFuture<'static, Vec<FileKind>> {
        let kind = |path: MachinePathBuf| match std::fs::metadata(on_this_disk(&path)) {
            Ok(attributes) if attributes.is_dir() => FileKind::Folder,
            Ok(_) => FileKind::File,
            Err(_) => FileKind::Missing,
        };
        async move { paths.into_iter().map(kind).collect() }.boxed()
    }

    fn around(&self, path: MachinePathBuf) -> BoxFuture<'static, Surroundings> {
        async move { Surroundings::of(on_this_disk(&path)) }.boxed()
    }

    fn read(&self, path: MachinePathBuf) -> BoxFuture<'static, Option<Vec<u8>>> {
        async move { std::fs::read(on_this_disk(&path)).ok() }.boxed()
    }
}

/// Has `files` asked from now on.
pub fn set(files: Arc<dyn Files>, cx: &mut App) {
    cx.set_global(Source(files));
}

pub fn get(cx: &App) -> Arc<dyn Files> {
    cx.try_global::<Source>().map_or_else(|| Arc::new(ThisDisk) as _, |source| source.0.clone())
}

/// What there is at a path. Without an answer in time there is nothing.
pub fn kind(path: &MachinePath, cx: &App) -> FileKind {
    let kinds = answers::in_time(get(cx).kinds(vec![path.to_owned()]), cx);
    kinds.ok().and_then(|kinds| kinds.first().copied()).unwrap_or_default()
}
