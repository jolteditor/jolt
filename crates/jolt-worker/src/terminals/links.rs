// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/terminal/backend/src/com/intellij/terminal/backend/hyperlinks/filter/TerminalAbsolutePathLinkFinder.kt
// - plugins/terminal/backend/src/com/intellij/terminal/backend/hyperlinks/filter/TerminalRelativePathLinkFinder.kt
// - plugins/terminal/backend/src/com/intellij/terminal/backend/hyperlinks/filter/TerminalGenericFileFilter.kt
// - plugins/terminal/backend/src/com/intellij/terminal/backend/hyperlinks/filter/terminalFileLinks.kt

//! Finds paths of existing files in a line of a terminal: absolute ones, those in the home (`~/`), and those relative to the folder
//! of the shell. A path can be followed by a line and a column.

use std::ops::Range;
use std::path::{Component, Path, PathBuf};

/// The longest name of a file.
const FILENAME_MAX: usize = 255;
const PATH_MIN: usize = 2;
/// How many characters after an absolute path are taken for punctuation.
const MAX_TRAILING_PUNCTUATION: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Normal,
    Path,
    CanceledPath,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Folder,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// In bytes, with the position.
    pub range: Range<usize>,
    pub path: PathBuf,
    pub kind: Kind,
    /// Line and column, counted from 1.
    pub position: Option<(u32, u32)>,
}

/// Follows symbolic links. `None` if there is no such file, or if it is something else, such as a device.
pub fn kind_of(path: &Path) -> Option<Kind> {
    let found = std::fs::metadata(path).ok()?;
    if found.is_dir() { Some(Kind::Folder) } else { found.is_file().then_some(Kind::File) }
}

/// The paths in `text`, in order. `look_up` returns the kind of an existing file.
pub fn find(text: &str, folder: Option<&Path>, home: Option<&Path>, look_up: &dyn Fn(&Path) -> Option<Kind>) -> Vec<Found> {
    let line = Characters::new(text);
    let mut found = Absolute::new(&line, home, look_up).find();
    if let Some(folder) = folder {
        found.extend(Relative { line: &line, look_up, folder, dir: folder.into(), start: 0, segment: 0, links: Vec::new() }.find());
    }
    found.sort_by_key(|link| link.range.start);
    found
}

struct Characters<'a> {
    text: &'a str,
    chars: Vec<char>,
    /// The offset of each character in bytes, and the length of the text.
    offsets: Vec<usize>,
}

impl<'a> Characters<'a> {
    fn new(text: &'a str) -> Self {
        let offsets = text.char_indices().map(|(at, _)| at).chain([text.len()]).collect();
        Self { text, chars: text.chars().collect(), offsets }
    }

    fn len(&self) -> usize {
        self.chars.len()
    }

    /// A space after the end.
    fn at(&self, index: usize) -> char {
        self.chars.get(index).copied().unwrap_or(' ')
    }

    fn slice(&self, range: Range<usize>) -> &'a str {
        &self.text[self.offsets[range.start]..self.offsets[range.end]]
    }

    fn starts_with(&self, text: &str, at: usize) -> bool {
        text.chars().enumerate().all(|(index, char)| self.chars.get(at + index) == Some(&char))
    }

    /// The number at `at` and the index after it. As in `takeNumberFromIndex`, one at the end of the line counts, and one with 7 digits
    /// or more doesn't.
    fn number(&self, at: usize) -> Option<(u32, usize)> {
        let digits = self.chars[at.min(self.len())..].iter().take_while(|char| char.is_ascii_digit()).count();
        let number = self.slice(at.min(self.len())..at.min(self.len()) + digits);
        Some((number.parse().ok().filter(|_| digits < 7)?, at + digits))
    }

    fn range(&self, range: Range<usize>) -> Range<usize> {
        self.offsets[range.start]..self.offsets[range.end]
    }
}

struct Position {
    line: u32,
    column: u32,
    end: usize,
}

