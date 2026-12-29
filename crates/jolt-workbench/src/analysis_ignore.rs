// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/analysisignore/AnalysisIgnoreExclusionContributor.kt
// - platform/lang-impl/src/com/intellij/ide/analysisignore/AnalysisIgnoreExclusionLookup.kt
// - platform/lang-impl/src/com/intellij/ide/analysisignore/AnalysisIgnoreFileReader.kt
// - platform/lang-impl/src/com/intellij/ide/analysisignore/AnalysisIgnoreFileWriter.kt
// - platform/lang-impl/src/com/intellij/ide/analysisignore/AnalysisIgnoreMatcher.kt
// - platform/lang-impl/src/com/intellij/ide/analysisignore/AnalysisIgnorePattern.kt

//! The folders and files excluded from search: those the `.analysisignore` files name, in the
//! manner of `.gitignore`, or built-in defaults for a project without one, and the modules'
//! `excludeFolder`s.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use jolt_settings::default_exclusions::{self, is_supported, pattern_source};

pub(crate) const FILE_NAME: &str = ".analysisignore";

/// Whether file names are compared regardless of case (`VirtualFile.isCaseSensitive`), as the
/// systems' own file systems do by default.
const IGNORE_CASE: bool = cfg!(any(target_os = "macos", windows));

/// `AnalysisIgnoreSegment`: what one component of a pattern matches.
#[derive(Debug)]
enum Segment {
    /// `**`: any number of components.
    AnySegments,
    AnyName,
    NoName,
    Literal(String),
    Glob(regex::Regex),
}

impl Segment {
    fn new(component: &str) -> Self {
        match component {
            "" => Self::NoName,
            "*" | "**" => Self::AnyName,
            _ if !component.contains(['*', '?']) => Self::Literal(component.to_owned()),
            _ => {
                let mut text = String::from("^");
                for c in component.chars() {
                    match c {
                        '*' => text.push_str("[^/]*"),
                        '?' => text.push_str("[^/]"),
                        c => text.push_str(&regex::escape(c.encode_utf8(&mut [0; 4]))),
                    }
                }
                text.push('$');
                let regex = regex::RegexBuilder::new(&text).case_insensitive(IGNORE_CASE).build();
                regex.map_or(Self::NoName, Self::Glob)
            }
        }
    }

    fn matches(&self, name: &str) -> bool {
        match self {
            Self::AnySegments | Self::NoName => false,
            Self::AnyName => true,
            Self::Literal(text) if !IGNORE_CASE => text == name,
            Self::Literal(text) => {
                text.eq_ignore_ascii_case(name) || (!text.is_ascii() && !name.is_ascii() && text.to_lowercase() == name.to_lowercase())
            }
            Self::Glob(regex) => regex.is_match(name),
        }
    }
}

/// `AnalysisIgnorePattern`: one line of a file.
#[derive(Debug)]
struct Pattern {
    /// The line without its trailing spaces.
    source: String,
    /// It ends with `/`.
    directory_only: bool,
    /// It has a `/` at its start or in its middle: it matches a path from the file's folder, else
    /// a name anywhere below.
    anchored: bool,
    segments: Vec<Segment>,
}

impl Pattern {
    /// None for a pattern the format doesn't support.
    fn compile(source: &str) -> Option<Self> {
        if !is_supported(source) {
            return None;
        }
        let (mut body, directory_only) = source.strip_suffix('/').map_or((source, false), |body| (body, true));
        let mut anchored = body.contains('/');
        body = body.strip_prefix('/').unwrap_or(body);
        // `**/name` is the same as `name`.
        if let Some(name) = body.strip_prefix("**/").filter(|name| !name.contains('/')) {
            (body, anchored) = (name, false);
        }
        let segments = if anchored {
            let segment = |component| if component == "**" { Segment::AnySegments } else { Segment::new(component) };
            let mut segments: Vec<Segment> = body.split('/').map(segment).collect();
            // `folder/**` is what is in the folder, not the folder.
            if matches!(segments.last(), Some(Segment::AnySegments)) {
                segments.push(Segment::AnyName);
            }
            segments
        } else {
            vec![Segment::new(body)]
        };
        Some(Self { source: source.to_owned(), directory_only, anchored, segments })
    }

