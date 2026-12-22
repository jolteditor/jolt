//! Work over many files on several threads, for searches off the main thread.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};

/// The items a thread takes at a time, between looks at whether the work is cancelled.
const BATCH: usize = 64;
const MAX_THREADS: usize = 8;

/// Leaves the machine two threads for everything else.
fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |count| count.get().saturating_sub(2).clamp(1, MAX_THREADS))
}

/// What `f` makes of each item, in the items' order. Once `cancel` is set the rest are left out.
pub(crate) fn filter_map<T: Sync, R: Send>(items: &[T], cancel: &AtomicBool, f: impl Fn(usize, &T) -> Option<R> + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let work = || {
        let mut found = Vec::new();
        while !cancel.load(Ordering::Relaxed) {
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

/// The files under `root`, sorted; hidden files and folders, links and the folders and files in
/// `excluded` are left out.
pub(crate) fn walk_files(root: &Path, excluded: &[PathBuf]) -> Vec<PathBuf> {
    /// The folders to read, and how many are being read, which may add some.
    struct Queue {
        folders: Vec<PathBuf>,
        reading: usize,
    }
    let queue = Mutex::new(Queue { folders: vec![root.to_path_buf()], reading: 0 });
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
        while let Some(folder) = next() {
            let mut folders = Vec::new();
            for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                if entry.file_name().as_encoded_bytes().starts_with(b".") {
                    continue;
                }
                let Ok(kind) = entry.file_type() else { continue };
                let path = entry.path();
                if kind.is_symlink() || excluded.contains(&path) {
                    continue;
                }
                if kind.is_dir() { folders.push(path) } else { files.push(path) }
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
        let even = |_, item: &usize| (item % 2 == 0).then_some(*item);
        assert_eq!(filter_map(&items, &AtomicBool::new(false), even), (0..1000).step_by(2).collect::<Vec<_>>());
        assert_eq!(filter_map(&items, &AtomicBool::new(true), even), Vec::<usize>::new());
        assert_eq!(filter_map(&[] as &[usize], &AtomicBool::new(false), even), Vec::<usize>::new());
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
        assert_eq!(walk_files(&root, &[]), ["a/b/c/three", "a/two", "one"].map(|file| root.join(file)));
        assert_eq!(walk_files(&root, &[root.join("a/b"), root.join("one")]), [root.join("a/two")]);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
