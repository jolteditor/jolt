//! Work over many files on several threads, for searches.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use jolt_git::Progress;

use crate::exclusions::{Exclusions, FILE_NAME, Rules};

/// The items a thread takes at a time, between looks at whether the work is cancelled.
const BATCH: usize = 64;
const MAX_THREADS: usize = 8;

/// Leaves the machine two threads for everything else.
fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |count| count.get().saturating_sub(2).clamp(1, MAX_THREADS))
}

/// What `f` makes of each item, in the items' order. Once it is cancelled the rest are left out.
pub fn filter_map<T: Sync, R: Send>(items: &[T], progress: &Progress, f: impl Fn(usize, &T) -> Option<R> + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let work = || {
        let mut found = Vec::new();
        while !progress.is_cancelled() {
            let start = next.fetch_add(BATCH, Ordering::Relaxed);
            let Some(batch) = items.get(start..items.len().min(start.saturating_add(BATCH))).filter(|batch| !batch.is_empty()) else {
                break;
            };
            found.extend(batch.iter().enumerate().filter_map(|(index, item)| Some((start + index, f(start + index, item)?))));
        }
        found
    };
    let threads = threads().min(items.len().div_ceil(BATCH));
    let mut found: Vec<(usize, R)> = if threads <= 1 {
        work()
    } else {
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
            workers.into_iter().flat_map(|worker| worker.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))).collect()
        })
    };
    found.sort_unstable_by_key(|(index, _)| *index);
    found.into_iter().map(|(_, found)| found).collect()
}

/// The files under `root`, sorted; hidden files and folders, links and what `exclusions` exclude
/// are left out.
pub fn walk_files(root: &Path, exclusions: Option<&Exclusions>) -> Vec<PathBuf> {
    /// The folders to read, and how many are being read, which may add some.
    struct Queue<'a> {
        /// With the rules of the folders they are in.
        folders: Vec<(PathBuf, Option<Arc<Rules<'a>>>)>,
        reading: usize,
    }
    let queue = Mutex::new(Queue { folders: vec![(root.to_path_buf(), None)], reading: 0 });
    let changed = Condvar::new();
    let lock = || queue.lock().unwrap_or_else(PoisonError::into_inner);
    let next = || {
        let mut queue = lock();
        loop {
            if let Some(folder) = queue.folders.pop() {
                queue.reading += 1;
                return Some(folder);
            }
            if queue.reading == 0 {
                return None;
            }
            queue = changed.wait(queue).unwrap_or_else(PoisonError::into_inner);
        }
    };
    let work = || {
        let mut files = Vec::new();
        while let Some((folder, above)) = next() {
            let mut folders = Vec::new();
            let entries: Vec<_> = std::fs::read_dir(&folder).into_iter().flatten().flatten().collect();
            let rules = exclusions.map(|exclusions| {
                let has_file = || entries.iter().any(|entry| entry.file_name() == FILE_NAME);
                Arc::new(above.map_or_else(|| exclusions.rules(&folder), |above| above.below(&folder, has_file())))
            });
            for entry in entries {
                if entry.file_name().as_encoded_bytes().starts_with(b".") {
                    continue;
                }
                let Ok(kind) = entry.file_type() else { continue };
                let path = entry.path();
                if kind.is_symlink() || rules.as_ref().is_some_and(|rules| rules.exclude(&path, kind.is_dir())) {
                    continue;
                }
                if kind.is_dir() { folders.push((path, rules.clone())) } else { files.push(path) }
            }
            let mut queue = lock();
            queue.folders.append(&mut folders);
            queue.reading -= 1;
            drop(queue);
            changed.notify_all();
        }
        files.sort_unstable();
        files
    };
    let mut files: Vec<PathBuf> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads()).map(|_| scope.spawn(work)).collect();
        workers.into_iter().flat_map(|worker| worker.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))).collect()
    });
    // The stable sort only merges the threads' sorted runs.
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_items_order_and_stops_when_cancelled() {
        let items: Vec<usize> = (0..1000).collect();
        let cancelled = Progress::default();
        cancelled.cancel();
        let even = |_, item: &usize| (item % 2 == 0).then_some(*item);
        assert_eq!(filter_map(&items, &Progress::default(), even), (0..1000).step_by(2).collect::<Vec<_>>());
        assert_eq!(filter_map(&items, &cancelled, even), Vec::<usize>::new());
        assert_eq!(filter_map(&[] as &[usize], &Progress::default(), even), Vec::<usize>::new());
    }

    #[test]
    fn walks_into_folders_but_not_hidden_ones() {
        let root = std::env::temp_dir().join(format!("jolt-walk-{}", std::process::id()));
        for folder in ["a/b/c", ".hidden"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        for file in ["one", "a/two", "a/b/c/three", ".four", ".hidden/five"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        assert_eq!(walk_files(&root, None), ["a/b/c/three", "a/two", "one"].map(|file| root.join(file)));
        let exclusions = Exclusions::new(&root, vec![root.join("a/b"), root.join("one")], Vec::new());
        assert_eq!(walk_files(&root, Some(&exclusions)), [root.join("a/two")]);
        // A folder's own file adds to the ones above it.
        std::fs::write(root.join("a/b/.analysisignore"), "/c/three\n").unwrap();
        std::fs::write(root.join(".analysisignore"), "/a/two\n").unwrap();
        assert_eq!(walk_files(&root, Some(&Exclusions::new(&root, Vec::new(), Vec::new()))), [root.join("one")]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
