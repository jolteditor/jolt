// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vfs-impl/src/com/intellij/openapi/vfs/newvfs/persistent/PersistentFSImpl.java
// - platform/diff-impl/src/com/intellij/diff/DiffContentFactoryImpl.java
// - platform/vcs-api/src/com/intellij/openapi/vcs/impl/ContentRevisionCache.java
// - plugins/editorconfig/backend/src/configmanagement/ConfigEncodingManager.kt
// - plugins/editorconfig/backend/src/configmanagement/EditorConfigEncodingCache.kt
// - plugins/editorconfig/backend/src/configmanagement/EditorConfigUtf8BomOptionProvider.kt

//! Which encodings files are in, new ones and their revisions too.

use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};

use futures::future::BoxFuture;
use gpui::App;
use jolt_editor::Document;
use jolt_editor::charset::{self, Charset, Expected};
use jolt_editor::code_style;
use jolt_editor::document::{FileFormat, decode_in};
use jolt_protocol::ReadGitSigning;
use jolt_settings::GitSigning;
use jolt_settings::encoding_choice::is_properties;
use jolt_settings::encodings::{self, Encodings};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::file_type;
use crate::git::Repository;
use crate::workers;

/// Has the documents ask here what encoding their files are in, and the settings what comes of a choice.
pub(crate) fn install(cx: &mut App) {
    charset::set_source(expected);
    cx.set_global(jolt_settings::FileIcons(file_type::file_icon_for));
    cx.set_global(jolt_settings::ReadGitSigning(read_signing));
    cx.set_global(encodings::ApplyEncodings(apply));
}

/// Gives the project in `root` what is chosen on the settings page, once that one is done.
fn apply(root: &MachinePath, chosen: Encodings, cx: &mut App) {
    let root = root.to_owned();
    cx.defer(move |cx| {
        if crate::OpenProjects::at(&root, cx).is_some() {
            crate::open_projects::update_project(&root, cx, |workbench, window, cx| {
                workbench.editors.update(cx, |area, cx| area.apply_encodings(chosen, window, cx));
            });
            return;
        }
        encodings::change(&root, |encodings| encodings.choose(chosen));
        cx.set_global(encodings::EncodingsApplied);
    });
}

fn expected(path: &MachinePath) -> Expected {
    let asked = encodings::asked(path).filter(|_| crate::editor_config::is_active_for(path));
    Expected {
        charset: asked.unwrap_or_else(|| encodings::of(path)),
        of_type: is_properties(path).then(|| encodings::of_properties_files(path)),
        is_text: file_type::is_known_text(path),
    }
}

/// Files made here that had no text yet: their format is still that of a new file.
static CREATED: Mutex<BTreeSet<MachinePathBuf>> = Mutex::new(BTreeSet::new());

/// The format of a new file at `path` (`PersistentFSImpl.createChildFile`): its encoding is the one `.editorconfig` asks for, else
/// that of its folder. One in UTF-8 gets a byte order mark if `.editorconfig` or else the project says so.
fn format_of_new(path: &MachinePath, own: FileFormat) -> FileFormat {
    let asked = code_style::of(path).charset;
    let expected = expected(path);
    let charset = expected.of_type.or(asked.map(|(charset, _)| charset)).unwrap_or(expected.charset);
    let adds_bom = || match asked {
        Some((Charset::UTF_8, bom)) => bom,
        _ => encodings::adds_bom_to_new_files(path),
    };
    let format = own.with_charset(charset);
    if charset == Charset::UTF_8 && expected.is_text { FileFormat { bom: adds_bom(), ..format } } else { format }
}

/// What a new file with `text` consists of; without a text it stays empty.
pub(crate) fn of_new_file(path: &MachinePath, text: &str) -> Vec<u8> {
    if text.is_empty() {
        return Vec::new();
    }
    // Its line ends stay as they are.
    let mut document = decode_in(text.as_bytes(), Charset::UTF_8);
    document.set_language(path);
    format_of_new(path, document.format).for_writing(&document).encode(&document)
}

/// A file is about to be made at `path` in the project in `root`: it keeps the encoding that `.editorconfig` asks for now
/// (`EditorConfigEncodingCache.VfsListener.fileCreated`).
pub(crate) fn creating(root: &MachinePath, path: &MachinePath) {
    if let Some((charset, _)) = code_style::of(path).charset.filter(|_| path.starts_with(root)) {
        encodings::set_asked(root, path, Some(charset));
    }
    CREATED.lock().unwrap_or_else(PoisonError::into_inner).insert(path.to_owned());
}

