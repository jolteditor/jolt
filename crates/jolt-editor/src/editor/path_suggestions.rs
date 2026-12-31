// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/completion/FilePathCompletionContributor.java
// - platform/analysis-impl/src/com/intellij/psi/impl/source/resolve/reference/impl/providers/FileReferenceCompletionImpl.java
// - platform/analysis-impl/src/com/intellij/psi/impl/source/resolve/reference/impl/providers/FileInfoManager.java
// - platform/analysis-impl/src/com/intellij/psi/impl/source/resolve/reference/impl/providers/FileReference.java
// - platform/lang-impl/src/com/intellij/psi/util/proximity/SameDirectoryWeigher.java
// - platform/lang-impl/src/com/intellij/psi/util/proximity/OpenedInEditorWeigher.java
// - plugins/markdown/core/src/org/intellij/plugins/markdown/lang/references/paths/MarkdownFileReferenceProvider.kt
// - plugins/markdown/core/src/org/intellij/plugins/markdown/lang/references/ReferenceUtil.kt
// - plugins/markdown/core/backend/src/com/intellij/markdown/backend/completion/MarkdownPathCompletionContributor.kt
// - plugins/sh/backend/src/com/intellij/sh/backend/completion/ShFilePathCompletionContributor.java
// - images/src/org/intellij/images/completion/ImageLookupInfoProvider.java

//! The names of files as suggestions in paths. Asked for once, the folder that the path leads to is listed; asked for again, all
//! files of the project whose names go on from what is typed, whose whole path is inserted.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use futures::future::BoxFuture;
use jolt_syntax::{Language, PathFiles, PathKind, PathPlace, SHELL_SPECIAL};
use jolt_text::references::ReferencedFile;
use jolt_ui::path_completion::FileTypes;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use super::completion::CompletionItem;
use super::*;

/// `ImageFileTypeManager`'s, and pictures of SVG, which fit where a picture does too.
const IMAGES: &[&str] = &["png", "jpg", "jpeg", "gif", "bmp", "ico", "webp", "avif", "svg"];

/// Where a path in a text can start at.
#[derive(Clone, Debug, PartialEq)]
pub enum PathStart {
    Folder(MachinePathBuf),
    /// The user's home folder.
    Home,
    /// The folder that an environment variable names.
    Variable(String),
}

/// What a folder has that the path in a text leads to.
pub struct References {
    pub starts: Vec<PathStart>,
    /// The folder's, with slashes.
    pub path: String,
    pub with_pictures: bool,
}

pub type ListFiles = Arc<dyn Fn() -> BoxFuture<'static, Vec<String>> + Send + Sync>;
pub type FindReferences = Arc<dyn Fn(References) -> BoxFuture<'static, Vec<ReferencedFile>> + Send + Sync>;
/// The widths and heights of those that are pictures, in the order of the paths.
pub type MeasurePictures = Arc<dyn Fn(Vec<MachinePathBuf>) -> BoxFuture<'static, Vec<Option<(u32, u32)>>> + Send + Sync>;

/// What suggestions need to know of the project.
#[derive(Clone)]
pub struct ProjectFiles {
    pub root: MachinePathBuf,
    /// Lists its files, by their paths from the root with slashes.
    pub list: ListFiles,
    pub find: FindReferences,
    pub measure: MeasurePictures,
    /// The files that are open.
    pub open: Rc<dyn Fn(&App) -> Vec<MachinePathBuf>>,
    /// The files opened last that are in the project and still there, the last one first (`EditorHistoryManager`).
    pub recent: Rc<dyn Fn(&App) -> Vec<MachinePathBuf>>,
}

/// A question about a path.
struct Asked {
    /// The path as far as the caret.
    typed: String,
    kind: PathKind,
    files: PathFiles,
    /// The file it is in.
    file: MachinePathBuf,
    root: Option<MachinePathBuf>,
    open: Vec<MachinePathBuf>,
    recent: Vec<MachinePathBuf>,
    types: FileTypes,
    list: Option<ListFiles>,
    find: Option<FindReferences>,
    measure: Option<MeasurePictures>,
    /// How often it was asked: more than once is for the whole project, more than twice for files of any type.
    presses: usize,
}

