//! Those of `proto/search.proto`, `proto/search_matches.proto` and `proto/search_scope.proto`.

use std::collections::HashMap;
use std::ops::Range;

use jolt_syntax::Keys;
use jolt_text::charset::Charset;
use jolt_text::encodings::ProjectEncodings;
use jolt_text::search::{SearchContext, SearchOptions};
use jolt_text::snippet::{Chunk, Snippet};
use jolt_text::usages::UsageKind;

use super::{Field, NOT_KNOWN, Unknown, read};
use crate::messages::{
    CheckSearchScope, ConfigurationFiles, FileMatches, FileReplacement, FindFiles, FindSharedNames, FindText, FindUsagesAt, FoundFile,
    FoundFiles, LinePosition, ListSearchedFiles, MalformedReplacement, MatchRow, MatchRows, PlaceInFile, PlacesInFile, PlacesToReplace,
    PlanReplacements, PlannedReplacements, SearchEnd, SearchPattern, SearchPosition, SearchScope, SearchedFiles, SearchedTexts, TextFound,
    UnsavedText, UsagesFound,
};
use crate::{WorkerPath, wire};

messages! {
    SearchScope = SearchScope { folder, project, files, default_exclusions, listing }
    ListSearchedFiles = ListSearchedFiles { scope }
    CheckSearchScope = CheckSearchScope { scope, paths }
    FindSharedNames = FindSharedNames { scope, names }
    UnsavedText = UnsavedText { path, text }
    SearchPattern = SearchPattern { text, options }
    SearchOptions = SearchOptions { case_sensitive, whole_words, regex, preserve_case, context }
    FindText = FindText { scope, texts, pattern, mask, open, configuration, limit, rows, after, found_before }
    SearchPosition = SearchPosition { file, taken, hash }
    SearchEnd = SearchEnd { after, is_in_configuration }
    FindFiles = FindFiles { scope, pattern, hidden_types, limit }
    FoundFiles = FindFilesAnswer { files, has_more }
    FoundFile = FoundFile { path, name, is_folder, weight, matches }
    FindUsagesAt = FindUsagesAt { scope, texts, files }
    PlacesInFile = PlacesInFile { path, places }
    PlaceInFile = PlaceInFile { start, end }
    LinePosition = LinePosition { line, character }
    PlanReplacements = PlanReplacements { texts, pattern, replacement, files }
    PlacesToReplace = PlacesToReplace { path, hash, places }
    PlannedReplacements = PlanReplacementsAnswer { files, malformed }
    FileReplacement = FileReplacement { path, hash, range, text }
    MalformedReplacement = MalformedReplacement { place, message }
}

wrapped! {
    Vec<WorkerPath> = ListSearchedFilesAnswer { files }
    Vec<bool> = CheckSearchScopeAnswer { are_in }
    Vec<String> = FindSharedNamesAnswer { names }
}

values! {
    ConfigurationFiles = ConfigurationFiles {
        Searched = Searched,
        LeftOut = LeftOut,
        Checked = Checked,
    }
    MatchRows = MatchRows {
        PerLine = PerLine,
        PerMatch = PerMatch,
        Usages = Usages,
    }
    UsageKind = UsageKind {
        Unclassified = Unclassified,
        Comment = Comment,
        Literal = Literal,
    }
    SearchContext = SearchContext {
        Any = Any,
        InComments = InComments,
        InStringLiterals = InStringLiterals,
        ExceptComments = ExceptComments,
        ExceptStringLiterals = ExceptStringLiterals,
        ExceptCommentsAndStringLiterals = ExceptCommentsAndStringLiterals,
    }
}

choices! {
    SearchedFiles = SearchedFiles in searched_files {
        Project,
        Everything,
        Subdirectories,
        Directory,
        Tracked,
        These { paths } as SearchedPaths,
        Changed,
        ChangedLines { file } as SearchedLines,
    }
    TextFound = FindTextAnswer in find_text_answer {
        File(file),
        End(end),
    }
    UsagesFound = FindUsagesAtAnswer in find_usages_at_answer {
        File(file),
        Outside(outside),
    }
}

impl Field<wire::TextRange> for Range<usize> {
    fn into_wire(self) -> wire::TextRange {
        wire::TextRange { start: self.start.into_wire(), end: self.end.into_wire() }
    }

    fn from_wire(wire: wire::TextRange) -> Result<Self, Unknown> {
        Ok(read(wire.start, "start")?..read(wire.end, "end")?)
    }
}

super::required!(Range<usize> = TextRange);

