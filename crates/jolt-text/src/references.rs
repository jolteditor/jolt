// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/analysis-impl/src/com/intellij/psi/impl/source/resolve/reference/impl/providers/FileReferenceCompletionImpl.java
// - images/src/org/intellij/images/completion/ImageLookupInfoProvider.java

//! The files that a path in a text can name.

use std::path::{Path, PathBuf};

use jolt_util::machine_path::MachinePathBuf;

/// `ImageFileTypeManager`'s that have a size of their own.
const SIZED_PICTURES: &[&str] = &["png", "jpg", "jpeg", "gif", "bmp", "ico", "webp", "avif"];

pub struct ReferencedFile {
    pub path: MachinePathBuf,
    pub is_folder: bool,
    /// The width and height of a picture.
    pub picture: Option<(u32, u32)>,
}

/// `getFileReferenceCompletionVariants`: what is in the folder that `path` leads to from `start`.
pub fn files_at(start: &Path, path: &str, with_pictures: bool) -> Vec<ReferencedFile> {
    let entries = folder_at(start, path).and_then(|folder| std::fs::read_dir(folder).ok());
    let file = |path: PathBuf| {
        let is_folder = path.is_dir();
        let picture = if with_pictures && !is_folder { picture_size(&path) } else { None };
        ReferencedFile { path: path.into(), is_folder, picture }
    };
    entries.into_iter().flatten().flatten().map(|entry| file(entry.path())).collect()
}

/// The folder that `path` leads to from another. Its names have to be written as the folders are called, on file systems that
/// ignore the case too.
fn folder_at(from: &Path, path: &str) -> Option<PathBuf> {
    let mut folder = from.to_owned();
    for name in path.split('/').filter(|name| !name.is_empty() && *name != ".") {
        if name == ".." {
            folder = folder.parent()?.to_owned();
            continue;
        }
        let mut names = std::fs::read_dir(&folder).ok()?.flatten().map(|entry| entry.file_name());
        let found = names.find(|found| found.to_string_lossy() == name)?;
        folder.push(found);
    }
    folder.is_dir().then_some(folder)
}

/// `ImageLookupInfoProvider`: a picture's size.
pub fn picture_size(path: &Path) -> Option<(u32, u32)> {
    let extension = path.extension()?.to_string_lossy().to_lowercase();
    if !SIZED_PICTURES.contains(&extension.as_str()) {
        return None;
    }
    image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_dimensions().ok()
}