/// The position after a path that ends with the colon at `colon`: `path:1`, `path:1:2`, `path:1-3`, `path: (1, 2)` or `path: 1: message`.
/// In `path:1:message`, the second colon isn't part of it, unlike in IntelliJ, where the path has no link then.
fn position_at(line: &Characters, colon: usize) -> Option<Position> {
    if line.starts_with(" (", colon + 1) {
        let (number, at) = line.number(colon + 3)?;
        let (column, at) = line.number(at + 2).filter(|_| line.starts_with(", ", at))?;
        return (line.at(at) == ')').then_some(Position { line: number, column, end: at + 1 });
    }
    if line.at(colon + 1) == ' ' {
        // Without the second colon and the space, the number might not be a line, as in a time.
        let (number, at) = line.number(colon + 2)?;
        return (line.at(at) == ':' && line.at(at + 1).is_whitespace()).then_some(Position { line: number, column: 1, end: at });
    }
    let (number, end) = line.number(colon + 1)?;
    let next = line.number(end + 1);
    Some(match (line.at(end), next) {
        ('-', Some((_, end))) => Position { line: number, column: 1, end },
        (':', Some((column, end))) => Position { line: number, column, end },
        ('-', None) => Position { line: number, column: 1, end: end + 1 },
        _ => Position { line: number, column: 1, end },
    })
}

/// Whether it ends a path in a text. A dot isn't one of them.
fn is_non_path_char(char: char) -> bool {
    char.is_whitespace() || "()[]<>{}\"'`:;,=|^!?*".contains(char)
}

fn is_separator(char: char) -> bool {
    matches!(char, '/' | '\\')
}

/// Windows removes dots and spaces at the end of a name.
fn is_trimmed_by_windows(path: &str) -> bool {
    let name = path.rsplit(is_separator).next().unwrap_or(path);
    cfg!(windows) && path.ends_with(['.', ' ']) && name != "." && name != ".."
}

struct Absolute<'a> {
    line: &'a Characters<'a>,
    home: Option<&'a Path>,
    look_up: &'a dyn Fn(&Path) -> Option<Kind>,
    links: Vec<Found>,
    state: State,
    start: usize,
    /// The start of the path's last name.
    segment: usize,
    candidate: Option<Found>,
    at: usize,
    has_whitespace: bool,
}

impl<'a> Absolute<'a> {
    fn new(line: &'a Characters<'a>, home: Option<&'a Path>, look_up: &'a dyn Fn(&Path) -> Option<Kind>) -> Self {
        Self {
            line,
            home,
            look_up,
            links: Vec::new(),
            state: State::Normal,
            start: 0,
            segment: 0,
            candidate: None,
            at: 0,
            has_whitespace: false,
        }
    }

    fn enter(&mut self, state: State) {
        self.state = state;
        if state == State::Path {
            (self.start, self.segment, self.has_whitespace) = (self.at, self.at, false);
        }
        self.links.extend(self.candidate.take());
    }

    /// The link of the file whose path ends at `end`. It goes on to `at`, which can be after a position.
    fn valid(&self, end: usize, position: Option<&Position>, trims: bool) -> Option<Found> {
        let (path, kind, found_end) = self.file(end, trims)?;
        let is_trimmed = found_end < end;
        // After punctuation, a position belongs to the text.
        let position = position.filter(|_| !is_trimmed).map(|position| (position.line, position.column));
        let range = self.line.range(self.start..if is_trimmed { found_end } else { self.at });
        Some(Found { range, path, kind, position })
    }

    /// The file at the path up to `end`, or up to the punctuation before it, and the end of its path.
    fn file(&self, end: usize, trims: bool) -> Option<(PathBuf, Kind, usize)> {
        if end.saturating_sub(self.segment) > FILENAME_MAX {
            return None;
        }
        let mut at = end;
        loop {
            if let Some((path, kind)) = self.resolve(at) {
                return Some((path, kind, at));
            }
            let can_trim = trims && end - at < MAX_TRAILING_PUNCTUATION && at > self.segment;
            if !can_trim || !(self.line.at(at - 1) == '.' || is_non_path_char(self.line.at(at - 1))) {
                return None;
            }
            at -= 1;
        }
    }

