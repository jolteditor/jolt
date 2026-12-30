//! The encodings that the files of a project are expected to be in, as they are chosen in its settings.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::charset::{Charset, Expected};
use crate::file_types;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectEncodings {
    /// Those of files and folders. A folder's goes for all in it that have none.
    pub files: BTreeMap<PathBuf, Charset>,
    /// The one of the other files.
    pub usual: Charset,
    /// The one of properties files.
    pub properties: Charset,
}

impl ProjectEncodings {
    pub fn expected(&self, path: &Path) -> Expected {
        let charset = path.ancestors().find_map(|path| self.files.get(path)).copied().unwrap_or(self.usual);
        let is_properties = file_types::is_properties(path);
        Expected { charset, of_type: is_properties.then_some(self.properties), is_text: file_types::is_known_text(path) }
    }
}
