//! The lines of a file that changed since the last commit.

use std::ops::Range;
use std::path::Path;

use jolt_git::Repository;
use jolt_text::Document;
use jolt_text::document::{convert_line_separators, read_revision};
use jolt_text::encodings::ProjectEncodings;
use jolt_util::machine_path::MachinePath;

pub enum ChangedLines {
    /// The file is new (`Change.Type.NEW`, `isUnversioned`).
    All,
    These(Vec<Range<usize>>),
}

impl ChangedLines {
    pub fn of(path: &Path, document: &Document, encodings: &ProjectEncodings) -> Self {
        let Some(repository) = Repository::discover(path) else { return Self::These(Vec::new()) };
        let base = || {
            let bytes = repository.is_tracked(path).then(|| repository.file_content("HEAD", &repository.last_commit_path(path)))?;
            Some(read_revision(&bytes.ok()?, MachinePath::new(path), encodings.expected(MachinePath::new(path))).contents())
        };
        let Some(base) = base() else {
            return if repository.is_ignored(path) { Self::These(Vec::new()) } else { Self::All };
        };
        let units = |text: &str| convert_line_separators(text).encode_utf16().collect::<Vec<_>>();
        let changes = jolt_diff::line_status_ranges(&units(&document.contents()), &units(&base));
        Self::These(changes.into_iter().map(|change| change.start2..change.end2).collect())
    }

    /// Whether the lines from `first` to `last` are of one change.
    pub fn have(&self, first: usize, last: usize) -> bool {
        match self {
            Self::All => true,
            Self::These(changes) => changes.iter().any(|lines| lines.contains(&first) && lines.contains(&last)),
        }
    }
}