    fn resolve(&self, end: usize) -> Option<(PathBuf, Kind)> {
        if end < self.start + PATH_MIN {
            return None;
        }
        let path = self.line.slice(self.start..end);
        // Slashes alone, such as in "[10 / 1,000]".
        if path.chars().all(is_separator) || is_trimmed_by_windows(path) {
            return None;
        }
        let path = match path.strip_prefix('~') {
            Some(rest) => self.home?.join(rest.trim_start_matches(is_separator)),
            None => PathBuf::from(path),
        };
        // `SPECIAL_FS_ROOTS`
        let is_special = cfg!(unix) && ["/dev", "/proc", "/sys"].iter().any(|root| path.starts_with(root));
        let kind = (path.is_absolute() && !is_special).then(|| (self.look_up)(&path))??;
        Some((path, kind))
    }

    /// Whether the folder of the path exists. If it doesn't, no longer path can exist either.
    fn has_folder(&self) -> bool {
        // Only a root or `~` is before the last separator.
        self.segment <= self.start + 2 || self.file(self.segment - 1, false).is_some()
    }

    fn find(mut self) -> Vec<Found> {
        while self.at < self.line.len() {
            match self.state {
                State::Normal => self.look_for_start(),
                State::Path => self.follow_path(),
                State::CanceledPath if self.line.at(self.at).is_whitespace() => self.enter(State::Normal),
                State::CanceledPath => {}
            }
            self.at += 1;
        }
        if self.state == State::Path && !self.line.at(self.at - 1).is_whitespace() {
            self.candidate = self.valid(self.at, None, true).or(self.candidate.take());
        }
        self.links.extend(self.candidate.take());
        self.links
    }

    fn look_for_start(&mut self) {
        let next = self.line.at(self.at + 1);
        match self.line.at(self.at) {
            '/' if next == '/' => self.enter(State::CanceledPath),
            '/' => self.enter(State::Path),
            '~' if is_separator(next) => self.enter(State::Path),
            'A'..='Z' if next == ':' && is_separator(self.line.at(self.at + 2)) => {
                self.enter(State::Path);
                self.at += 2;
            }
            _ => {}
        }
    }

    fn follow_path(&mut self) {
        if self.at - self.segment.min(self.at) > FILENAME_MAX {
            return self.enter(State::CanceledPath);
        }
        let at = self.at;
        let before = |back: usize| self.line.at(at - back);
        match self.line.at(at) {
            char if is_separator(char) => {
                self.segment = at + 1;
                // One without whitespace is looked up at its end.
                if self.has_whitespace && at - self.start > 1 && self.valid(at, None, false).is_none() {
                    // It can be the start of another path. IntelliJ only takes one after whitespace, not after a quote.
                    if at > self.start + 2 && before(1) == '~' && is_non_path_char(before(2)) {
                        self.at -= 3;
                        self.enter(State::Normal);
                    } else if at > self.start + 1 && is_non_path_char(before(1)) {
                        self.at -= 2;
                        self.enter(State::Normal);
                    } else {
                        self.enter(State::CanceledPath);
                    }
                }
            }
            ':' => {
                let position = position_at(self.line, at);
                self.at = position.as_ref().map_or(at, |position| position.end);
                if let Some(found) = self.valid(at, position.as_ref(), true) {
                    self.candidate = Some(found);
                } else {
                    self.at = at;
                    // The letter before it can be a drive.
                    if at > self.start + 1 && self.line.at(at - 1).is_ascii_uppercase() && is_separator(self.line.at(at + 1)) {
                        self.at -= 2;
                    }
                }
                self.enter(State::Normal);
            }
            // Names can have spaces, and one path can be the start of another.
            char if char.is_whitespace() => {
                let is_first = !std::mem::replace(&mut self.has_whitespace, true);
                if let Some(found) = self.valid(at, None, true) {
                    self.candidate = Some(found);
                } else if is_first && !self.has_folder() {
                    self.enter(State::Normal);
                }
            }
            _ => {}
        }
    }
}

struct Relative<'a> {
    line: &'a Characters<'a>,
    look_up: &'a dyn Fn(&Path) -> Option<Kind>,
    folder: &'a Path,
    dir: PathBuf,
    start: usize,
    segment: usize,
    links: Vec<Found>,
}