/// What goes when a file is inserted.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Replaces {
    /// The name that is typed.
    Name,
    /// The path as far as the caret.
    Typed,
    Path,
}

/// `MarkdownPathCompletionContributor`'s limits.
pub const MAX_RECENT_FILES: usize = 100;
const MAX_MENTIONED: usize = 200;

/// A file or folder to suggest.
#[derive(Debug, PartialEq)]
struct Found {
    text: String,
    tail: String,
    insert: String,
    /// Another text that finds it (`withLookupString`).
    name: Option<String>,
    replaces: Replaces,
    /// Its place among the others (`ProximityWeigher`s).
    rank: u8,
    suits: bool,
    /// Where it is, and whether it is a folder.
    file: (MachinePathBuf, bool),
    /// A slash goes after it (`FILE_INSERT_HANDLER`).
    opens: bool,
}

/// `FileReference.encode`: a name as a part of an address, as `java.net.URI` quotes a path.
fn encoded(name: &str) -> String {
    let quote = |c: char| -> String {
        if c.is_ascii_alphanumeric() || "-_.!~*'():@&=+$,;/".contains(c) || !c.is_ascii() && !c.is_whitespace() && !c.is_control() {
            return c.to_string();
        }
        c.encode_utf8(&mut [0; 4]).bytes().map(|byte| format!("%{byte:02X}")).collect()
    };
    name.chars().map(quote).collect()
}

/// Files that are being looked for.
pub(super) struct Files {
    found: gpui::Task<Vec<Found>>,
    /// They are those of the whole project.
    pub is_extended: bool,
    /// Nothing else is suggested (`stopHere`).
    pub is_all: bool,
    /// There are others for more of a name.
    pub is_incomplete: bool,
    any_case: bool,
    /// How much of the name is typed, and what of it follows.
    typed: usize,
    rest: usize,
    /// How much of the whole path is before the caret, and after it.
    around: (usize, usize),
    types: FileTypes,
    kind: PathKind,
}

impl Files {
    /// For the main thread, as the icon of a file can depend on what it has.
    pub async fn items(self) -> Vec<CompletionItem> {
        let icon = |(path, is_folder): &(MachinePathBuf, bool)| match self.kind {
            _ if *is_folder => Some("expui/nodes/folder.svg"),
            PathKind::Shell => None,
            _ => Some((self.types.icon)(path)),
        };
        let (typed, rest) = (self.typed, self.rest);
        let around = self.around;
        let any_case = self.any_case;
        let item = |found: Found| CompletionItem {
            tail: found.tail.into(),
            icon: icon(&found.file).map(Into::into),
            // `PrioritizedLookupElement` of the greatest priority.
            sort_text: found.suits.then(|| "".into()),
            before: Some(typed),
            after: (0, rest),
            insert: found.insert.into(),
            any_case,
            rank: found.rank,
            replaces: match found.replaces {
                Replaces::Name => None,
                Replaces::Typed => Some((around.0, 0)),
                Replaces::Path => Some(around),
            },
            also: found.name.map(Into::into),
            opens: found.opens,
            ..CompletionItem::new(found.text)
        };
        self.found.await.into_iter().map(item).collect()
    }
}

impl Editor {
    /// Sets what suggestions know of the project.
    pub fn set_project_files(&mut self, files: Option<ProjectFiles>) {
        self.project_files = files;
    }

    /// The path at the caret for which there are suggestions, asked for or while typing: a string in code may be something else,
    /// so typing there brings up none (`SkipAutopopupInStrings`).
    pub(super) fn path_to_suggest(&self, explicit: bool) -> Option<PathPlace> {
        if self.one_line {
            return None;
        }
        let place = self.document.path_at(self.caret_offset())?;
        (explicit || place.kind != PathKind::Text).then_some(place)
    }

