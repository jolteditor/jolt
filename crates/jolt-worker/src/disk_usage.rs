//! How much of the disk folders take.

use std::path::{Path, PathBuf};

use jolt_git::Progress;

/// How much of the disk the files in `folder` take, without the `others` in it. None if it is cancelled.
pub(crate) fn size_of(folder: &Path, others: &[PathBuf], progress: &Progress) -> Option<u64> {
    let mut folders = vec![folder.to_owned()];
    let mut size = 0;
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            if progress.is_cancelled() {
                return None;
            }
            // A link's own, not that of what it leads to.
            let Ok(metadata) = entry.metadata() else { continue };
            if !metadata.is_dir() {
                size += taken(&metadata);
            } else if others.is_empty() || !others.contains(&entry.path()) {
                folders.push(entry.path());
            }
        }
    }
    Some(size)
}

#[cfg(unix)]
fn taken(metadata: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt as _;
    // Of this size on every system.
    const BLOCK: u64 = 512;
    metadata.blocks() * BLOCK
}

#[cfg(not(unix))]
fn taken(metadata: &std::fs::Metadata) -> u64 {
    metadata.len()
}

#[cfg(test)]
#[test]
fn the_size_leaves_out_other_worktrees() {
    let folder = tempfile::tempdir().expect("a folder");
    let write = |name: &str, size: usize| {
        let path = folder.path().join(name);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("it is made");
        std::fs::write(path, vec![1; size]).expect("it is written");
    };
    write("a/b.txt", 300_000);
    write("c.txt", 100_000);
    write("other/d.txt", 800_000);
    let size = |others: &[&str], is_cancelled: bool| {
        let others: Vec<_> = others.iter().map(|name| folder.path().join(name)).collect();
        let progress = Progress::default();
        if is_cancelled {
            progress.cancel();
        }
        size_of(folder.path(), &others, &progress)
    };
    let is_about = |size: Option<u64>, all: u64| size.is_some_and(|size| (all..all + 50_000).contains(&size));
    assert!(is_about(size(&["other"], false), 400_000));
    assert!(is_about(size(&[], false), 1_200_000));
    assert_eq!(size(&[], true), None);
}
