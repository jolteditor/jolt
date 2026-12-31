// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/actions/GotoFileItemProvider.java
// - platform/lang-impl/src/com/intellij/ide/util/gotoByName/ChooseByNamePopup.java (getTransformedPattern, getLineOrColumn)

//! Files and folders found by their names.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use jolt_git::Progress;
use jolt_protocol::{FindFiles, FoundFile, FoundFiles, SearchedFiles, WorkerPath};
use jolt_text::file_types::{self, FileType};
use jolt_util::machine_path::MachinePath;
use jolt_util::name_and_line;
use jolt_util::name_matcher::MatcherBuilder;

use super::scopes::{Listings, Scope};
use crate::parallel;

/// `GotoFileItemProvider.EXACT_MATCH_DEGREE`.
const EXACT_MATCH_DEGREE: i32 = 5000;

/// `GotoFileItemProvider.DIRECTORY_MATCH_DEGREE`.
const DIRECTORY_MATCH_DEGREE: i32 = 0;

/// A file or folder that matches the pattern: its path, its name, how well it matches, and the name's
/// matched ranges.
#[derive(Clone)]
struct FileItem {
    pub path: PathBuf,
    pub name: String,
    pub folder: bool,
    pub weight: i32,
    pub fragments: Vec<std::ops::Range<usize>>,
}

/// What a scope searches: its files, and the project's folders if they are in it.
struct Listed<'a> {
    files: &'a [PathBuf],
    folders: Vec<PathBuf>,
    /// Whether the project's configuration files are found too (`DefaultFileNavigationContributor`: only where libraries are
    /// searched, which is in all places).
    configuration: bool,
}

/// The folders under `root` that hold the files, and itself.
fn folders_of(files: &[PathBuf], root: &Path) -> Vec<PathBuf> {
    let mut folders = BTreeSet::new();
    for file in files {
        for folder in file.ancestors().skip(1).take_while(|folder| folder.starts_with(root)) {
            if folders.contains(folder) {
                break;
            }
            folders.insert(folder);
        }
    }
    folders.into_iter().map(Path::to_path_buf).collect()
}

/// `GotoFileModel.acceptItem`: whether an item's type isn't one of those left out. Only what is found is asked for its type,
/// which can take a look into the file.
fn is_accepted(item: &FileItem, hidden: &[String]) -> bool {
    hidden.is_empty() || {
        let file_type = if item.folder { &file_types::DIRECTORY } else { type_of(&item.path) };
        !hidden.iter().any(|name| name == file_type.name)
    }
}

/// By the name, or for a name without a known type by the content.
fn type_of(path: &Path) -> &'static FileType {
    let name = path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
    let of_content =
        || if crate::file_info::holds_text(&WorkerPath::of_this_computer(path)) { &file_types::PLAIN_TEXT } else { &file_types::UNKNOWN };
    file_types::of_name(&name).unwrap_or_else(of_content)
}

/// The best of the files and folders that a request asks for.
pub fn find(request: &FindFiles, listings: &Listings, progress: &Progress) -> FoundFiles {
    let scope = Scope::of(&request.scope);
    let files = listings.files(&scope);
    // The scopes of single files don't hold their folders.
    let has_folders = matches!(scope.files, SearchedFiles::Project | SearchedFiles::Everything);
    let listed = Listed {
        folders: if has_folders { folders_of(&files, &scope.folder) } else { Vec::new() },
        files: &files,
        configuration: scope.files == SearchedFiles::Everything,
    };
    let found = search(&request.pattern, &scope.folder, &listed, progress);
    let mut found = found.into_iter().filter(|item| is_accepted(item, &request.hidden_types));
    let files = found.by_ref().take(request.limit).map(|item| FoundFile {
        path: WorkerPath::of_this_computer(&item.path),
        name: item.name,
        is_folder: item.folder,
        weight: item.weight,
        matches: item.fragments,
    });
    FoundFiles { files: files.collect(), has_more: found.next().is_some() }
}