    /// Looks for files that go on with a path.
    pub(super) fn suggested_files(&self, place: &PathPlace, presses: usize, cx: &App) -> Option<Files> {
        let caret = self.caret_offset();
        let file = self.document.path()?.to_owned();
        let project = self.project_files.as_ref();
        let (typed, rest) = (self.document.text(place.range.start, caret), self.document.text(caret, place.range.end));
        let name = typed.rsplit('/').next().unwrap_or_default().chars().count();
        let types = FileTypes::get(cx);
        let asked = Asked {
            kind: place.kind,
            files: place.files,
            file,
            root: project.map(|project| project.root.clone()),
            open: project.map(|project| (project.open)(cx)).unwrap_or_default(),
            recent: project.map(|project| (project.recent)(cx)).unwrap_or_default(),
            types,
            list: project.map(|project| project.list.clone()),
            find: project.map(|project| project.find.clone()),
            measure: project.map(|project| project.measure.clone()),
            presses,
            typed,
        };
        let is_extended = asked.is_extended();
        let typed_nothing = asked.mentioned().is_empty();
        Some(Files {
            is_extended,
            is_all: place.kind == PathKind::Shell,
            // Once something is typed the whole project is searched.
            is_incomplete: typed_nothing && matches!(place.kind, PathKind::Mention | PathKind::Prose),
            any_case: is_extended || place.kind == PathKind::Shell,
            typed: name,
            rest: rest.split('/').next().unwrap_or_default().chars().count(),
            around: (caret - place.range.start, place.range.end - caret),
            types,
            kind: place.kind,
            found: cx.background_spawn(async move { asked.find().await }),
        })
    }
}

/// `FileReference.decode`; what isn't quoted right stays.
fn decoded(text: &str) -> String {
    percent_encoding::percent_decode_str(text).decode_utf8().map_or_else(|_| text.to_owned(), |text| text.into_owned())
}

/// `removeBackslashEscapes`, or of those that `special` tells.
fn without_escapes(text: &str, special: impl Fn(char) -> bool) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(c) = characters.next() {
        match characters.peek() {
            Some(next) if c == '\\' && special(*next) => plain.extend(characters.next()),
            _ => plain.push(c),
        }
    }
    plain
}

/// A name as it is written in a path.
fn written(name: &str, kind: PathKind) -> String {
    match kind {
        PathKind::Address => encoded(name),
        // `escapeParentheses`.
        PathKind::Link | PathKind::Image => encoded(name).replace('(', "\\(").replace(')', "\\)"),
        PathKind::Shell => name.chars().flat_map(|c| SHELL_SPECIAL.contains(c).then_some('\\').into_iter().chain([c])).collect(),
        PathKind::Listed | PathKind::Mention | PathKind::Code | PathKind::Prose | PathKind::Text => name.to_owned(),
    }
}

/// What a written path means.
fn read(path: &str, kind: PathKind) -> String {
    match kind {
        PathKind::Address => decoded(path),
        PathKind::Link | PathKind::Image => decoded(&without_escapes(path, |c| c.is_ascii_punctuation())),
        PathKind::Shell => without_escapes(path, |c| SHELL_SPECIAL.contains(c)),
        PathKind::Listed | PathKind::Mention | PathKind::Code | PathKind::Prose | PathKind::Text => path.to_owned(),
    }
}

/// `getTextWithEnvVarReplacement` and `expandUserHome`: where a path of a shell script starts, and how it goes on.
fn shell_start(path: &str) -> (PathStart, &str) {
    let first = path.split('/').next().unwrap_or_default();
    match first.strip_prefix('$') {
        Some(name) => (PathStart::Variable(name.to_owned()), &path[first.len()..]),
        None if first == "~" => (PathStart::Home, &path[first.len()..]),
        None => (PathStart::Folder("/".into()), path),
    }
}

/// The folder that `path`, which only has dots and slashes, leads to from another.
fn above(folder: &MachinePath, path: &str) -> Option<MachinePathBuf> {
    let levels = path.split('/').filter(|name| *name == "..").count();
    folder.ancestors().nth(levels).map(MachinePath::to_owned)
}