/// The format to save a file in: `own` but for what it doesn't tell yet.
pub(crate) fn wanted_format(saved: &Document, own: FileFormat) -> FileFormat {
    let wanted = saved.wanted_format(own);
    let is_created = |path: &&MachinePath| CREATED.lock().unwrap_or_else(PoisonError::into_inner).contains(*path);
    match saved.path().filter(|path| saved.len_chars() == 0 && !own.bom && is_created(path)) {
        Some(path) => format_of_new(path, wanted),
        None => wanted,
    }
}

/// The text of a revision of the file at `path`. Its line separators are those of the file's document, or each line would
/// differ from it.
pub(crate) async fn text_of_revision(repository: &Repository, bytes: &[u8], path: &MachinePath) -> String {
    document_of_revision(repository, bytes, path).await.rope().to_string()
}

/// `DiffContentFactoryImpl.guessCharset`, `ContentRevisionCache.getAsString`.
pub(crate) async fn document_of_revision(repository: &Repository, bytes: &[u8], path: &MachinePath) -> Document {
    revision_in(bytes, path, charset_on_disk(repository, path).await)
}

/// The encoding of the file itself, which may tell that it is in UTF-8 after all.
pub(crate) async fn charset_on_disk(repository: &Repository, path: &MachinePath) -> Option<Charset> {
    if expected(path).charset == Charset::UTF_8 {
        return None;
    }
    let bytes = repository.local_content(path).await.ok()?;
    jolt_editor::document::decode(&bytes, path).map(|document| document.format.charset)
}

/// The same for a file whose encoding `on_disk` is known, if it counts.
pub(crate) fn revision_in(bytes: &[u8], path: &MachinePath, on_disk: Option<Charset>) -> Document {
    let language = jolt_syntax::Language::for_path(path).map(|language| language.name);
    let expected = expected(path);
    let charset = charset::of_revision(bytes, language, on_disk.unwrap_or(expected.charset), expected.of_type);
    jolt_editor::document::decode_in(bytes, charset)
}

fn read_signing(root: &MachinePath, cx: &mut App) -> BoxFuture<'static, Option<GitSigning>> {
    let signing = workers::ask(root, |folder| ReadGitSigning { folder }, cx);
    Box::pin(async move { signing.await?.map(|signing| GitSigning { is_on: signing.is_on, key: signing.key }) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_revision_has_the_line_separators_of_a_document() {
        let folder = tempfile::tempdir().unwrap();
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(folder.path()));
        encodings::project_opened(MachinePath::new(folder.path()), None);
        let path = folder.path().join("a.txt");
        let text = |bytes: &[u8]| revision_in(bytes, MachinePath::new(&path), None).rope().to_string();
        assert_eq!(text(b"1\r\n2\r\n"), "1\n2\n");
        assert_eq!(text("\u{feff}é\r2".as_bytes()), "é\n2");
    }

    #[test]
    fn new_files() {
        use jolt_settings::encodings::{BomForNewFiles, change};
        let folder = tempfile::tempdir().unwrap();
        let root = MachinePath::new(folder.path());
        jolt_settings::ProjectProperties::keep_in_memory(root);
        encodings::project_opened(root, None);
        let (text, other) = (root.join("a.txt"), root.join("a.unknown-type"));
        assert_eq!(of_new_file(&text, "é\r\n"), "é\r\n".as_bytes());
        change(root, |encodings| encodings.bom_for_new_files = BomForNewFiles::Always);
        assert_eq!(of_new_file(&text, "é"), "\u{feff}é".as_bytes());
        assert_eq!(of_new_file(&other, "é"), "é".as_bytes());
        // It gets its mark with its first text.
        assert_eq!(of_new_file(&text, ""), b"");
        let empty = |path: &MachinePath| {
            let mut document = Document::from_text("");
            document.set_language(path);
            wanted_format(&document, document.format).bom
        };
        assert!(!empty(&text));
        creating(root, &text);
        assert!(empty(&text));
        change(root, |encodings| encodings.project = Some(Charset::ISO_8859_1));
        assert_eq!(of_new_file(&text, "é"), b"\xe9");
        assert_eq!(of_new_file(&root.join("a.xml"), "<?xml version=\"1.0\" encoding=\"UTF-8\"?><é/>")[39..41], *"é".as_bytes());
    }
}