/// `GotoFileItemProvider.filterElementsWithWeights`: the files whose names match the pattern's
/// last part and whose folders match what is before it, the best first, then such folders
/// (`moveDirectoriesToEnd`); an existing path that the pattern spells out comes before them.
fn search(pattern: &str, root: &Path, listed: &Listed, progress: &Progress) -> Vec<FileItem> {
    let pattern = pattern.trim();
    let complete = pattern.strip_prefix('.').filter(|rest| rest.starts_with(['/', '\\'])).unwrap_or(pattern);
    let sanitized = name_and_line::transformed(complete).replace('\\', "/");
    let sanitized = sanitized.trim_matches('/');
    let (folder, name_pattern) = sanitized.rsplit_once('/').map_or(("", sanitized), |(folder, name)| (folder, name));
    if name_pattern.is_empty() {
        return Vec::new();
    }
    let prefer_start = |pattern: &str| MatcherBuilder::new(pattern).preferring_start_matches().build();
    let matcher = prefer_start(&format!("*{name_pattern}"));
    // `getQualifiedNameMatcher`.
    let qualifier = (!folder.is_empty()).then(|| prefer_start(&format!("*{}", format!("{folder}/").replace('/', "*/*"))));
    struct Found {
        item: FileItem,
        prefix: bool,
        start: bool,
        degree: i32,
        stem: String,
        nesting: usize,
    }
    let mandatory = mandatory_letters(name_pattern);
    let find = |path: &PathBuf, folder: bool| {
        let name = path.file_name()?.to_string_lossy();
        if !may_match(&mandatory, &name) {
            return None;
        }
        let fragments = matcher.matching_fragments(&name)?;
        if !listed.configuration && file_types::is_project_or_workspace_file(MachinePath::new(path)) {
            return None;
        }
        let degree = matcher.matching_degree(&name);
        let relative = path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/");
        let parent = format!("{}/", relative.rsplit_once('/').map_or("", |(parent, _)| parent));
        // `matchQualifiers`.
        let weight = match &qualifier {
            None => degree,
            Some(qualifier) => {
                let exact = if relative.ends_with(sanitized) { EXACT_MATCH_DEGREE } else { 0 };
                match qualifier.matching_fragments(&parent) {
                    Some(fragments) => {
                        let gap = fragments.last().map_or(0, |last| parent.chars().count() - last.end) as i32;
                        qualifier.matching_degree(&parent) - gap + exact
                    }
                    None if exact > 0 => exact,
                    None => return None,
                }
            }
        };
        let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
        Some(Found {
            prefix: name.starts_with(name_pattern),
            start: matcher.is_start_match(&name),
            degree,
            stem,
            nesting: parent.matches('/').count(),
            item: FileItem {
                path: path.clone(),
                name: name.into_owned(),
                folder,
                weight: if folder { DIRECTORY_MATCH_DEGREE } else { weight },
                fragments,
            },
        })
    };
    let mut found: Vec<Found> = parallel::filter_map(listed.files, progress, |_, path| find(path, false));
    found.extend(parallel::filter_map(&listed.folders, progress, |_, path| find(path, true)));
    found.sort_by(|a, b| {
        // `matchingDegreeComparator`: names starting with the pattern are alike.
        let degrees = || if a.prefix && b.prefix { std::cmp::Ordering::Equal } else { b.start.cmp(&a.start).then(b.degree.cmp(&a.degree)) };
        b.prefix
            .cmp(&a.prefix)
            .then_with(degrees)
            .then_with(|| a.stem.cmp(&b.stem))
            .then_with(|| a.nesting.cmp(&b.nesting))
            .then_with(|| a.item.path.cmp(&b.item.path))
    });
    // The list then orders them by weight, those of one weight as they came.
    found.sort_by_key(|found| (found.item.folder, std::cmp::Reverse(found.item.weight)));
    let mut items: Vec<FileItem> = found.into_iter().map(|found| found.item).collect();
    if let Some(path) = file_by_path(complete, root) {
        items.retain(|item| item.path != path);
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let fragments = matcher.matching_fragments(&name).unwrap_or_default();
        items.insert(0, FileItem { folder: path.is_dir(), path, name, weight: EXACT_MATCH_DEGREE, fragments });
    }
    items
}