/// The path to a file from a folder, with slashes.
fn relative(folder: &MachinePath, file: &MachinePath) -> Option<String> {
    let (from, to): (Vec<_>, Vec<_>) = (folder.components().collect(), file.components().collect());
    let same = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    if same == 0 {
        return None;
    }
    let up = std::iter::repeat_n("..".to_owned(), from.len() - same);
    let down = to[same..].iter().map(|part| part.as_os_str().to_string_lossy().into_owned());
    Some(up.chain(down).collect::<Vec<_>>().join("/"))
}

fn extension(name: &str) -> String {
    name.rsplit_once('.').map(|(_, extension)| extension.to_lowercase()).unwrap_or_default()
}

fn suits(name: &str, files: PathFiles) -> bool {
    match files {
        PathFiles::Any => false,
        PathFiles::Images => IMAGES.contains(&extension(name).as_str()),
        PathFiles::Of(language) => Language::for_path(MachinePath::new(name)).is_some_and(|found| found.name == language),
    }
}

impl Asked {
    /// Whether the whole project is searched (`isExtendedCompletion`).
    fn is_extended(&self) -> bool {
        self.presses > 1 && self.root.is_some() && !matches!(self.kind, PathKind::Shell | PathKind::Prose)
    }

    /// The folders that the path can start from.
    fn starts(&self) -> Vec<MachinePathBuf> {
        let folder = self.file.parent().map(MachinePath::to_owned);
        let root = self.root.clone();
        let is_absolute = self.typed.starts_with('/');
        let disk = MachinePathBuf::from("/");
        match self.kind {
            PathKind::Shell => vec![disk],
            // `isAbsolutePathReference`.
            PathKind::Text if is_absolute => vec![disk],
            PathKind::Image if is_absolute => root.into_iter().chain([disk]).collect(),
            PathKind::Address | PathKind::Listed | PathKind::Link if is_absolute => root.into_iter().collect(),
            PathKind::Address | PathKind::Listed | PathKind::Link => folder.into_iter().collect(),
            PathKind::Prose => Vec::new(),
            _ if self.typed.starts_with("./") || self.typed.starts_with("../") => folder.into_iter().collect(),
            PathKind::Mention | PathKind::Code => root.into_iter().chain(folder).collect(),
            PathKind::Image | PathKind::Text => folder.into_iter().chain(root).collect(),
        }
    }

    /// `OpenedInEditorWeigher` and `SameDirectoryWeigher`.
    fn rank(&self, path: &MachinePath, is_folder: bool) -> u8 {
        match () {
            () if is_folder => 2,
            () if self.open.iter().any(|open| open == path) => 0,
            () if path.parent() == self.file.parent() => 1,
            () => 2,
        }
    }

    async fn files(&self) -> Vec<String> {
        match &self.list {
            Some(list) => list().await,
            None => Vec::new(),
        }
    }

    async fn find(&self) -> Vec<Found> {
        if self.is_extended() {
            return self.in_project().await;
        }
        let mut found = self.in_folders().await;
        if matches!(self.kind, PathKind::Mention | PathKind::Prose) {
            found.extend(self.by_paths().await);
        }
        found
    }

    /// What is typed of a file that a text in Markdown mentions.
    fn mentioned(&self) -> &str {
        self.typed.strip_prefix("./").or_else(|| self.typed.strip_prefix('/')).unwrap_or(&self.typed)
    }

