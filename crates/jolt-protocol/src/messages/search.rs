//! The searches in a project, and what they find.

use std::ops::Range;

use jolt_text::encodings::ProjectEncodings;
use jolt_text::search::SearchOptions;
use jolt_text::snippet::Snippet;
use jolt_text::usages::UsageKind;

use super::{ContentHash, WorkerPath};

/// Which files a search goes through.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchScope {
    /// The folder that is searched.
    pub folder: WorkerPath,
    pub project: WorkerPath,
    pub files: SearchedFiles,
    /// The lines that say what every project excludes.
    pub default_exclusions: Vec<String>,
    /// The files of scopes with the same number are listed once, as for the searches of a popup while it is open.
    pub listing: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SearchedFiles {
    /// The project's.
    Project,
    /// What Git ignores, too.
    Everything,
    /// The project's files in the folder. In a folder that the project excludes, all.
    Subdirectories,
    /// Those right in the folder.
    Directory,
    /// Those that Git tracks.
    Tracked,
    These {
        paths: Vec<WorkerPath>,
    },
    /// Those changed since the last commit.
    Changed,
    /// Only the lines that were changed since the last commit, in a file or in all.
    ChangedLines {
        file: Option<WorkerPath>,
    },
}

/// Lists the files of a scope, in the order of their paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListSearchedFiles {
    pub scope: SearchScope,
}

/// Finds out which paths are in a scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckSearchScope {
    pub scope: SearchScope,
    pub paths: Vec<WorkerPath>,
}

/// Finds out which names more than one file of the scope has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindSharedNames {
    pub scope: SearchScope,
    pub names: Vec<String>,
}

/// How the texts of files are read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchedTexts {
    pub encodings: ProjectEncodings,
    pub unsaved: Vec<UnsavedText>,
}

/// What a file's text is in Jolt while it isn't saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnsavedText {
    pub path: WorkerPath,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchPattern {
    pub text: String,
    pub options: SearchOptions,
}

/// Finds text in the files of a scope. Each file with matches is an answer, and the end of the search is the last one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindText {
    pub scope: SearchScope,
    pub texts: SearchedTexts,
    /// `None` to find the files themselves.
    pub pattern: Option<SearchPattern>,
    /// Which file names are searched. Empty for all.
    pub mask: String,
    /// The files that are searched first.
    pub open: Vec<WorkerPath>,
    pub configuration: ConfigurationFiles,
    /// How many matches are found at most.
    pub limit: usize,
    pub rows: MatchRows,
    /// Where an earlier search ended, to go on there.
    pub after: Option<SearchPosition>,
    /// What was found before in the file that the search goes on in. If its text is another one by now, they are left out.
    pub found_before: Vec<Range<usize>>,
}

/// What becomes of the project's configuration files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfigurationFiles {
    Searched,
    LeftOut,
    /// They are left out, but the end of the search tells whether there are matches in them.
    Checked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchRows {
    PerLine,
    PerMatch,
    /// One for each match, with the kind of usage that it is.
    Usages,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchPosition {
    pub file: WorkerPath,
    /// How many matches of the file were found.
    pub taken: usize,
    /// That of the file's text, if matches of it were found.
    pub hash: Option<ContentHash>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TextFound {
    File(FileMatches),
    End(SearchEnd),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchEnd {
    /// `None` if all files were searched.
    pub after: Option<SearchPosition>,
    /// Whether there are matches in the project's configuration files, which weren't searched.
    pub is_in_configuration: bool,
}

/// The matches in a file.
#[derive(Clone, Debug, PartialEq)]
pub struct FileMatches {
    pub path: WorkerPath,
    /// The file's name. If other files of the scope have the same, with the folders that differ.
    pub name: String,
    pub hash: ContentHash,
    pub count: usize,
    pub rows: Vec<MatchRow>,
}

/// Matches of a line that are shown in a row.
#[derive(Clone, Debug, PartialEq)]
pub struct MatchRow {
    pub line: usize,
    pub matches: Vec<Range<usize>>,
    pub usage: UsageKind,
    pub text: Snippet,
    /// The text with all matches of the line marked. Only the first of several rows of a line has it.
    pub merged_text: Option<Snippet>,
}

/// Finds files and folders by their names, the best matches first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindFiles {
    pub scope: SearchScope,
    pub pattern: String,
    /// The names of the file types that are left out.
    pub hidden_types: Vec<String>,
    pub limit: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FoundFiles {
    pub files: Vec<FoundFile>,
    /// Whether more were found than the limit allows.
    pub has_more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundFile {
    pub path: WorkerPath,
    pub name: String,
    pub is_folder: bool,
    /// How well it matches.
    pub weight: i32,
    /// The parts of the name that match.
    pub matches: Vec<Range<usize>>,
}

/// Describes the usages at places that a language server found. Each file with usages in the scope is an answer, and the last one
/// tells how many places are outside of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FindUsagesAt {
    pub scope: SearchScope,
    pub texts: SearchedTexts,
    pub files: Vec<PlacesInFile>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacesInFile {
    pub path: WorkerPath,
    pub places: Vec<PlaceInFile>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaceInFile {
    pub start: LinePosition,
    pub end: LinePosition,
}

/// In UTF-16 code units from the start of the line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinePosition {
    pub line: u32,
    pub character: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UsagesFound {
    File(FileMatches),
    Outside(usize),
}

/// Finds out what matches would be replaced by. Nothing is changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanReplacements {
    pub texts: SearchedTexts,
    pub pattern: SearchPattern,
    pub replacement: String,
    pub files: Vec<PlacesToReplace>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacesToReplace {
    pub path: WorkerPath,
    /// That of the text that the places were found in. Without it, or if the text is another one, only what matches still is
    /// replaced.
    pub hash: Option<ContentHash>,
    pub places: Vec<Range<usize>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedReplacements {
    pub files: Vec<FileReplacement>,
    pub malformed: Vec<MalformedReplacement>,
}

/// The part of a file's text that is replaced, from the first place to the last one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileReplacement {
    pub path: WorkerPath,
    pub hash: ContentHash,
    pub range: Range<usize>,
    pub text: String,
}

/// A place that has no replacement, as the text for it has an error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MalformedReplacement {
    /// Its index among all places of the request.
    pub place: usize,
    pub message: String,
}
