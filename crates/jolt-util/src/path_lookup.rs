// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/fileChooser/ex/FileTextFieldImpl.java
// - platform/platform-impl/src/com/intellij/openapi/fileChooser/ex/LocalFsFinder.java

//! What there is at a path that is being typed, and around it.

use std::path::Path;

use crate::machine_path::{MachinePath, MachinePathBuf};

/// What a path can go on with.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Surroundings {
    /// The path, or what is there of the folders that it is in (`getClosestParent`).
    pub closest: MachinePathBuf,
    pub is_folder: bool,
    /// What the closest one has if it is a folder, and what the two folders have that it is in.
    pub folders: Vec<ListedFolder>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedFolder {
    pub folder: MachinePathBuf,
    pub children: Vec<Child>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Child {
    pub name: MachinePathBuf,
    pub is_folder: bool,
    /// `FileElement.isFileHidden`.
    pub is_hidden: bool,
}

impl Surroundings {
    pub fn of(path: &Path) -> Self {
        let closest = path.ancestors().find(|path| path.exists()).unwrap_or(path);
        let is_folder = closest.is_dir();
        let listed = closest.ancestors().take(3).skip(usize::from(!is_folder));
        Self { closest: closest.into(), is_folder, folders: listed.filter_map(ListedFolder::of).collect() }
    }

    /// What a folder has, if it is one of those.
    pub fn children(&self, folder: &MachinePath) -> &[Child] {
        self.folders.iter().find(|listed| listed.folder == folder).map_or(&[], |listed| &listed.children)
    }

    /// The closest folder.
    pub fn closest_folder(&self) -> Option<&MachinePath> {
        if self.is_folder { Some(&self.closest) } else { self.folders.first().map(|listed| listed.folder.as_path()) }
    }
}

impl ListedFolder {
    fn of(folder: &Path) -> Option<Self> {
        let child = |entry: std::fs::DirEntry| {
            // Of what a link leads to, which has to be there.
            let attributes = std::fs::metadata(entry.path()).ok()?;
            let name = MachinePathBuf::from(entry.file_name());
            Some(Child { is_folder: attributes.is_dir(), is_hidden: is_hidden(&name, &attributes), name })
        };
        let children = std::fs::read_dir(folder).ok()?.flatten().filter_map(child).collect();
        Some(Self { folder: folder.into(), children })
    }
}

fn is_hidden(_name: &MachinePath, _attributes: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        const FILE_ATTRIBUTE_HIDDEN: u32 = 2;
        return std::os::windows::fs::MetadataExt::file_attributes(_attributes) & FILE_ATTRIBUTE_HIDDEN != 0;
    }
    #[cfg(not(windows))]
    _name.as_os_str().as_encoded_bytes().starts_with(b".")
}