    /// Whether it matches `name` in the folder `folders` lead to from the file's. Most patterns
    /// don't by the depth or the last name alone.
    fn matches_in(&self, folders: &[String], name: &str, directory: bool) -> bool {
        if !self.anchored {
            return (directory || !self.directory_only) && self.segments[0].matches(name);
        }
        let any_depth = self.segments.iter().any(|segment| matches!(segment, Segment::AnySegments));
        if !any_depth && (self.segments.len() != folders.len() + 1 || !self.segments[folders.len()].matches(name)) {
            return false;
        }
        let names: Vec<&str> = folders.iter().map(String::as_str).chain([name]).collect();
        self.matches(&names, directory)
    }

    /// Whether it matches the path itself, `names` from the file's folder.
    fn matches(&self, names: &[&str], directory: bool) -> bool {
        if self.directory_only && !directory {
            return false;
        }
        if !self.anchored {
            return names.last().is_some_and(|name| self.segments[0].matches(name));
        }
        // `matchesSegments`: back to the last `**`, one component further, on a mismatch.
        let (mut segment, mut name) = (0, 0);
        let mut last_any: Option<(usize, usize)> = None;
        while name < names.len() {
            match self.segments.get(segment) {
                Some(Segment::AnySegments) => {
                    last_any = Some((segment, name));
                    segment += 1;
                    continue;
                }
                Some(current) if current.matches(names[name]) => {
                    segment += 1;
                    name += 1;
                    continue;
                }
                _ => {}
            }
            let Some((any, from)) = last_any else { return false };
            last_any = Some((any, from + 1));
            (segment, name) = (any + 1, from + 1);
        }
        self.segments[segment..].iter().all(|segment| matches!(segment, Segment::AnySegments))
    }
}

fn compile_all<'a>(lines: impl IntoIterator<Item = &'a str>) -> Arc<Vec<Pattern>> {
    Arc::new(lines.into_iter().filter_map(pattern_source).filter_map(Pattern::compile).collect())
}

/// The patterns that apply right in a folder, with the folders of the files they are from.
pub(crate) struct Rules<'a> {
    exclusions: &'a Exclusions,
    /// With each file's folder, the names of the folders from it to this one.
    patterns: Vec<(PathBuf, Vec<String>, Arc<Vec<Pattern>>)>,
}

impl Rules<'_> {
    /// The rules in the folder `folder` right in this one, which `has_file` of its own or not.
    pub fn below(&self, folder: &Path, has_file: bool) -> Self {
        let name = folder.file_name().unwrap_or_default().to_string_lossy();
        let mut patterns = self.patterns.clone();
        for (_, folders, _) in &mut patterns {
            folders.push(name.clone().into_owned());
        }
        if has_file && let Some(own) = self.exclusions.patterns(folder) {
            patterns.push((folder.to_owned(), Vec::new(), own));
        }
        Self { exclusions: self.exclusions, patterns }
    }

    /// Whether they exclude `path` itself, whatever its folder.
    pub fn exclude(&self, path: &Path, directory: bool) -> bool {
        let Some(name) = path.file_name().map(|name| name.to_string_lossy()) else { return false };
        self.exclusions.modules.iter().chain(&self.exclusions.worktrees).any(|excluded| excluded == path)
            || self
                .patterns
                .iter()
                .any(|(_, folders, patterns)| patterns.iter().any(|pattern| pattern.matches_in(folders, &name, directory)))
    }

    /// The folder and the text of each line that matches `path` itself.
    fn lines(&self, path: &Path, directory: bool) -> impl Iterator<Item = (&Path, &str)> {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.patterns.iter().flat_map(move |(base, folders, patterns)| {
            let matching = patterns.iter().filter(|pattern| pattern.matches_in(folders, &name, directory));
            matching.map(|pattern| (base.as_path(), pattern.source.as_str())).collect::<Vec<_>>()
        })
    }
}

/// How an exclusion is cancelled (`UnmarkRootAction`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Cancel {
    /// The `excludeFolder` in a module's file.
    Module,
    /// By editing this line of this file (`showLine`).
    Line(PathBuf, String),
    /// By editing this default line, in the settings.
    Default(String),
}

