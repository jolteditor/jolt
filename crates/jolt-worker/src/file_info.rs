//! What there is at a path.

use std::fs;
use std::io::{ErrorKind, Read as _};
use std::path::Path;

use jolt_protocol::{
    FileAbove, FileDescription, FindReferencedFiles, FolderChild, FolderState, InspectedFolder, ListedFolder, MeasuredPicture,
    PathSurroundings, PictureSize, ReadFilesAbove, ReferenceStart, ReferencedFile, WorkerPath,
};
use jolt_text::{charset, references};
use jolt_util::path_lookup::Surroundings;

use crate::path_buf;

/// How much of a file tells whether it holds text (`FileTypeDetectionService` reads that much for its detectors).
const HEAD: usize = 1024;

pub fn holds_text(path: &WorkerPath) -> bool {
    let mut head = [0u8; HEAD];
    let read = fs::File::open(path_buf(path)).and_then(|mut file| file.read(&mut head)).unwrap_or(0);
    read > 0 && charset::is_text(&head[..read])
}

pub fn inspect(folder: &WorkerPath) -> InspectedFolder {
    let folder = path_buf(folder);
    let state = match fs::read_dir(&folder) {
        Ok(mut entries) => match entries.next() {
            Some(_) => FolderState::NotEmpty,
            None => FolderState::Empty,
        },
        Err(_) if folder.is_dir() => FolderState::Unreadable,
        Err(error) if error.kind() == ErrorKind::NotADirectory || folder.exists() => FolderState::NotAFolder,
        Err(_) => FolderState::Missing,
    };
    let real_path = dunce::canonicalize(&folder).ok().map(|path| WorkerPath::of_this_computer(&path));
    InspectedFolder { state, is_writable: is_writable(&folder), real_path }
}

fn is_writable(folder: &Path) -> bool {
    #[cfg(unix)]
    return rustix::fs::access(folder, rustix::fs::Access::WRITE_OK).is_ok();
    // A folder's attribute says nothing there (`WindowsFileSystemProvider.checkAccess`).
    #[cfg(not(unix))]
    return folder.is_dir();
}

pub fn describe(path: &WorkerPath) -> Option<FileDescription> {
    let file = fs::metadata(path_buf(path)).ok().filter(|metadata| !metadata.is_dir())?;
    Some(FileDescription { size: file.len(), modified: file.modified().ok()?, created: file.created().ok() })
}

pub fn read_above(request: &ReadFilesAbove) -> Vec<FileAbove> {
    let path = path_buf(&request.path);
    let read = |folder: &Path| {
        let file = folder.join(&request.name);
        file.is_file().then(|| FileAbove { folder: WorkerPath::of_this_computer(folder), content: fs::read(file).ok() })
    };
    path.ancestors().skip(1).filter_map(read).collect()
}

pub fn look_around(path: &WorkerPath) -> PathSurroundings {
    let around = Surroundings::of(&path_buf(path));
    let folders = around.folders.into_iter().map(|listed| {
        let children = listed.children.into_iter();
        let child = |child: jolt_util::path_lookup::Child| FolderChild {
            name: child.name.into_os_string().into(),
            is_folder: child.is_folder,
            is_hidden: child.is_hidden,
        };
        ListedFolder { folder: listed.folder.on_machine(), children: children.map(child).collect() }
    });
    PathSurroundings { closest: around.closest.on_machine(), is_folder: around.is_folder, folders: folders.collect() }
}

pub fn referenced(request: &FindReferencedFiles) -> Vec<ReferencedFile> {
    let folder = |start: &ReferenceStart| match start {
        ReferenceStart::Folder(folder) => Some(path_buf(folder)),
        ReferenceStart::Home => std::env::home_dir(),
        ReferenceStart::Variable(name) => std::env::var_os(name).map(Into::into),
    };
    let starts = request.starts.iter().filter_map(folder);
    let files = starts.flat_map(|start| references::files_at(&start, &request.path, request.with_pictures));
    let file = |file: references::ReferencedFile| ReferencedFile {
        path: file.path.on_machine(),
        is_folder: file.is_folder,
        picture: file.picture.map(size),
    };
    files.map(file).collect()
}

fn size((width, height): (u32, u32)) -> PictureSize {
    PictureSize { width, height }
}