impl Relative<'_> {
    fn can_start(&self, at: usize) -> bool {
        let char = self.line.at(at);
        let is_drive = cfg!(windows) && char.is_ascii_alphabetic() && self.line.at(at + 1) == ':';
        !is_non_path_char(char) && !"/\\~#$%&+".contains(char) && !is_drive && (at == 0 || is_non_path_char(self.line.at(at - 1)))
    }

    fn child(&self, name: &str) -> Option<(PathBuf, Kind)> {
        match name {
            "." => return Some((self.dir.clone(), Kind::Folder)),
            ".." => return Some((self.dir.parent()?.into(), Kind::Folder)),
            _ if is_trimmed_by_windows(name) => return None,
            _ => {}
        }
        let is_name = matches!(Path::new(name).components().next(), Some(Component::Normal(_)));
        let path = is_name.then(|| self.dir.join(name))?;
        let kind = (self.look_up)(&path)?;
        Some((path, kind))
    }

    fn add(&mut self, end: usize, position: Option<&Position>, is_checked: bool) {
        let link_end = position.map_or(end, |position| position.end);
        let next = self.line.at(link_end);
        let is_apart = is_non_path_char(next) || next == '.' && is_non_path_char(self.line.at(link_end + 1));
        if end < self.start + PATH_MIN || is_checked && !is_apart {
            return;
        }
        let name = self.line.slice(self.segment.min(end)..end);
        if self.start == self.segment && matches!(name, "." | "..") {
            return;
        }
        let found = if name.is_empty() { Some((self.dir.clone(), Kind::Folder)) } else { self.child(name) };
        let Some((path, kind)) = found else { return };
        let position = position.map(|position| (position.line, position.column));
        self.links.push(Found { range: self.line.range(self.start..link_end), path, kind, position });
    }

    /// Dots at the end belong to the text.
    fn add_without_dots(&mut self, mut end: usize) {
        while end > 0 && self.line.at(end - 1) == '.' {
            end -= 1;
        }
        self.add(end, None, false);
    }

    fn find(mut self) -> Vec<Found> {
        let (mut state, mut at) = (State::Normal, 0);
        while at < self.line.len() {
            let char = self.line.at(at);
            match state {
                State::Normal if self.can_start(at) => {
                    state = State::Path;
                    (self.start, self.segment, self.dir) = (at, at, self.folder.into());
                }
                State::Normal => {}
                State::Path if at - self.segment > FILENAME_MAX => state = State::CanceledPath,
                State::Path if is_separator(char) => match self.child(self.line.slice(self.segment..at)) {
                    Some((folder, Kind::Folder)) => (self.segment, self.dir) = (at + 1, folder),
                    _ => state = State::CanceledPath,
                },
                State::Path if char == ':' => {
                    let position = position_at(self.line, at);
                    self.add(at, position.as_ref(), true);
                    at = position.map_or(at, |position| position.end - 1);
                    state = State::CanceledPath;
                }
                State::Path if is_non_path_char(char) => {
                    self.add_without_dots(at);
                    state = State::Normal;
                }
                State::Path => {}
                State::CanceledPath if is_non_path_char(char) => state = State::Normal,
                State::CanceledPath => {}
            }
            at += 1;
        }
        if state == State::Path {
            self.add_without_dots(at);
        }
        self.links
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const HOME: &str = "/home/user";

    /// `files` are the only files, and all folders above them exist. The expected links are marked with `⟦` and `⟧`.
    fn check(folder: &str, files: &[&str], marked: &str) -> Vec<Found> {
        let look_up = |path: &Path| {
            let is_folder = |file: &&str| Path::new(file) != path && Path::new(file).starts_with(path);
            let is_file = files.iter().any(|file| Path::new(file) == path);
            if is_file { Some(Kind::File) } else { files.iter().any(|file| is_folder(&file)).then_some(Kind::Folder) }
        };
        let text = marked.replace(['⟦', '⟧'], "");
        let found = find(&text, Some(Path::new(folder)), Some(Path::new(HOME)), &look_up);
        let mut shown = text.clone();
        for link in found.iter().rev() {
            shown.insert(link.range.end, '⟧');
            shown.insert(link.range.start, '⟦');
        }
        assert_eq!(shown, marked);
        found
    }

    #[test]
    fn absolute_paths_are_found() {
        let files = [
            "/path/to/file",
            "/path/to/file/with space",
            "/path/to/my dir/file",
            "/q/a.txt",
            "/q/my dir/a.txt",
            "/q/Copy (1)",
            "/q/dir./x",
            "/q/dir/x",
            "/q/other/x",
            "/work projects 2/x",
            "/home/user/foo",
        ];
        for marked in [
            "see ⟦/path/to/file⟧ and ⟦/q/a.txt⟧",
            "⟦/path/to/file:10⟧ ⟦/path/to/file:10:2⟧ ⟦/path/to/file:10-12⟧ ⟦/path/to/file: (5, 71)⟧: text",
            "⟦/path/to/file⟧:12345678 is too large",
            "⟦/path/to/file:3⟧: error, ⟦/path/to/file:3⟧:error",
            "error in ⟦/path/to/file:10-⟧ see details",
            "⟦/path/to/file/with space⟧ and more",
            "⟦/path/to/my dir/file:3⟧",
            "In folder ⟦/work projects 2⟧",
            "\"⟦/q/a.txt⟧\" '⟦/q/a.txt⟧' `⟦/q/a.txt⟧`",
            "(⟦/q/a.txt⟧) [⟦/q/a.txt⟧]",
            "<⟦/q/a.txt⟧> {⟦/q/a.txt⟧}",
            "see ⟦/q/a.txt⟧.",
            "⟦/q/a.txt⟧, next",
            "(⟦/q/a.txt:10:2⟧)",
            "open \"⟦/q/my dir/a.txt⟧\".",
            "\"⟦/q/Copy (1)⟧\"",
            "\"⟦/q/dir.⟧\"",
            "\"⟦/q/other⟧.\"",
            "\"⟦/q/dir/⟧\"",
            "\"⟦/q/a.txt⟧\":10 and ⟦/q/a.txt:10:2⟧",
            "[1,234 / 5,678] Doing Something",
            "https://path/to/file //path/to/file",
            "/missing/file and so on",
            "/dev/null",
            "吃 ⟦/q/a.txt⟧ 葡萄",
            "⟦~/foo⟧ \"⟦~/foo:3⟧\" ~foo ⟦~/⟧",
        ] {
            check("/none", &files, marked);
        }
        let found = check("/none", &files, "⟦~/foo:7:8⟧");
        assert_eq!(found[0].path, Path::new("/home/user/foo"));
        assert_eq!((found[0].kind, found[0].position), (Kind::File, Some((7, 8))));
        assert_eq!(check("/none", &files, "⟦/q/dir/⟧")[0].kind, Kind::Folder);
    }

    #[test]
    fn relative_paths_are_found() {
        let files = ["/project/src/Main.kt", "/project/test/Test.kt", "/project/lib/Util.kt", "/project/README.md", "/project/12"];
        for marked in [
            "⟦src/Main.kt⟧",
            "⟦src/Main.kt:42⟧",
            "⟦src/Main.kt: (10, 5)⟧",
            "Compare ⟦src/Main.kt⟧ with ⟦test/Test.kt⟧",
            "src/NonExistent.kt",
            "⟦/project/src/Main.kt⟧ and ⟦src/Main.kt⟧",
            "~/src/Main.kt",
            "Error in ⟦./src/Main.kt:10:2⟧",
            "(⟦src/Main.kt:3⟧) ⟦src/Main.kt⟧. ⟦src/Main.kt⟧...",
            "See ⟦src/Main.kt:10:20⟧.",
            ". .. ... cd .., stop",
            "⟦src/Main.kt: 12⟧: unexpected token",
            "⟦src/Main.kt⟧: 42 lines",
            "⟦src/Main.kt⟧: 10:30 backup",
            "tar --create --file=⟦./lib/Util.kt⟧ --directory=⟦src⟧  ⟦src/Main.kt⟧",
            "cp -r ⟦./lib/⟧ ⟦src/⟧",
            "  --> ⟦src/Main.kt:3:5⟧",
            "⟦src/Main.kt:3⟧:fun main()",
            "src/Main.kt:3x",
        ] {
            check("/project", &files, marked);
        }
        check("/project/src", &files, "From ⟦./Main.kt⟧ to ⟦../test/Test.kt⟧");
        let found = check("/project/src", &files, "⟦../test/Test.kt:10⟧");
        assert_eq!((found[0].path.as_path(), found[0].position), (Path::new("/project/test/Test.kt"), Some((10, 1))));
    }
}