/// The characters every name that matches has, in order, in lowercase: all but the wildcard and the
/// separator, which match nothing in particular. None for a pattern with others than ASCII ones,
/// which may match by the keyboard's layout.
fn mandatory_letters(pattern: &str) -> Vec<u8> {
    if !pattern.is_ascii() {
        return Vec::new();
    }
    pattern.bytes().filter(|byte| !matches!(byte, b'*' | b' ')).map(|byte| byte.to_ascii_lowercase()).collect()
}

/// A quick look that leaves out the most names before the matcher's thorough one.
fn may_match(mandatory: &[u8], name: &str) -> bool {
    let mut rest = mandatory.iter().peekable();
    if name.is_ascii() {
        for byte in name.bytes() {
            if rest.next_if(|wanted| **wanted == byte.to_ascii_lowercase()).is_some() && rest.peek().is_none() {
                return true;
            }
        }
        return rest.peek().is_none();
    }
    true
}

/// `findFileSystemItemByAbsolutePath`: the file or folder at an absolute path, or one from the user's home
/// or the project's folder.
fn file_by_path(pattern: &str, root: &Path) -> Option<PathBuf> {
    if !pattern.contains(['/', '\\']) {
        return None;
    }
    let path = name_and_line::transformed(pattern);
    let path = match path.strip_prefix("~/").zip(std::env::home_dir()) {
        Some((rest, home)) => home.join(rest),
        None if Path::new(path).is_absolute() => PathBuf::from(path),
        None => root.join(path),
    };
    path.exists().then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(pattern: &str, files: &[&str], configuration: bool) -> Vec<String> {
        let files: Vec<_> = files.iter().map(|file| Path::new("/p").join(file)).collect();
        let listed = Listed { files: &files, folders: folders_of(&files, Path::new("/p")), configuration };
        let found = search(pattern, Path::new("/p"), &listed, &Progress::default());
        found.iter().map(|item| item.path.strip_prefix("/p").unwrap().display().to_string()).collect()
    }

    fn names(pattern: &str) -> Vec<String> {
        found(pattern, &["src/long.rs", "src/a/long.rs", "docs/lo.md", "src/hello.rs", "Cargo.toml"], false)
    }

    #[test]
    fn finds_names_the_best_first() {
        assert_eq!(names("long"), ["src/long.rs", "src/a/long.rs"]);
        assert_eq!(names("lo").last().unwrap(), "src/hello.rs");
        assert!(names("").is_empty());
    }

    #[test]
    fn finds_configuration_files_in_all_places_only() {
        let count = |pattern, configuration| found(pattern, &[".idea/misc.xml", "app.iml", "src/misc.rs"], configuration).len();
        assert_eq!([count("misc", false), count("app", false), count("idea", false)], [1, 0, 0]);
        assert_eq!([count("misc", true), count("app", true), count("idea", true)], [2, 1, 1]);
    }

    #[test]
    fn folders_come_last() {
        // Among themselves both are ordered alike: names starting with the pattern, then by name.
        assert_eq!(names("s"), ["src/hello.rs", "src/long.rs", "src/a/long.rs", "src", "docs"]);
        // The project's folder is one of them.
        assert_eq!(names("p"), [""]);
        assert_eq!(names("src/a"), ["src/a"]);
    }

    #[test]
    fn leaves_out_hidden_types() {
        let hidden = ["Rust".to_owned(), "Directory".to_owned()];
        let item = |path: &str, folder| FileItem { path: path.into(), name: path.into(), folder, weight: 0, fragments: Vec::new() };
        assert_eq!(
            [("a.rs", false), ("a.toml", false), ("a", true)].map(|(path, folder)| is_accepted(&item(path, folder), &hidden)),
            [false, true, false]
        );
    }

    #[test]
    fn matches_folders_and_leaves_the_line_out() {
        assert_eq!(names("a/long"), ["src/a/long.rs"]);
        assert_eq!(names("long.rs:12"), ["src/long.rs", "src/a/long.rs"]);
    }
}