impl Field<String> for Charset {
    fn into_wire(self) -> String {
        self.name().to_owned()
    }

    fn from_wire(wire: String) -> Result<Self, Unknown> {
        Self::named(&wire).ok_or(NOT_KNOWN)
    }
}

impl Field<wire::SearchedTexts> for SearchedTexts {
    fn into_wire(self) -> wire::SearchedTexts {
        let ProjectEncodings { files, usual, properties } = self.encodings;
        let encodings = files.into_iter().map(|(path, charset)| wire::ChosenEncoding {
            path: WorkerPath::of_this_computer(&path).into_wire(),
            charset: charset.into_wire(),
        });
        wire::SearchedTexts {
            encodings: encodings.collect(),
            usual_encoding: usual.into_wire(),
            properties_encoding: properties.into_wire(),
            unsaved: self.unsaved.into_wire(),
        }
    }

    fn from_wire(wire: wire::SearchedTexts) -> Result<Self, Unknown> {
        let mut files = std::collections::BTreeMap::new();
        for chosen in wire.encodings {
            let path: WorkerPath = read(chosen.path, "path")?;
            // One of another system is none here.
            if let Some(path) = path.to_path_buf() {
                files.insert(path, read(chosen.charset, "charset")?);
            }
        }
        let encodings = ProjectEncodings {
            files,
            usual: read(wire.usual_encoding, "usual_encoding")?,
            properties: read(wire.properties_encoding, "properties_encoding")?,
        };
        Ok(Self { encodings, unsaved: read(wire.unsaved, "unsaved")? })
    }
}

super::required!(SearchedTexts = SearchedTexts);

/// The keys that a file's rows have, each list once.
#[derive(Default)]
struct Highlights {
    all: Vec<wire::MatchHighlight>,
    indexes: HashMap<Keys, u32>,
}

impl Highlights {
    fn text(&mut self, snippet: Snippet) -> wire::MatchText {
        let part = |chunk: Chunk| {
            let highlight = if chunk.keys.is_empty() { 0 } else { self.index(chunk.keys) };
            wire::MatchTextPart { text: chunk.text, is_matched: chunk.matched, highlight }
        };
        wire::MatchText { parts: snippet.into_iter().map(part).collect() }
    }

    /// From 1.
    fn index(&mut self, keys: Keys) -> u32 {
        *self.indexes.entry(keys).or_insert_with(|| {
            self.all.push(wire::MatchHighlight { keys: keys.iter().map(|key| (*key).to_owned()).collect() });
            self.all.len() as u32
        })
    }
}

impl Field<wire::FileMatches> for FileMatches {
    fn into_wire(self) -> wire::FileMatches {
        let mut highlights = Highlights::default();
        let rows = self.rows.into_iter().map(|row| wire::MatchRow {
            line: row.line.into_wire(),
            matches: row.matches.into_wire(),
            usage: row.usage.into_wire(),
            text: Some(highlights.text(row.text)),
            merged_text: row.merged_text.map(|text| highlights.text(text)),
        });
        wire::FileMatches {
            path: self.path.into_wire(),
            name: self.name,
            hash: self.hash.into_wire(),
            count: self.count.into_wire(),
            rows: rows.collect(),
            highlights: highlights.all,
        }
    }

    fn from_wire(wire: wire::FileMatches) -> Result<Self, Unknown> {
        let highlights: Vec<Keys> = wire.highlights.iter().map(|highlight| jolt_syntax::known_keys(&highlight.keys)).collect();
        // A highlight that the file doesn't have is none.
        let keys = |index: u32| (index as usize).checked_sub(1).and_then(|index| highlights.get(index)).copied().unwrap_or_default();
        let text = |text: wire::MatchText| -> Snippet {
            let parts = text.parts.into_iter();
            parts.map(|part| Chunk { text: part.text, matched: part.is_matched, keys: keys(part.highlight) }).collect()
        };
        let row = |row: wire::MatchRow| {
            Ok(MatchRow {
                line: read(row.line, "line")?,
                matches: read(row.matches, "matches")?,
                usage: read(row.usage, "usage")?,
                text: text(row.text.ok_or(Unknown("text"))?),
                merged_text: row.merged_text.map(text),
            })
        };
        Ok(Self {
            path: read(wire.path, "path")?,
            name: wire.name,
            hash: read(wire.hash, "hash")?,
            count: read(wire.count, "count")?,
            rows: wire.rows.into_iter().map(row).collect::<Result<_, _>>()?,
        })
    }
}