    /// `MarkdownPathCompletionContributor`: files of the project by their paths, the last ones that were open as long as nothing
    /// is typed. IntelliJ looks at a thousand names only, those of libraries among them.
    async fn by_paths(&self) -> Vec<Found> {
        let Some(root) = &self.root else { return Vec::new() };
        let typed = self.mentioned().to_lowercase();
        let parts: Vec<&str> = typed.split('/').filter(|part| !part.is_empty()).collect();
        // `PathMatcher`.
        let matches = |path: &String| {
            let path = path.to_lowercase();
            match parts[..] {
                [] => typed.is_empty(),
                [name] => path.rsplit('/').next().is_some_and(|found| found.contains(name)),
                _ => {
                    let mut left = parts.iter().peekable();
                    for name in path.split('/') {
                        left.next_if(|part| name.contains(**part));
                    }
                    left.peek().is_none()
                }
            }
        };
        let start = &self.typed[..self.typed.len() - self.mentioned().len()];
        let recent = self.recent.iter().take(MAX_RECENT_FILES).filter(|path| path.starts_with(root));
        let recent = recent.filter_map(|path| relative(root, path)).filter(|path| match parts[..] {
            // The list with these goes on while a name is typed, which can be a folder's.
            [name] if !typed.ends_with('/') => path.to_lowercase().contains(name),
            _ => matches(path),
        });
        let mut paths: Vec<(String, bool)> = recent.map(|path| (path, false)).collect();
        let mut seen: HashSet<String> = paths.iter().map(|(path, _)| path.clone()).collect();
        let files = if typed.is_empty() { Vec::new() } else { self.files().await };
        let folders = files.iter().flat_map(|path| path.match_indices('/').map(|(end, _)| path[..end].to_owned()));
        let folders: Vec<String> = folders.filter(|folder| seen.insert(folder.clone())).filter(matches).collect();
        paths.extend(folders.into_iter().map(|folder| (folder, true)));
        paths.extend(files.into_iter().filter(|path| matches(path) && !seen.contains(path)).take(MAX_MENTIONED).map(|path| (path, false)));
        let found = paths.into_iter().map(|(path, is_folder)| Found {
            rank: u8::MAX,
            suits: false,
            file: (root.join(&path), is_folder),
            insert: format!("{start}{path}"),
            name: path.rsplit('/').next().map(str::to_owned),
            replaces: Replaces::Typed,
            text: path,
            tail: String::new(),
            opens: false,
        });
        found.collect()
    }

    /// `getFileReferenceCompletionVariants`: what is in the folders that the path leads to, each name once.
    async fn in_folders(&self) -> Vec<Found> {
        let Some(find) = &self.find else { return Vec::new() };
        let (start, path) = if self.kind == PathKind::Shell { shell_start(&self.typed) } else { (PathStart::Home, self.typed.as_str()) };
        let starts = match self.kind {
            PathKind::Shell => vec![start],
            _ => self.starts().into_iter().map(PathStart::Folder).collect(),
        };
        let path = path.rfind('/').map_or(String::new(), |slash| read(&path[..slash], self.kind));
        let files = find(References { starts, path, with_pictures: self.kind != PathKind::Shell }).await;
        let mut names = HashSet::new();
        let mut found = Vec::new();
        for ReferencedFile { path, is_folder, picture } in files {
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let is_ignored = self.kind != PathKind::Shell && (self.types.is_ignored)(&name);
            if is_ignored || !names.insert(name.clone()) {
                continue;
            }
            let text = written(&name, self.kind);
            let is_address = matches!(self.kind, PathKind::Address | PathKind::Link | PathKind::Image);
            let tail = if is_address && text != name {
                format!(" ({name})")
            } else {
                picture.map_or(String::new(), |(width, height)| format!(" ({width}x{height})"))
            };
            found.push(Found {
                rank: self.rank(&path, is_folder),
                suits: !is_folder && suits(&name, self.files),
                file: (path, is_folder),
                insert: text.clone(),
                name: None,
                replaces: Replaces::Name,
                text,
                tail,
                opens: is_folder && self.kind == PathKind::Shell,
            });
        }
        found
    }

