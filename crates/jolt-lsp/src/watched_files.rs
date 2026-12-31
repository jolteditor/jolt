// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/fileEvents/LspWatchedFiles.kt
// - platform/lsp-impl/src/impl/fileEvents/FileChangeInfo.kt
// - platform/lsp-impl/src/impl/LspGlobMatcher.kt

//! The files a server wants to hear about when they change on the disk
//! (`workspace/didChangeWatchedFiles`).

use std::path::{Path, PathBuf};

use globset::{GlobBuilder, GlobMatcher};
use jolt_util::machine_path::Machine;
use lsp_types::{DidChangeWatchedFilesRegistrationOptions, FileChangeType, GlobPattern, OneOf, WatchKind};

use crate::uri_to_path;

/// A change of a file or folder on the disk (`FileChangeInfo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEvent {
    pub path: PathBuf,
    pub kind: FileChangeType,
}

/// Files a server watches.
pub(crate) struct FileWatch {
    /// The folder the pattern is for; the whole path is matched without.
    base: Option<PathBuf>,
    pattern: GlobMatcher,
    kind: WatchKind,
}

impl FileWatch {
    pub fn all(options: DidChangeWatchedFilesRegistrationOptions) -> Vec<Self> {
        let watches = options.watchers.into_iter().filter_map(|watcher| {
            let (base, pattern) = match watcher.glob_pattern {
                GlobPattern::String(pattern) => (None, pattern),
                GlobPattern::Relative(relative) => {
                    let uri = match relative.base_uri {
                        OneOf::Left(folder) => folder.uri,
                        OneOf::Right(uri) => uri,
                    };
                    (Some(uri_to_path(&uri, &Machine::Local)?.as_local()?.to_owned()), relative.pattern)
                }
            };
            let glob = GlobBuilder::new(&pattern).literal_separator(true).build();
            let glob = glob.inspect_err(|error| log::warn!("a server watches files by a pattern that isn't valid: {error}")).ok()?;
            let kind = watcher.kind.unwrap_or(WatchKind::Create | WatchKind::Change | WatchKind::Delete);
            Some(Self { base, pattern: glob.compile_matcher(), kind })
        });
        watches.collect()
    }

    /// `getLsp4jFileEvent`.
    pub fn wants(&self, event: &FileEvent) -> bool {
        let kind = match event.kind {
            FileChangeType::CREATED => WatchKind::Create,
            FileChangeType::DELETED => WatchKind::Delete,
            _ => WatchKind::Change,
        };
        let path = match &self.base {
            Some(base) => event.path.strip_prefix(base).ok(),
            None => Some(event.path.as_path()),
        };
        self.kind.contains(kind) && path.is_some_and(|path: &Path| self.pattern.is_match(path) || event.path.is_dir())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn patterns() {
        let options = json!({"watchers": [
            {"globPattern": "**/*.{go,mod}"},
            {"globPattern": {"baseUri": "file:///p/lib", "pattern": "*.py"}, "kind": 4},
        ]});
        let watches = FileWatch::all(serde_json::from_value(options).unwrap());
        let wanted = |path: &str, kind| {
            let event = FileEvent { path: path.into(), kind };
            watches.iter().any(|watch| watch.wants(&event))
        };
        assert!(wanted("/p/a/b.go", FileChangeType::CHANGED));
        assert!(wanted("/p/go.mod", FileChangeType::CREATED));
        assert!(!wanted("/p/a/b.rs", FileChangeType::CHANGED));
        assert!(wanted("/p/lib/x.py", FileChangeType::DELETED));
        assert!(!wanted("/p/lib/x.py", FileChangeType::CHANGED));
        assert!(!wanted("/p/lib/a/x.py", FileChangeType::DELETED));
        assert!(!wanted("/p/x.py", FileChangeType::DELETED));
    }
}
