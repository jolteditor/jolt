// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/workspaceFileOperations/LspWillRenameFilesHandler.kt
// - platform/lsp-impl/src/impl/LspGlobMatcher.kt

//! What else changes when files are renamed or moved (`workspace/willRenameFiles`).

use globset::GlobBuilder;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use lsp_types::*;
use serde_json::Value;

use crate::client::Client;
use crate::path_to_uri;
use crate::workspace_edit::{FileChange, file_changes};

/// `workspace/willRenameFiles`, answered with the edit as it is.
enum WillRename {}

impl request::Request for WillRename {
    type Params = RenameFilesParams;
    type Result = Option<Value>;
    const METHOD: &'static str = request::WillRenameFiles::METHOD;
}

impl Client {
    /// Asks what else to change before files or folders are renamed or moved, each from the first path to the second; none
    /// if the server doesn't want to know of any. `is_folder` says which are folders.
    pub fn will_rename(
        &self,
        files: &[(MachinePathBuf, MachinePathBuf)],
        is_folder: &dyn Fn(&MachinePath) -> bool,
    ) -> Option<impl Future<Output = Result<Vec<FileChange>, String>> + Send + use<>> {
        let filters = self.capabilities().workspace?.file_operations?.will_rename?.filters;
        let is_wanted = |old: &MachinePath| {
            let is_inside = self.config().roots.iter().any(|root| old.starts_with(root));
            is_inside && filters.iter().any(|filter| wants(filter, old, is_folder(old)))
        };
        let uri = |path: &MachinePath| Some(path_to_uri(path).ok()?.to_string());
        let files = files.iter().filter(|(old, _)| is_wanted(old));
        let files: Vec<_> = files.filter_map(|(old, new)| Some(FileRename { old_uri: uri(old)?, new_uri: uri(new)? })).collect();
        if files.is_empty() {
            return None;
        }
        let asked = self.request::<WillRename>(RenameFilesParams { files });
        let machine = self.machine();
        Some(async move {
            let edit = asked.await.map_err(|error| error.to_string())?;
            edit.map_or(Ok(Vec::new()), |edit| file_changes(edit, &machine))
        })
    }
}

/// `pathMatchesFileOperationFilter`.
fn wants(filter: &FileOperationFilter, path: &MachinePath, is_folder: bool) -> bool {
    let FileOperationPattern { glob, matches, options } = &filter.pattern;
    let is_kind = match matches {
        Some(FileOperationPatternKind::File) => !is_folder,
        Some(FileOperationPatternKind::Folder) => is_folder,
        None => true,
    };
    let ignores_case = options.as_ref().and_then(|options| options.ignore_case).unwrap_or(false);
    let is_of_disk = filter.scheme.as_deref().is_none_or(|scheme| scheme == "file");
    let glob = || GlobBuilder::new(glob).literal_separator(true).case_insensitive(ignores_case).build();
    is_kind && is_of_disk && glob().is_ok_and(|glob| glob.compile_matcher().is_match(path.to_string_lossy().as_ref()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn filters() {
        let filter = |filter: Value| serde_json::from_value::<FileOperationFilter>(filter).unwrap();
        let rust = filter(json!({"scheme": "file", "pattern": {"glob": "**/*.rs", "matches": "file"}}));
        let folders = filter(json!({"pattern": {"glob": "**", "matches": "folder"}}));
        let (file, folder) = (MachinePath::new("/p/src/a.rs"), MachinePath::new("/p/src"));
        assert!(wants(&rust, file, false) && !wants(&rust, MachinePath::new("/p/a.txt"), false) && !wants(&rust, file, true));
        assert!(wants(&folders, folder, true) && !wants(&folders, file, false));
        let upper = |ignores: bool| filter(json!({"pattern": {"glob": "**/*.RS", "options": {"ignoreCase": ignores}}}));
        assert!(wants(&upper(true), file, false) && !wants(&upper(false), file, false));
        assert!(!wants(&filter(json!({"scheme": "untitled", "pattern": {"glob": "**"}})), file, false));
    }
}