    /// `FilePathCompletionContributor`: the files of the project whose names start with what is typed, in any case, and whose
    /// folders have what is typed before it.
    async fn in_project(&self) -> Vec<Found> {
        let Some((root, folder)) = self.root.as_ref().zip(self.file.parent()) else { return Vec::new() };
        let typed = read(&self.typed, self.kind);
        // `getRelativePathPrefix`.
        let is_relative = typed.starts_with("./") || typed.starts_with("../");
        let up = if is_relative { typed.find(|c| !matches!(c, '.' | '/')).unwrap_or(typed.rfind('/').map_or(0, |end| end + 1)) } else { 0 };
        let within = is_relative.then(|| above(folder, &typed[..up])).flatten();
        let typed = if within.is_some() { &typed[up..] } else { typed.as_str() };
        let (parts, prefix) = typed.rsplit_once('/').unwrap_or(("", typed));
        let (parts, prefix) = (parts.to_lowercase(), prefix.to_lowercase());
        let is_wanted = |name: &str| {
            let is_any = self.files == PathFiles::Any || self.presses > 2;
            name.to_lowercase().starts_with(&prefix) && (is_any || suits(name, self.files))
        };
        let mut open = Vec::new();
        for path in self.files().await {
            let name = path.rsplit('/').next().unwrap_or(&path);
            let file = root.join(&path);
            if !is_wanted(name) || file == self.file || within.as_ref().is_some_and(|within| !file.starts_with(within)) {
                continue;
            }
            // `fileMatchesPathPrefix`.
            let from = within.as_deref().unwrap_or(root);
            let folders =
                file.parent().and_then(|parent| parent.strip_prefix(from).ok()).map(|folders| folders.to_string_lossy().to_lowercase());
            let folders = folders.unwrap_or_default().replace('\\', "/");
            let mut at = 0;
            let mut in_order = parts.split('/').filter(|part| !part.is_empty());
            if !in_order.all(|part| folders[at..].find(part).map(|found| at += found).is_some()) {
                continue;
            }
            open.push((path.clone(), name.to_owned(), file));
        }
        let pictures: Vec<_> =
            open.iter().map(|(.., file)| file.clone()).filter(|file| suits(&file.to_string_lossy(), PathFiles::Images)).collect();
        let sizes = match &self.measure {
            Some(measure) if !pictures.is_empty() => measure(pictures.clone()).await,
            _ => Vec::new(),
        };
        let sizes: HashMap<_, _> = pictures.into_iter().zip(sizes).collect();
        let found = open.into_iter().filter_map(|(path, name, file)| {
            let size = sizes.get(&file).copied().flatten().map(|(width, height)| format!("{width}x{height}"));
            let details = size.into_iter().chain((path != name).then(|| path.clone()));
            let details = details.collect::<Vec<_>>().join(", ");
            Some(Found {
                rank: self.rank(&file, false),
                suits: false,
                insert: self.path_to(root, folder, &path, &file)?,
                file: (file, false),
                name: None,
                replaces: Replaces::Path,
                text: name,
                tail: if details.is_empty() { String::new() } else { format!(" ({details})") },
                opens: false,
            })
        });
        found.collect()
    }

    /// `FileReference.bindToElement`: the path to write for a file.
    fn path_to(&self, root: &MachinePath, folder: &MachinePath, path: &str, file: &MachinePath) -> Option<String> {
        let is_absolute = self.typed.starts_with('/');
        let starts_here = self.typed.starts_with("./");
        let path = match self.kind {
            PathKind::Text if is_absolute => file.to_string_lossy().into_owned(),
            _ if is_absolute => format!("/{path}"),
            PathKind::Mention | PathKind::Code | PathKind::Text if !starts_here && !self.typed.starts_with("../") => path.to_owned(),
            _ => {
                let path = relative(folder, file).or_else(|| relative(root, file))?;
                let keeps_start =
                    starts_here && !path.starts_with("../") && matches!(self.kind, PathKind::Mention | PathKind::Code | PathKind::Text);
                if keeps_start { format!("./{path}") } else { path }
            }
        };
        Some(written(&path, self.kind))
    }
}

#[cfg(test)]
mod tests {
    use jolt_text::references::files_at;

    use super::*;

    /// A folder with files in it, deleted afterwards.
    struct Folder(std::path::PathBuf);

