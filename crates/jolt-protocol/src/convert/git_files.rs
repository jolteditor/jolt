//! Those of `proto/git_files.proto`.

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use jolt_git::{BlameCommit, BlameLine, BlameOptions, DetectMovements, Error, FileRevision, FolderEntry, FolderEntryKind, StagedFile};

use super::{Field, NOT_KNOWN, Unknown, read};
use crate::messages::{
    AnnotateGitFile, CheckGitIgnored, CheckGitTracked, FindGitCommittedPath, FindGitLastRevision, GitStagedSaved, HashGitContent,
    ListGitFolder, ListGitIgnoredPaths, ListGitTrackedFiles, ListGitUntrackedFiles, ReadGitFileContent, ReadGitFileModes,
    ReadGitFileRevisions, ReadGitStagedFile, SaveGitStagedFile,
};
use crate::wire;

messages! {
    ReadGitFileContent = ReadGitFileContent { folder, revision, path }
    ReadGitStagedFile = ReadGitStagedFile { folder, path }
    SaveGitStagedFile = SaveGitStagedFile { folder, path, expected, content }
    FindGitCommittedPath = FindGitCommittedPath { folder, path }
    FindGitLastRevision = FindGitLastRevision { folder, path }
    CheckGitTracked = CheckGitTracked { folder, path }
    CheckGitIgnored = CheckGitIgnored { folder, path }
    ReadGitFileModes = ReadGitFileModes { folder, revision, paths }
    HashGitContent = HashGitContent { folder, content }
    ListGitTrackedFiles = ListGitTrackedFiles { folder, path }
    ListGitUntrackedFiles = ListGitUntrackedFiles { folder, paths }
    ListGitIgnoredPaths = ListGitIgnoredPaths { folder }
    ListGitFolder = ListGitFolder { folder, revision, at }
    AnnotateGitFile = AnnotateGitFile { folder, path, revision, options }
    ReadGitFileRevisions = ReadGitFileRevisions { folder, path, revision }
}

results! {
    Vec<u8> = ReadGitFileContentAnswer { content }
    Option<StagedFile> = ReadGitStagedFileAnswer { file }
    GitStagedSaved = SaveGitStagedFileAnswer { saved }
    HashMap<PathBuf, String> = ReadGitFileModesAnswer { files }
    String = HashGitContentAnswer { hash }
    Vec<PathBuf> = ListGitTrackedFilesAnswer { files }
    HashSet<PathBuf> = ListGitUntrackedFilesAnswer { files }
    Vec<PathBuf> = ListGitIgnoredPathsAnswer { paths }
    Vec<FolderEntry> = ListGitFolderAnswer { entries }
    Vec<Option<BlameLine>> = AnnotateGitFileAnswer { annotation }
    Vec<FileRevision> = ReadGitFileRevisionsAnswer { revisions }
}

wrapped! {
    PathBuf = FindGitCommittedPathAnswer { path }
    Option<String> = FindGitLastRevisionAnswer { hash }
    bool = CheckGitTrackedAnswer { is_tracked }
    bool = CheckGitIgnoredAnswer { is_ignored }
}

choices! {
    GitStagedSaved = GitStagedSaved in git_staged_saved {
        Saved(file),
        Changed,
        Missing,
    }
}

values! {
    FolderEntryKind = GitFolderEntryKind {
        Folder = Folder,
        File = File,
        Submodule = Submodule,
    }
    DetectMovements = GitMovements {
        None = None,
        Inner = InFile,
        Outer = InCommit,
    }
}

messages! {
    StagedFile = GitStagedFile { mode, blob }
    FolderEntry = GitFolderEntry { path, kind }
    BlameOptions = GitAnnotationOptions { ignore_whitespaces, movements }
    BlameCommit = GitAnnotationCommit { hash, author, author_mail, author_time, committer_time, summary, path, previous }
    FileRevision = GitFileRevision { commit, path, is_deleted }
}

impl Field<wire::GitAnnotationPrevious> for (String, PathBuf) {
    fn into_wire(self) -> wire::GitAnnotationPrevious {
        wire::GitAnnotationPrevious { hash: self.0, path: self.1.into_wire() }
    }

    fn from_wire(wire: wire::GitAnnotationPrevious) -> Result<Self, Unknown> {
        Ok((wire.hash, read(wire.path, "path")?))
    }
}

impl Field<Vec<wire::GitFileMode>> for HashMap<PathBuf, String> {
    fn into_wire(self) -> Vec<wire::GitFileMode> {
        self.into_iter().map(|(path, mode)| wire::GitFileMode { path: path.into_wire(), mode }).collect()
    }

    fn from_wire(wire: Vec<wire::GitFileMode>) -> Result<Self, Unknown> {
        wire.into_iter().map(|file| Ok((read(file.path, "path")?, file.mode))).collect()
    }
}

/// Each commit is sent once, whatever the number of its lines.
impl Field<Option<wire::GitAnnotation>> for Vec<Option<BlameLine>> {
    fn into_wire(self) -> Option<wire::GitAnnotation> {
        let mut places = HashMap::new();
        let mut commits = Vec::new();
        let mut line = |line: Option<BlameLine>| {
            let Some(BlameLine { commit, original_line }) = line else { return wire::GitAnnotationLine::default() };
            let place = *places.entry(commit.hash.clone()).or_insert_with(|| {
                commits.push(BlameCommit::clone(&commit).into_wire());
                commits.len() as u32 - 1
            });
            wire::GitAnnotationLine { commit: Some(place), original_line: original_line as u64 }
        };
        let lines = self.into_iter().map(&mut line).collect();
        Some(wire::GitAnnotation { commits, lines })
    }

    fn from_wire(wire: Option<wire::GitAnnotation>) -> Result<Self, Unknown> {
        let wire::GitAnnotation { commits, lines } = wire.ok_or(NOT_KNOWN)?;
        let commits: Vec<Arc<BlameCommit>> =
            commits.into_iter().map(|commit| Field::from_wire(commit).map(Arc::new)).collect::<Result<_, _>>()?;
        let line = |line: wire::GitAnnotationLine| {
            let Some(place) = line.commit else { return Ok(None) };
            let commit = commits.get(place as usize).ok_or(Unknown("commit"))?.clone();
            Ok(Some(BlameLine { commit, original_line: line.original_line as usize }))
        };
        lines.into_iter().map(line).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annotations_have_each_commit_once() {
        let commit =
            |hash: &str, previous| Arc::new(BlameCommit { hash: hash.to_owned(), path: "a".into(), previous, ..Default::default() });
        let (first, second) = (commit("1", None), commit("2", Some(("1".to_owned(), "b".into()))));
        let line = |commit: &Arc<BlameCommit>, original_line| Some(BlameLine { commit: commit.clone(), original_line });
        let lines = vec![line(&first, 0), None, line(&second, 4), line(&first, 1)];
        let wire: Option<wire::GitAnnotation> = lines.clone().into_wire();
        assert_eq!(wire.as_ref().map(|wire| wire.commits.len()), Some(2));
        assert_eq!(Vec::<Option<BlameLine>>::from_wire(wire), Ok(lines));
        let lost = wire::GitAnnotation { commits: Vec::new(), lines: vec![wire::GitAnnotationLine { commit: Some(3), original_line: 0 }] };
        assert_eq!(Vec::<Option<BlameLine>>::from_wire(Some(lost)), Err(Unknown("commit")));
    }
}
