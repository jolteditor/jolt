// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/actions/GotoFileItemProvider.java
// - platform/lang-impl/src/com/intellij/ide/util/gotoByName/ChooseByNamePopup.java (getTransformedPattern, getLineOrColumn)

//! The files Search Everywhere finds.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::AtomicBool;

use jolt_ui::name_matcher::MatcherBuilder;

/// `GotoFileItemProvider.EXACT_MATCH_DEGREE`.
const EXACT_MATCH_DEGREE: i32 = 5000;

/// `GotoFileItemProvider.DIRECTORY_MATCH_DEGREE`.
const DIRECTORY_MATCH_DEGREE: i32 = 0;

/// `patternToDetectLinesAndColumns`: a name, a separator, then a line and a column.
static LINES_AND_COLUMNS: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"^(.+?)(?::|@|,| |#|#L|\?l=| on line | at line |:line |:?\(|:?\[)(\d+)?(?:\W(\d+)?)?[)\]]?$")
        .expect("a valid expression")
});

/// A file or folder that matches the pattern: its path, its name, how well it matches, and the name's
/// matched ranges.
#[derive(Clone)]
pub(super) struct FileItem {
    pub path: PathBuf,
    pub name: String,
    pub folder: bool,
    pub weight: i32,
    pub fragments: Vec<std::ops::Range<usize>>,
}

/// `getTransformedPattern`: the pattern without the line and column after the name.
pub(super) fn transformed(pattern: &str) -> &str {
    LINES_AND_COLUMNS.captures(pattern).and_then(|found| found.get(1)).map_or(pattern, |name| name.as_str())
}

/// `getLinePosition` and `getColumnPosition`: the line and column after the name, from 0.
pub(super) fn line_and_column(pattern: &str) -> Option<(usize, usize)> {
    let found = LINES_AND_COLUMNS.captures(pattern.trim())?;
    let number = |group| found.get(group).and_then(|number| number.as_str().parse::<usize>().ok()).map(|number| number.saturating_sub(1));
    Some((number(2)?, number(3).unwrap_or(0)))
}

/// What a scope searches: its files, and the project's folders if they are in it.
#[derive(Default)]
pub(super) struct Listed {
    pub files: Vec<PathBuf>,
    pub folders: Vec<PathBuf>,
    /// Whether the project's configuration files are found too (`DefaultFileNavigationContributor`:
    /// only where libraries are searched, which is in all places).
    pub project_files: bool,
}

impl Listed {
    /// With the folders under `root` that hold the files, and itself.
    pub fn with_folders(files: Vec<PathBuf>, root: &Path) -> Self {
        let mut folders = BTreeSet::new();
        for file in &files {
            for folder in file.ancestors().skip(1).take_while(|folder| folder.starts_with(root)) {
                if folders.contains(folder) {
                    break;
                }
                folders.insert(folder.to_path_buf());
            }
        }
        Self { files, folders: folders.into_iter().collect(), project_files: false }
    }
}

/// `GotoFileModel.acceptItem`: leaves out the items of these types. Only those found are asked for
/// their type, which can take a look into the file.
pub(super) fn leave_out(items: &mut Vec<FileItem>, hidden: &BTreeSet<String>) {
    if !hidden.is_empty() {
        items.retain(|item| {
            let file_type = if item.folder { &crate::file_type::DIRECTORY } else { crate::file_type::of_file(&item.path) };
            !hidden.contains(file_type.name)
        });
    }
}

/// `GotoFileItemProvider.filterElementsWithWeights`: the files whose names match the pattern's
/// last part and whose folders match what is before it, the best first, then such folders
/// (`moveDirectoriesToEnd`); an existing path that the pattern spells out comes before them.
pub(super) fn search(pattern: &str, root: &Path, listed: &Listed, cancel: &AtomicBool) -> Vec<FileItem> {
    let pattern = pattern.trim();
    let complete = pattern.strip_prefix('.').filter(|rest| rest.starts_with(['/', '\\'])).unwrap_or(pattern);
    let sanitized = transformed(complete).replace('\\', "/");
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
        if !listed.project_files && crate::file_type::is_project_or_workspace_file(path) {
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
    let mut found: Vec<Found> = crate::parallel::filter_map(&listed.files, cancel, |_, path| find(path, false));
    found.extend(crate::parallel::filter_map(&listed.folders, cancel, |_, path| find(path, true)));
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
    let path = transformed(pattern);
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

    fn names(pattern: &str) -> Vec<String> {
        let files = ["src/long.rs", "src/a/long.rs", "docs/lo.md", "src/hello.rs", "Cargo.toml"].map(|file| Path::new("/p").join(file));
        let listed = Listed::with_folders(files.to_vec(), Path::new("/p"));
        let found = search(pattern, Path::new("/p"), &listed, &AtomicBool::new(false));
        found.iter().map(|item| item.path.strip_prefix("/p").unwrap().display().to_string()).collect()
    }

    #[test]
    fn finds_names_the_best_first() {
        assert_eq!(names("long"), ["src/long.rs", "src/a/long.rs"]);
        assert_eq!(names("lo").last().unwrap(), "src/hello.rs");
        assert!(names("").is_empty());
    }

    #[test]
    fn finds_project_files_in_all_places_only() {
        let files = [".idea/misc.xml", "app.iml", "src/misc.rs"].map(|path| PathBuf::from("/p").join(path)).to_vec();
        let mut listed = Listed::with_folders(files, Path::new("/p"));
        let count = |listed: &Listed, pattern| search(pattern, Path::new("/p"), listed, &AtomicBool::new(false)).len();
        assert_eq!([count(&listed, "misc"), count(&listed, "app"), count(&listed, "idea")], [1, 0, 0]);
        listed.project_files = true;
        assert_eq!([count(&listed, "misc"), count(&listed, "app"), count(&listed, "idea")], [2, 1, 1]);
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
        let item = |path: &str, folder| FileItem { path: path.into(), name: path.into(), folder, weight: 0, fragments: Vec::new() };
        let mut items = vec![item("a.rs", false), item("a.toml", false), item("a", true)];
        leave_out(&mut items, &["Rust".to_owned(), "Directory".to_owned()].into());
        assert_eq!(items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["a.toml"]);
    }

    #[test]
    fn matches_folders_and_leaves_the_line_out() {
        assert_eq!(names("a/long"), ["src/a/long.rs"]);
        assert_eq!(names("long.rs:12"), ["src/long.rs", "src/a/long.rs"]);
        assert_eq!(line_and_column("long.rs:12"), Some((11, 0)));
        assert_eq!(line_and_column("long.rs:12:3"), Some((11, 2)));
        assert_eq!(line_and_column("long.rs"), None);
    }
}