    impl Folder {
        fn new(name: &str, files: &[&str]) -> Self {
            let root = std::env::temp_dir().join(format!("jolt-paths-{name}-{}", std::process::id()));
            for file in files {
                let path = root.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, "").unwrap();
            }
            Self(root)
        }

        /// Asks at the `|` of a path in `file`.
        fn asked(&self, file: &str, path: &str, kind: PathKind, presses: usize) -> Asked {
            let root = MachinePathBuf::from(&self.0);
            let list = move || -> BoxFuture<'static, Vec<String>> {
                let mut found = Vec::new();
                let mut open = vec![root.as_local().unwrap().to_owned()];
                while let Some(folder) = open.pop() {
                    for path in std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()) {
                        if path.is_dir() { open.push(path) } else { found.push(relative(&root, MachinePath::new(&path)).unwrap()) }
                    }
                }
                Box::pin(std::future::ready(found))
            };
            let find = |asked: References| -> BoxFuture<'static, Vec<ReferencedFile>> {
                let folder = |start| match start {
                    PathStart::Folder(folder) => folder,
                    PathStart::Home => std::env::home_dir().unwrap().into(),
                    PathStart::Variable(name) => std::env::var_os(name).unwrap().into(),
                };
                let starts = asked.starts.into_iter().map(folder);
                let files = starts.flat_map(|start| files_at(start.as_local().unwrap(), &asked.path, asked.with_pictures)).collect();
                Box::pin(std::future::ready(files))
            };
            Asked {
                typed: path.split('|').next().unwrap().to_owned(),
                kind,
                files: PathFiles::Any,
                file: self.0.join(file).into(),
                root: Some(MachinePathBuf::from(&self.0)),
                open: Vec::new(),
                recent: vec![self.0.join("docs/x.html").into()],
                types: FileTypes { icon: |_| "", is_ignored: |name| name == ".git" },
                list: Some(Arc::new(list)),
                find: Some(Arc::new(find)),
                measure: None,
                presses,
            }
        }

        fn find(&self, file: &str, path: &str, kind: PathKind, presses: usize) -> Vec<String> {
            shown(self.asked(file, path, kind, presses))
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    /// What is found, in order: the text, the tail and what it inserts if that is something else.
    fn shown(asked: Asked) -> Vec<String> {
        let mut found = futures::executor::block_on(asked.find());
        found.sort_by(|a, b| (a.rank, &a.text, &a.insert).cmp(&(b.rank, &b.text, &b.insert)));
        let line = |found: Found| {
            let insert = if found.insert == found.text { String::new() } else { format!(" -> {}", found.insert) };
            format!("{}{}{insert}", found.text, found.tail)
        };
        found.into_iter().map(line).collect()
    }

    const FILES: &[&str] = &["a.md", "docs/a b.md", "docs/c(d).md", "docs/img/e.txt", "docs/x.html", ".git/config"];

    #[test]
    fn what_is_in_a_folder() {
        let folder = Folder::new("in", FILES);
        let x = "docs/x.html";
        assert_eq!(folder.find(x, "|", PathKind::Address, 1), ["a%20b.md (a b.md)", "c(d).md", "x.html", "img"]);
        assert_eq!(folder.find(x, "|", PathKind::Listed, 1), ["a b.md", "c(d).md", "x.html", "img"]);
        assert_eq!(folder.find(x, "|", PathKind::Link, 1), ["a%20b.md (a b.md)", "c\\(d\\).md (c(d).md)", "x.html", "img"]);
        assert_eq!(folder.find(x, "../|", PathKind::Address, 1), ["a.md", "docs"]);
        assert_eq!(folder.find(x, "/docs/im|g/e.txt", PathKind::Address, 1), folder.find(x, "|", PathKind::Address, 1));
        assert_eq!(folder.find(x, "img/|", PathKind::Address, 1), ["e.txt"]);
        assert_eq!(folder.find(x, "IMG/|", PathKind::Address, 1), [""; 0]);
        // From both folders.
        assert_eq!(
            folder.find(x, "|", PathKind::Image, 1),
            ["a%20b.md (a b.md)", "c\\(d\\).md (c(d).md)", "x.html", "a.md", "docs", "img"]
        );
        assert_eq!(folder.find(x, "docs/|", PathKind::Text, 1), ["a b.md", "c(d).md", "x.html", "img"]);
        assert_eq!(folder.find(x, "./docs/|", PathKind::Text, 1), [""; 0]);
    }

    #[test]
    fn files_mentioned_in_a_text() {
        let folder = Folder::new("md", FILES);
        let (a, prose) = ("docs/a b.md", PathKind::Prose);
        assert_eq!(folder.find(a, "/|", prose, 1), ["docs/x.html -> /docs/x.html"]);
        assert_eq!(folder.find(a, "./X.|", prose, 1), ["docs/x.html -> ./docs/x.html"]);
        assert_eq!(folder.find(a, "/oc/e|", prose, 1), ["docs/img/e.txt -> /docs/img/e.txt"]);
        assert_eq!(folder.find(a, "/e/oc|", prose, 1), [""; 0]);
        // A folder, and what was open last in one that is called so.
        assert_eq!(folder.find(a, "/oc|", prose, 1), ["docs -> /docs", "docs/x.html -> /docs/x.html"]);
        assert_eq!(folder.find(a, "|", PathKind::Mention, 1), ["a b.md", "c(d).md", "x.html", "a.md", "docs", "img", "docs/x.html"]);
        assert_eq!(folder.find(a, "docs/e|", PathKind::Mention, 1), ["a b.md", "c(d).md", "x.html", "img", "docs/img/e.txt"]);
    }

    #[test]
    fn a_path_of_a_shell() {
        let folder = Folder::new("sh", FILES);
        let path = format!("{}/docs/|", folder.0.display());
        if cfg!(unix) {
            assert_eq!(folder.find("a.sh", &path, PathKind::Shell, 2), ["a\\ b.md", "c\\(d\\).md", "img", "x.html"]);
        }
    }

    #[test]
    fn files_of_the_project() {
        let folder = Folder::new("all", FILES);
        let (x, address) = ("docs/x.html", PathKind::Address);
        assert_eq!(folder.find(x, "|", address, 1).len(), 4);
        assert_eq!(folder.find(x, "A|", address, 2), ["a b.md (docs/a b.md) -> a%20b.md", "a.md -> ../a.md"]);
        assert_eq!(folder.find(x, "/a|", address, 2), ["a b.md (docs/a b.md) -> /docs/a%20b.md", "a.md -> /a.md"]);
        assert_eq!(folder.find(x, "./|", address, 2).len(), 3);
        assert_eq!(folder.find(x, "im/e|", address, 2), ["e.txt (docs/img/e.txt) -> img/e.txt"]);
        assert_eq!(folder.find(x, "im/docs/e|", address, 2), [""; 0]);
        assert_eq!(folder.find(x, "e|", PathKind::Text, 2), ["e.txt (docs/img/e.txt) -> docs/img/e.txt"]);
        assert_eq!(folder.find(x, "./e|", PathKind::Text, 2), ["e.txt (docs/img/e.txt) -> ./img/e.txt"]);
        let of = |files, presses| shown(Asked { files, ..folder.asked(x, "|", address, presses) });
        assert_eq!(of(PathFiles::Of("markdown"), 2).len(), 3);
        assert_eq!(of(PathFiles::Of("markdown"), 3).len(), 5);
        assert_eq!(of(PathFiles::Images, 2).len(), 0);
    }

    #[test]
    fn names_in_addresses() {
        assert_eq!(encoded("é b%[1]#?.png"), "é%20b%25%5B1%5D%23%3F.png");
        assert_eq!(decoded("%C3%A9%20b%"), "é b%");
        assert_eq!(read("a\\(b\\)%20c", PathKind::Link), "a(b) c");
        assert_eq!(read("a\\ b\\c", PathKind::Shell), "a b\\c");
    }
}