pub fn measure(path: &WorkerPath) -> MeasuredPicture {
    MeasuredPicture { size: references::picture_size(&path_buf(path)).map(size) }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;
    use jolt_protocol::{
        CheckTextFiles, DescribeFile, GitSigning, InspectFolders, LookAroundPath, MeasurePictures, OverwriteFile, ReadGitSigning,
    };

    use super::*;
    use crate::tests::{on_worker, with_worker};

    /// A picture of 3 × 2 pixels, as far as its size is read.
    const PICTURE: &[u8] = b"GIF89a\x03\0\x02\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x03\0\x02\0\0\x02\x02\x84\x51\0;";

    #[test]
    fn what_there_is_at_a_path() {
        with_worker(|client, root| {
            let path = |name: &str| on_worker(&root.join(name));
            fs::create_dir_all(root.join("a/b")).unwrap();
            fs::write(root.join("a/text"), "text").unwrap();
            fs::write(root.join("a/bytes"), [0, 1, 2, 0xff, 0]).unwrap();
            fs::write(root.join("a/picture.gif"), PICTURE).unwrap();

            let paths = vec![path("a/text"), path("a/bytes"), path("a/none")];
            assert_eq!(block_on(client.ask(CheckTextFiles { paths })).unwrap(), [true, false, false]);

            let folders = vec![path("none"), path("a/b"), path("a"), path("a/text")];
            let inspected = block_on(client.ask(InspectFolders { folders })).unwrap();
            let states: Vec<_> = inspected.iter().map(|folder| folder.state).collect();
            assert_eq!(states, [FolderState::Missing, FolderState::Empty, FolderState::NotEmpty, FolderState::NotAFolder]);
            assert!(inspected[1].is_writable && inspected[1].real_path.is_some());

            let described = block_on(client.ask(DescribeFile { path: path("a/text") })).unwrap().unwrap();
            let modified = fs::metadata(root.join("a/text")).unwrap().modified().unwrap();
            // Times have milliseconds.
            assert!(described.size == 4 && modified.duration_since(described.modified).unwrap().as_millis() == 0);
            assert_eq!(block_on(client.ask(DescribeFile { path: path("a/none") })).unwrap(), None);

            let around = block_on(client.ask(LookAroundPath { path: path("a/b/none/x") })).unwrap();
            assert_eq!((around.closest, around.is_folder, around.folders.len()), (path("a/b"), true, 3));
            let mut children: Vec<_> = around.folders[1].children.iter().map(|child| (child.name.clone(), child.is_folder)).collect();
            children.sort();
            let child = |name: &str, is_folder| (name.into(), is_folder);
            assert_eq!(children, [child("b", true), child("bytes", false), child("picture.gif", false), child("text", false)]);

            let measured = block_on(client.ask(MeasurePictures { paths: vec![path("a/picture.gif"), path("a/text")] })).unwrap();
            let sizes: Vec<_> = measured.into_iter().map(|picture| picture.size).collect();
            assert_eq!(sizes, [Some(PictureSize { width: 3, height: 2 }), None]);
            let starts = vec![ReferenceStart::Folder(path("none")), ReferenceStart::Folder(on_worker(root))];
            let mut found = block_on(client.ask(FindReferencedFiles { starts, path: "./a/".into(), with_pictures: true })).unwrap();
            found.sort_by_key(|file| crate::path_buf(&file.path));
            let found: Vec<_> = found.into_iter().map(|file| (file.path, file.is_folder, file.picture)).collect();
            let file = |name: &str| (path(name), false, None);
            assert_eq!(found, [(path("a/b"), true, None), file("a/bytes"), (path("a/picture.gif"), false, sizes[0]), file("a/text")]);

            for setting in [["commit.gpgsign", "Yes"], ["user.signingkey", "key"]] {
                let set = std::process::Command::new("git").current_dir(root).arg("config").args(setting).status().unwrap();
                assert!(set.success());
            }
            let signing = block_on(client.ask(ReadGitSigning { folder: path("a") })).unwrap();
            assert_eq!(signing, Some(GitSigning { is_on: true, key: Some("key".into()) }));
            let elsewhere = tempfile::tempdir().unwrap();
            assert_eq!(block_on(client.ask(ReadGitSigning { folder: on_worker(elsewhere.path()) })).unwrap(), None);
        });
    }

    #[test]
    fn a_file_is_overwritten_and_those_above_are_read() {
        with_worker(|client, root| {
            let path = |name: &str| on_worker(&root.join(name));
            let write = |name: &str, content: &str| {
                let request = OverwriteFile { path: path(name), content: content.into() };
                block_on(client.ask(request)).unwrap()
            };
            assert_eq!(write("new/folder/.settings", "one"), Ok(()));
            assert_eq!(write("new/folder/.settings", "two"), Ok(()));
            assert_eq!(write(".settings", "top"), Ok(()));
            assert!(write("new", "a folder").is_err());
            let above = block_on(client.ask(ReadFilesAbove { path: path("new/folder/file"), name: ".settings".into() })).unwrap();
            let above: Vec<_> = above.into_iter().map(|file| (file.folder, file.content.unwrap())).collect();
            assert_eq!(above[..2], [(path("new/folder"), b"two".to_vec()), (on_worker(root), b"top".to_vec())]);
        });
    }
}
