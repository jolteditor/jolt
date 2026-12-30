// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/util/DeleteHandler.java
// - platform/platform-util-io/src/com/intellij/util/io/TrashBin.java

//! The system's trash.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// `TrashBin.createCanMoveToTrashCheck`: whether every file is on the home folder's volume.
pub fn can_move_to_trash(paths: &[PathBuf]) -> bool {
    #[cfg(unix)]
    let volume = |path: &Path| std::os::unix::fs::MetadataExt::dev(&fs::symlink_metadata(path).ok()?).into();
    #[cfg(not(unix))]
    let volume = |path: &Path| path.canonicalize().ok()?.components().next().map(|drive| drive.as_os_str().to_owned());
    let home = std::env::home_dir().and_then(|home| volume(&home));
    let mut checked = HashMap::new();
    home.is_some()
        && paths.iter().all(|path| {
            // A folder and a link have a volume of their own, a plain file its folder's.
            let is_file = fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file());
            let place = path.parent().filter(|_| is_file).unwrap_or(path);
            *checked.entry(place.to_owned()).or_insert_with(|| volume(place) == home)
        })
}

/// The folder that a test instance has for the system's trash.
static TEST_TRASH: OnceLock<PathBuf> = OnceLock::new();

/// Moves deleted files to `folder`, which must be on their volume, and leaves the system's trash alone: for test instances.
pub fn use_test_trash(folder: PathBuf) {
    TEST_TRASH.set(folder).ok();
}

/// `DeleteHandler.deletePsiElement` for a file: to the system's trash (`GeneralSettings.isDeletingToBin`, on by default), or
/// deleted where there is none.
pub fn delete(path: &Path) {
    if let Some(trash) = TEST_TRASH.get() {
        let number = fs::read_dir(trash).map_or(0, |entries| entries.count());
        let place = trash.join(format!("{number}-{}", path.file_name().unwrap_or_default().to_string_lossy()));
        if let Err(error) = fs::create_dir_all(trash).and_then(|()| fs::rename(path, place)) {
            log::error!("cannot move {} to {}: {error}", path.display(), trash.display());
        }
        return;
    }
    if let Err(error) = context().delete(path) {
        log::warn!("cannot move {} to the trash ({error}); deleting it", path.display());
        let result = if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
        if let Err(error) = result {
            log::error!("cannot delete {}: {error}", path.display());
        }
    }
}

/// The system's trash (`TrashBin`: `java.awt.Desktop.moveToTrash`, which on macOS asks
/// `NSFileManager`, not Finder, whose automation needs the user's leave).
fn context() -> trash::TrashContext {
    #[allow(unused_mut)]
    let mut context = trash::TrashContext::default();
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        context.set_delete_method(DeleteMethod::NsFileManager);
    }
    context
}
