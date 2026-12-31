// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/editor-ui-api/src/com/intellij/openapi/vcs/FileStatus.java
// - platform/editor-ui-api/src/com/intellij/openapi/vcs/FileStatusManager.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/impl/FileStatusManagerImpl.kt
// - platform/vcs-impl/src/com/intellij/openapi/vcs/changes/AffectedPathSet.java

//! What version control says of files, for the views that color them by it: the Project view, editor tabs, lists of files.

use std::collections::{HashMap, HashSet};

use gpui::{App, Hsla};
use jolt_git::FileStatus;
use jolt_settings::vcs_configuration::{self, VcsOption};
use jolt_ui::{ActiveTheme as _, Theme};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

/// `FileStatus`, of a file that isn't as in the last commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PathStatus {
    Changed(FileStatus),
    /// `FileStatus.UNKNOWN`.
    Unversioned,
    Ignored,
}

impl From<FileStatus> for PathStatus {
    fn from(status: FileStatus) -> Self {
        Self::Changed(status)
    }
}

/// A change's status, or none for an unversioned file.
impl From<Option<FileStatus>> for PathStatus {
    fn from(status: Option<FileStatus>) -> Self {
        status.map_or(Self::Unversioned, Self::Changed)
    }
}

impl PathStatus {
    /// `getColorKey`, with the color of the scheme "Dark" where a scheme has none.
    fn color_key(self) -> (&'static str, u32) {
        match self {
            Self::Changed(FileStatus::Modified) => ("FILESTATUS_MODIFIED", 0x6C95EB),
            Self::Changed(FileStatus::Added) => ("FILESTATUS_ADDED", 0x5FB865),
            Self::Changed(FileStatus::Deleted) => ("FILESTATUS_DELETED", 0x6F737A),
            Self::Changed(FileStatus::Conflict) => ("FILESTATUS_MERGED_WITH_CONFLICTS", 0xDB5C5C),
            Self::Unversioned => ("FILESTATUS_UNKNOWN", 0xD1675A),
            Self::Ignored => ("FILESTATUS_IDEA_FILESTATUS_IGNORED", 0x848504),
        }
    }
}

/// `FileStatusManager`: the statuses of the project's files by absolute path.
#[derive(Default)]
pub(crate) struct FileStatuses {
    project: MachinePathBuf,
    files: HashMap<MachinePathBuf, PathStatus>,
    /// Ignored files, and ignored folders without what is in them.
    ignored: HashSet<MachinePathBuf>,
    /// `AffectedPathSet`: the folders with changed files, and with changed files at any depth.
    direct_parents: HashSet<MachinePathBuf>,
    all_parents: HashSet<MachinePathBuf>,
}

impl gpui::Global for FileStatuses {}

impl FileStatuses {
    /// Those of a project's files. `moved` are the old paths of changed ones.
    pub fn new(
        project: MachinePathBuf,
        files: impl IntoIterator<Item = (MachinePathBuf, PathStatus)>,
        moved: impl IntoIterator<Item = MachinePathBuf>,
        ignored: impl IntoIterator<Item = MachinePathBuf>,
    ) -> Self {
        let files: HashMap<_, _> = files.into_iter().collect();
        let mut statuses = Self { project, ignored: ignored.into_iter().collect(), ..Self::default() };
        let changed = files.iter().filter(|(_, status)| matches!(status, PathStatus::Changed(_))).map(|(path, _)| path.clone());
        for path in changed.chain(moved) {
            let Some(parent) = path.parent() else { continue };
            statuses.direct_parents.insert(parent.to_owned());
            for parent in parent.ancestors() {
                if !statuses.all_parents.insert(parent.to_owned()) {
                    break;
                }
            }
        }
        Self { files, ..statuses }
    }

    /// `getStatus`: none for a file that isn't changed, or that isn't in a repository.
    pub fn of(path: &MachinePath, cx: &App) -> Option<PathStatus> {
        let statuses = cx.try_global::<Self>()?;
        let ignored = || path.ancestors().any(|path| statuses.ignored.contains(path)).then_some(PathStatus::Ignored);
        statuses.files.get(path).copied().or_else(ignored)
    }

    /// Whether a file is changed, neither unversioned nor ignored.
    pub fn is_changed(path: &MachinePath, cx: &App) -> bool {
        matches!(Self::of(path, cx), Some(PathStatus::Changed(_)))
    }