/// What a project excludes.
#[derive(Default)]
pub(crate) struct Exclusions {
    root: PathBuf,
    /// The modules' `excludeFolder`s.
    modules: Vec<PathBuf>,
    /// The other worktrees of the repository that are inside the project's folder. IntelliJ takes them for the project's own files.
    worktrees: Vec<PathBuf>,
    /// They, and the folders with nothing else in them.
    hidden: HashSet<PathBuf>,
    /// The default lines in effect (`AnalysisIgnoreDefaults.lines`).
    defaults: Arc<Vec<String>>,
    /// The patterns of the folders looked at, and whether the folders looked at are excluded.
    patterns: Mutex<HashMap<PathBuf, Option<Arc<Vec<Pattern>>>>>,
    folders: Mutex<HashMap<PathBuf, bool>>,
}

impl Exclusions {
    pub fn new(root: &Path, modules: Vec<PathBuf>) -> Self {
        let repository = jolt_git::Repository::locate(root);
        let worktrees = repository.map(|repository| repository.worktrees_inside(root)).unwrap_or_default();
        let hidden = with_emptied(root, &worktrees);
        Self { root: root.to_owned(), modules, worktrees, hidden, defaults: default_exclusions::lines(), ..Self::default() }
    }

    /// Whether the path isn't the project's, but of another worktree.
    pub fn is_in_worktree(&self, path: &Path) -> bool {
        !self.hidden.is_empty() && path.ancestors().take_while(|path| *path != self.root).any(|path| self.hidden.contains(path))
    }

    /// The patterns of the folder's own file; the project's folder without one has the defaults.
    fn patterns(&self, folder: &Path) -> Option<Arc<Vec<Pattern>>> {
        let mut known = self.patterns.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(patterns) = known.get(folder) {
            return patterns.clone();
        }
        let file = folder.join(FILE_NAME);
        let patterns = if file.is_file() {
            let text = std::fs::read(&file).unwrap_or_default();
            Some(compile_all(String::from_utf8_lossy(&text).lines()))
        } else {
            (folder == self.root).then(|| compile_all(self.defaults.iter().map(String::as_str)))
        };
        known.insert(folder.to_owned(), patterns.clone());
        patterns
    }

    /// The rules for what is right in `folder`.
    pub fn rules(&self, folder: &Path) -> Rules<'_> {
        let bases = folder.ancestors().take_while(|base| base.starts_with(&self.root));
        let patterns = bases.filter_map(|base| {
            let patterns = self.patterns(base)?;
            let names = folder.strip_prefix(base).ok()?.components().map(|name| name.as_os_str().to_string_lossy().into_owned());
            Some((base.to_owned(), names.collect(), patterns))
        });
        Rules { exclusions: self, patterns: patterns.collect() }
    }

    /// `ProjectFileIndex.isExcluded`: itself, or a folder it is in.
    pub fn is_excluded(&self, path: &Path, directory: bool) -> bool {
        if path == self.root || !path.starts_with(&self.root) {
            return false;
        }
        let known = directory.then(|| self.folders.lock().unwrap_or_else(PoisonError::into_inner).get(path).copied()).flatten();
        if let Some(excluded) = known {
            return excluded;
        }
        let Some(parent) = path.parent() else { return false };
        let excluded = self.is_excluded(parent, true) || self.rules(parent).exclude(path, directory);
        if directory {
            self.folders.lock().unwrap_or_else(PoisonError::into_inner).insert(path.to_owned(), excluded);
        }
        excluded
    }

    /// How the exclusion of `path` can be cancelled: a file's line before a default one, one for
    /// the path itself before one for a folder it is in (`cancelExclusion`).
    pub fn cancel(&self, path: &Path, directory: bool) -> Option<Cancel> {
        if !self.is_excluded(path, directory) {
            return None;
        }
        if self.modules.iter().any(|excluded| excluded == path) {
            return Some(Cancel::Module);
        }
        let mut default = None;
        for (index, current) in path.ancestors().take_while(|current| *current != self.root).enumerate() {
            let Some(parent) = current.parent() else { break };
            for (base, source) in self.rules(parent).lines(current, directory || index > 0) {
                let file = base.join(FILE_NAME);
                if file.is_file() {
                    return Some(Cancel::Line(file, source.to_owned()));
                }
                default.get_or_insert_with(|| Cancel::Default(source.to_owned()));
            }
        }
        default
    }

    /// `requestExclusion`: the file that takes a line for `path`, the nearest one or a new one in
    /// the project's folder, and that line. None for a path no line can name.
    pub fn line_for(&self, path: &Path, directory: bool) -> Option<(PathBuf, String)> {
        let mut folders = path.parent()?.ancestors().take_while(|folder| folder.starts_with(&self.root));
        let base = folders.find(|folder| folder.join(FILE_NAME).is_file()).unwrap_or(&self.root);
        let relative = path.strip_prefix(base).ok()?.to_str()?.replace(std::path::MAIN_SEPARATOR, "/");
        if relative.is_empty() || relative.contains(['*', '?']) || (!directory && relative.ends_with(' ')) {
            return None;
        }
        let line = format!("/{relative}{}", if directory { "/" } else { "" });
        Pattern::compile(&line).is_some().then(|| (base.join(FILE_NAME), line))
    }

    /// `linesOfNewFileIn`: a new file in the project's folder states the defaults.
    fn lines_of_new(&self, file: &Path) -> &[String] {
        if file.parent() == Some(&self.root) { &self.defaults } else { &[] }
    }

    /// `appendLine`: the file's text with the line added, and whether the defaults went in before
    /// it; `text` is the text so far, none for a new file.
    pub fn appended(&self, file: &Path, text: Option<&str>, line: &str) -> (String, bool) {
        let defaults = if text.is_none() { self.lines_of_new(file) } else { &[] };
        let mut text = text.unwrap_or_default().to_owned();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        for line in defaults.iter().map(String::as_str).filter(|default| *default != line).chain([line]) {
            text.push_str(line);
            text.push('\n');
        }
        (text, !defaults.is_empty())
    }
}

