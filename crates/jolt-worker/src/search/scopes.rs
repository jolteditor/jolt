//! The files that a search goes through.

use std::collections::{HashSet, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use jolt_git::Repository;
use jolt_protocol::{CheckSearchScope, FindSharedNames, SearchScope, SearchedFiles, WorkerPath};

use crate::exclusions::Exclusions;
use crate::folders::read_exclusions;
use crate::{parallel, path_buf, path_bufs};

pub struct Scope {
    /// The folder that is searched.
    pub folder: PathBuf,
    pub project: PathBuf,
    pub files: SearchedFiles,
    default_exclusions: Vec<String>,
    listing: Option<u64>,
}

impl Scope {
    pub fn of(scope: &SearchScope) -> Self {
        Self {
            folder: path_buf(&scope.folder),
            project: path_buf(&scope.project),
            files: scope.files.clone(),
            default_exclusions: scope.default_exclusions.clone(),
            listing: scope.listing,
        }
    }

    pub fn exclusions(&self) -> Exclusions {
        read_exclusions(&self.project, self.default_exclusions.clone())
    }

    /// Whether only changed lines count.
    pub fn is_of_changed_lines(&self) -> bool {
        matches!(self.files, SearchedFiles::ChangedLines { .. })
    }

    /// Its files, sorted. What the project excludes is in no scope (IntelliJ doesn't index it), but for a folder in it.
    fn list(&self) -> Vec<PathBuf> {
        let mut files = self.found();
        files.sort_unstable();
        files.dedup();
        files
    }

    fn found(&self) -> Vec<PathBuf> {
        let folder = &self.folder;
        let is_included = |exclusions: &Exclusions, path: &Path| !exclusions.is_excluded(path, false);
        match &self.files {
            SearchedFiles::These { paths } => path_bufs(paths),
            SearchedFiles::ChangedLines { file: Some(file) } => vec![path_buf(file)],
            SearchedFiles::Changed | SearchedFiles::ChangedLines { file: None } => {
                let Some(repository) = Repository::discover(folder) else { return Vec::new() };
                let changes = repository.status(false).map(|status| status.changes).unwrap_or_default();
                let files = changes.into_iter().map(|change| repository.root().join(change.path));
                files.filter(|file| file.starts_with(folder) && file.is_file()).collect()
            }
            SearchedFiles::Tracked => {
                let Some(repository) = Repository::discover(folder) else { return Vec::new() };
                let exclusions = self.exclusions();
                let files = repository.tracked_files(folder).unwrap_or_default().into_iter().map(|path| repository.root().join(path));
                files.filter(|path| is_included(&exclusions, path)).collect()
            }
            SearchedFiles::Everything => {
                // The walk leaves hidden folders out, and the project's files may be in one.
                let is_hidden = |path: &PathBuf| {
                    let below = path.strip_prefix(folder).unwrap_or(path);
                    below.components().any(|part| part.as_os_str().as_encoded_bytes().starts_with(b"."))
                };
                let exclusions = self.exclusions();
                let mut files = parallel::walk_files(folder, Some(&exclusions));
                files.extend(project_files(folder).into_iter().filter(|path| is_hidden(path) && is_included(&exclusions, path)));
                files
            }
            SearchedFiles::Directory => {
                let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
                entries.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file())).map(|entry| entry.path()).collect()
            }
            SearchedFiles::Project | SearchedFiles::Subdirectories => {
                let mut files = project_files(folder);
                if files.is_empty() && self.files == SearchedFiles::Subdirectories {
                    files = parallel::walk_files(folder, None);
                }
                let exclusions = self.exclusions();
                if !exclusions.is_excluded(folder, true) {
                    files.retain(|path| is_included(&exclusions, path));
                }
                files
            }
        }
    }

    /// Whether an open file under the folder is searched, whatever is listed (a new file too).
    pub fn takes_open(&self, path: &Path, listed: &[PathBuf]) -> bool {
        match self.files {
            SearchedFiles::Project | SearchedFiles::Everything | SearchedFiles::Subdirectories => path.starts_with(&self.folder),
            SearchedFiles::Directory => path.parent() == Some(&self.folder),
            _ => listed.iter().any(|file| file == path),
        }
    }

    /// `SearchScope.contains`, for paths that needn't be the project's.
    pub fn filter(&self, listings: &Listings) -> Box<dyn Fn(&Path) -> bool> {
        match &self.files {
            // The libraries' files too.
            SearchedFiles::Everything => Box::new(|_| true),
            SearchedFiles::Project => {
                let (exclusions, project) = (self.exclusions(), self.project.clone());
                Box::new(move |path| path.starts_with(&project) && !exclusions.is_excluded(path, false))
            }
            _ => {
                let files: HashSet<PathBuf> = listings.files(self).iter().cloned().collect();
                Box::new(move |path| files.contains(path))
            }
        }
    }
}

/// The files in a folder that git tracks or doesn't ignore, or, outside a repository, every file under it but in hidden folders.
fn project_files(folder: &Path) -> Vec<PathBuf> {
    let of_git = |repository: Repository| {
        let files = repository.project_files(folder).ok()?;
        Some(files.into_iter().map(|path| repository.root().join(path)).collect())
    };
    Repository::discover(folder).and_then(of_git).unwrap_or_else(|| parallel::walk_files(folder, None))
}

/// The files of the scopes that were searched last.
#[derive(Default)]
pub struct Listings {
    kept: Mutex<VecDeque<Listing>>,
}

struct Listing {
    number: u64,
    folder: PathBuf,
    scope: SearchedFiles,
    files: Arc<OnceLock<Arc<Vec<PathBuf>>>>,
}

/// How many are kept. A popup has few scopes that are searched in turn.
const MOST_KEPT: usize = 4;

impl Listings {
    /// Sorted. Those of a scope with a number are listed once, even if several ask at the same time.
    pub fn files(&self, scope: &Scope) -> Arc<Vec<PathBuf>> {
        let Some(number) = scope.listing else { return Arc::new(scope.list()) };
        let files = {
            let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
            let is_it = |kept: &Listing| kept.number == number && kept.folder == scope.folder && kept.scope == scope.files;
            let listing = kept.iter().position(is_it).and_then(|index| kept.remove(index));
            let listing = listing.unwrap_or_else(|| Listing {
                number,
                folder: scope.folder.clone(),
                scope: scope.files.clone(),
                files: Arc::default(),
            });
            let files = listing.files.clone();
            kept.push_front(listing);
            kept.truncate(MOST_KEPT);
            files
        };
        files.get_or_init(|| Arc::new(scope.list())).clone()
    }

    pub fn list(&self, scope: &SearchScope) -> Vec<WorkerPath> {
        self.files(&Scope::of(scope)).iter().map(|path| WorkerPath::of_this_computer(path)).collect()
    }

    pub fn check(&self, request: &CheckSearchScope) -> Vec<bool> {
        let is_in = Scope::of(&request.scope).filter(self);
        request.paths.iter().map(|path| is_in(&path_buf(path))).collect()
    }

    pub fn shared_names(&self, request: &FindSharedNames) -> Vec<String> {
        let names: HashSet<OsString> = request.names.iter().map(OsString::from).collect();
        let files = self.files(&Scope::of(&request.scope));
        let (mut seen, mut shared) = (HashSet::new(), HashSet::new());
        for name in files.iter().filter_map(|path| path.file_name()).filter(|name| names.contains(*name)) {
            if !seen.insert(name) {
                shared.insert(name);
            }
        }
        shared.into_iter().map(|name| name.to_string_lossy().into_owned()).collect()
    }
}