    /// The changed files.
    pub fn changed(cx: &App) -> impl Iterator<Item = &MachinePath> {
        let files = cx.try_global::<Self>().into_iter().flat_map(|statuses| &statuses.files);
        files.filter(|(_, status)| matches!(status, PathStatus::Changed(_))).map(|(path, _)| path.as_path())
    }

    /// The color of a file's status (`FileStatus.getColor`), if it has one.
    pub fn color(path: &MachinePath, cx: &App) -> Option<Hsla> {
        Self::of(path, cx).map(|status| status_color(status, cx.theme()))
    }

    /// `AbstractTreeNode.getFileStatusColor` of a folder: one with changed files has its own color if the settings say so
    /// (`getRecursiveStatus`).
    pub fn folder_color(path: &MachinePath, cx: &App) -> Option<Hsla> {
        if let Some(color) = Self::color(path, cx) {
            return Some(color);
        }
        let statuses = cx.try_global::<Self>().filter(|statuses| statuses.all_parents.contains(path))?;
        if !vcs_configuration::is_on(&statuses.project, VcsOption::ShowsDirtyFolders) {
            return None;
        }
        let is_direct = statuses.direct_parents.contains(path);
        let key = if is_direct { "FILESTATUS_NOT_CHANGED_IMMEDIATE" } else { "FILESTATUS_NOT_CHANGED_RECURSIVE" };
        cx.theme().ui_scheme().color(key).map(jolt_ui::hsla)
    }
}

/// `FileStatus.getColor`: the scheme's `FILESTATUS_*` colors.
pub(crate) fn status_color(status: impl Into<PathStatus>, theme: &Theme) -> Hsla {
    let (key, fallback) = status.into().color_key();
    theme.ui_scheme().color(key).map_or_else(|| gpui::rgb(fallback).into(), jolt_ui::hsla)
}

/// The color in the scheme "Dark", for a dark toolbar in a light theme.
pub(crate) fn dark_status_color(status: PathStatus) -> Hsla {
    static DARK: std::sync::LazyLock<Option<jolt_theme::EditorColorsScheme>> =
        std::sync::LazyLock::new(|| jolt_theme::load_editor_scheme("Dark", jolt_theme::Os::current()).ok());
    let (key, fallback) = status.color_key();
    DARK.as_ref().and_then(|scheme| scheme.color(key)).map_or_else(|| gpui::rgb(fallback).into(), jolt_ui::hsla)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn knows_what_is_under_ignored_and_changed_folders(cx: &mut gpui::TestAppContext) {
        let at = |path: &str| MachinePathBuf::from("/project").join(path);
        let changed =
            [("src/deep/one", FileStatus::Modified.into()), ("top", FileStatus::Added.into()), ("new/file", PathStatus::Unversioned)];
        let changed = changed.map(|(path, status)| (at(path), status));
        let statuses = FileStatuses::new(at(""), changed, [at("old/place")], [at("target"), at("src/deep/log")]);
        let sorted = |folders: &HashSet<MachinePathBuf>| {
            let mut folders: Vec<_> =
                folders.iter().filter_map(|path| path.strip_prefix("/project").ok()).map(MachinePath::to_owned).collect();
            folders.sort();
            folders
        };
        let paths = |paths: &[&str]| paths.iter().map(MachinePathBuf::from).collect::<Vec<_>>();
        assert_eq!(sorted(&statuses.direct_parents), paths(&["", "old", "src/deep"]));
        assert_eq!(sorted(&statuses.all_parents), paths(&["", "old", "src", "src/deep"]));
        cx.update(|cx| {
            cx.set_global(statuses);
            let of = |path: &str| FileStatuses::of(&at(path), cx);
            assert_eq!(of("src/deep/one"), Some(PathStatus::Changed(FileStatus::Modified)));
            assert_eq!(of("new/file"), Some(PathStatus::Unversioned));
            assert_eq!((of("target"), of("target/debug/x"), of("src/deep/log")), [Some(PathStatus::Ignored); 3].into());
            assert_eq!((of("src/deep"), of("src/other"), of("new")), (None, None, None));
            assert!(FileStatuses::is_changed(&at("top"), cx) && !FileStatuses::is_changed(&at("new/file"), cx));
            assert_eq!(FileStatuses::changed(cx).count(), 2);
        });
    }
}