/// The worktrees and the folders that they are alone in.
fn with_emptied(root: &Path, worktrees: &[PathBuf]) -> HashSet<PathBuf> {
    let mut hidden: HashSet<_> = worktrees.iter().cloned().collect();
    let mut shown = HashSet::new();
    for worktree in worktrees {
        for folder in worktree.ancestors().skip(1).take_while(|folder| *folder != root) {
            if hidden.contains(folder) || shown.contains(folder) {
                break;
            }
            if crate::project_view::list_dir(folder).iter().any(|(path, _)| !hidden.contains(path)) {
                shown.insert(folder);
                break;
            }
            hidden.insert(folder.to_owned());
        }
    }
    hidden
}

/// `lineIndexOf`: the byte offset of the line whose pattern is `source`.
pub(crate) fn line_offset(text: &str, source: &str) -> Option<usize> {
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if pattern_source(line.trim_end_matches(['\n', '\r'])) == Some(source) {
            return Some(offset);
        }
        offset += line.len();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `AnalysisIgnorePatternTest`: whether the lines exclude the path or a folder it is in.
    fn excludes(lines: &str, path: &str, directory: bool) -> bool {
        let patterns = compile_all(lines.lines());
        let names: Vec<&str> = path.split('/').collect();
        (1..=names.len()).any(|count| {
            let directory = directory || count < names.len();
            patterns.iter().any(|pattern| pattern.matches(&names[..count], directory))
        })
    }

    #[test]
    fn patterns_match_as_in_git() {
        for (lines, path, directory, expected) in [
            ("build", "build", true, true),
            ("build", "a/b/c/build", true, true),
            ("build", "build/keep", false, true),
            ("build", "builds", true, false),
            ("doc/frotz/", "doc/frotz", true, true),
            ("doc/frotz/", "a/doc/frotz", true, false),
            ("/build", "sub/build", true, false),
            ("frotz/", "a/frotz", true, true),
            ("frotz/", "a/frotz", false, false),
            ("*.log", "sub/a.log", false, true),
            ("docs/*.log", "docs/a.log", false, true),
            ("docs/*.log", "docs/sub/a.log", false, false),
            ("?.log", "a.log", false, true),
            ("?.log", "ab.log", false, false),
            ("?.log", ".log", false, false),
            ("**/foo", "a/b/foo", true, true),
            ("**/foo/bar", "a/foo/bar", true, true),
            ("**/foo/bar", "a/foo/b/bar", true, false),
            ("abc/**", "abc/x/y", true, true),
            ("abc/**", "abc", true, false),
            ("a/**/b", "a/b", true, true),
            ("a/**/b", "a/x/y/b", true, true),
            ("a/**/b", "x/a/b", true, false),
            ("# build", "# build", true, false),
            ("build  ", "build", true, true),
            // Not supported.
            ("!build", "!build", true, false),
            ("[ab]", "a", true, false),
            ("a**b", "axb", true, false),
            ("/", "a", true, false),
        ] {
            assert_eq!(excludes(lines, path, directory), expected, "{lines} {path}");
        }
    }

    #[test]
    fn other_worktrees_are_not_the_projects() {
        let folder = tempfile::tempdir().expect("a folder");
        let root = dunce::canonicalize(folder.path()).expect("it is there");
        let git = |args: &[&str]| {
            let config = ["-c", "user.name=A", "-c", "user.email=a@example.org", "-c", "commit.gpgsign=false"];
            let output = std::process::Command::new("git").current_dir(&root).args(config).args(args).output().expect("git runs");
            assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        };
        git(&["init", "-q"]);
        git(&["commit", "-q", "--allow-empty", "-m", "One"]);
        for path in [".agents/trees/one", ".agents/trees/two", "docs/side"] {
            git(&["worktree", "add", "-q", "--detach", path]);
        }
        std::fs::write(root.join("docs/text.txt"), "").expect("it is written");
        let of = |exclusions: &Exclusions, path: &str| {
            let path = root.join(path);
            (exclusions.is_in_worktree(&path), exclusions.is_excluded(&path, path.is_dir()))
        };
        let exclusions = Exclusions::new(&root, Vec::new());
        for (path, expected) in [
            (".agents", (true, false)),
            (".agents/trees/two", (true, true)),
            ("docs", (false, false)),
            ("docs/text.txt", (false, false)),
            ("docs/side", (true, true)),
            ("docs/side/src/file.rs", (true, true)),
        ] {
            assert_eq!(of(&exclusions, path), expected, "{path}");
        }
        assert_eq!(exclusions.cancel(&root.join("docs/side"), true), None);
        // Another file in the folder, and it is the project's.
        std::fs::write(root.join(".agents/settings.json"), "").expect("it is written");
        let exclusions = Exclusions::new(&root, Vec::new());
        assert_eq!((of(&exclusions, ".agents"), of(&exclusions, ".agents/trees")), ((false, false), (true, false)));
        // For the project in the worktree the files are its own.
        assert!(!Exclusions::new(&root.join("docs/side"), Vec::new()).is_in_worktree(&root.join("docs/side/src")));
    }

    #[test]
    fn a_file_replaces_the_defaults_and_takes_new_lines() {
        let root = std::env::temp_dir().join(format!("jolt-analysisignore-{}", std::process::id()));
        std::fs::create_dir_all(root.join("sub/target")).unwrap();
        std::fs::create_dir_all(root.join("target/debug")).unwrap();
        let exclusions = Exclusions::new(&root, vec![root.join("module")]);
        assert!(exclusions.is_excluded(&root.join("target/debug/a"), false));
        assert!(!exclusions.is_excluded(&root.join("sub/target"), true));
        assert_eq!(exclusions.cancel(&root.join("target/debug"), true), Some(Cancel::Default("/target/".into())));
        assert_eq!(exclusions.cancel(&root.join("module"), true), Some(Cancel::Module));
        let (file, line) = exclusions.line_for(&root.join("sub"), true).unwrap();
        assert_eq!((file.clone(), line.as_str()), (root.join(FILE_NAME), "/sub/"));
        let (text, copied) = exclusions.appended(&file, None, &line);
        assert!(copied && text.starts_with(".ccache\n") && text.ends_with("/venv/\n/sub/\n"));
        assert_eq!(exclusions.appended(&file, Some("x"), &line), ("x\n/sub/\n".into(), false));
        std::fs::write(&file, "/sub/\n").unwrap();
        let exclusions = Exclusions::new(&root, Vec::new());
        assert!(!exclusions.is_excluded(&root.join("target"), true));
        assert_eq!(exclusions.cancel(&root.join("sub/target"), true), Some(Cancel::Line(file, "/sub/".into())));
        assert_eq!(line_offset("a\n/sub/ \n", "/sub/"), Some(2));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
