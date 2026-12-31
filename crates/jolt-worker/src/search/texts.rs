//! The texts that a search reads.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use jolt_protocol::{ContentHash, SearchedTexts};
use jolt_text::document::{self, CONTENT_LOAD_LIMIT, Document};
use jolt_text::encodings::ProjectEncodings;
use jolt_util::machine_path::MachinePath;

use crate::path_buf;

pub struct Texts {
    pub encodings: ProjectEncodings,
    unsaved: HashMap<PathBuf, Arc<Document>>,
}

impl Texts {
    pub fn new(texts: SearchedTexts) -> Self {
        let unsaved = texts.unsaved.into_iter().map(|unsaved| {
            let path = path_buf(&unsaved.path);
            let mut document = Document::from_text(&unsaved.text);
            document.set_file(MachinePath::new(&path));
            (path, Arc::new(document))
        });
        Self { encodings: texts.encodings, unsaved: unsaved.collect() }
    }

    /// A file's text as Jolt has it, or as it is on the disk. `None` for what isn't a file with a text, or too large a one.
    pub fn load(&self, path: &Path) -> Option<Arc<Document>> {
        if let Some(unsaved) = self.unsaved.get(path) {
            return Some(unsaved.clone());
        }
        let metadata = std::fs::symlink_metadata(path).ok()?;
        if !metadata.is_file() || metadata.len() > CONTENT_LOAD_LIMIT {
            return None;
        }
        let bytes = std::fs::read(path).ok()?;
        document::read(&bytes, MachinePath::new(path), self.encodings.expected(MachinePath::new(path))).map(Arc::new)
    }
}

pub fn hash(document: &Document) -> ContentHash {
    ContentHash::of(document.contents().as_bytes())
}
