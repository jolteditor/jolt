// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/fileTypes/impl/FileTypeManagerImpl.java (a file's type).

//! The types of files with their icons, and those that only the content tells.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use gpui::App;
use jolt_protocol::CheckTextFiles;
use jolt_ui::icons::{file_types, nodes};
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::workers;

use jolt_text::file_types::UNKNOWN;
pub(crate) use jolt_text::file_types::{FileType, PLAIN_TEXT, all, is_known_text, of_name};

/// `FileType.getIcon`.
pub(crate) fn icon_of(file_type: &FileType) -> &'static str {
    match file_type.name {
        "Directory" => nodes::FOLDER,
        "PLAIN_TEXT" => file_types::TEXT,
        "AnalysisIgnore" | "GitIgnore file" | "IgnoreLang file" => file_types::IGNORED,
        "C" => file_types::C,
        "C#" => file_types::C_SHARP,
        "C++" => file_types::CPP,
        "CSS" => file_types::CSS,
        "EditorConfig" => file_types::EDITOR_CONFIG,
        "Go" => file_types::GO,
        "HTML" => file_types::HTML,
        "JAVA" => file_types::JAVA,
        "JavaScript" => file_types::JAVASCRIPT,
        "JSON" => file_types::JSON,
        "Markdown" => file_types::MARKDOWN,
        "PHP" => file_types::PHP,
        "Properties" => file_types::PROPERTIES,
        "Python" => file_types::PYTHON,
        "Ruby" => file_types::RUBY,
        "Rust" => file_types::RUST,
        "Shell Script" => file_types::SHELL,
        "SVG" | "Image" => file_types::IMAGE,
        "TOML" => file_types::TOML,
        "TypeScript" | "TypeScript JSX" => file_types::TYPESCRIPT,
        "XML" => file_types::XML,
        "YAML" => file_types::YAML,
        "ARCHIVE" => file_types::ARCHIVE,
        _ => file_types::UNKNOWN,
    }
}

/// A file's type: by its name, or for a name without a known type by its content (`FileTypeManagerImpl`
/// detects plain text in files of unknown type).
pub(crate) fn of_file(path: &MachinePath) -> &'static FileType {
    let name = path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
    of_name(&name).unwrap_or_else(|| if holds_text(path) { &PLAIN_TEXT } else { &UNKNOWN })
}

/// Which files without a known type hold text, as the worker found them. `None` for those that it was asked about
/// (`FileTypeDetectionService` keeps it with the file).
static DETECTED: LazyLock<Mutex<HashMap<MachinePathBuf, Option<bool>>>> = LazyLock::new(Mutex::default);

fn detected() -> MutexGuard<'static, HashMap<MachinePathBuf, Option<bool>>> {
    DETECTED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Not before the worker has told, for which the windows are drawn again.
fn holds_text(path: &MachinePath) -> bool {
    if let Some(known) = detected().get(path) {
        return known.unwrap_or_default();
    }
    detected().insert(path.to_owned(), None);
    let of = path.to_owned();
    let answered = move |answer: Vec<bool>, cx: Option<&mut App>| {
        detected().insert(of, answer.first().copied());
        cx.into_iter().for_each(|cx| cx.refresh_windows());
    };
    let is_asked = workers::ask_from_anywhere(&path.machine(), CheckTextFiles { paths: vec![workers::folder(path)] }, answered);
    if !is_asked {
        detected().remove(path);
    }
    detected().get(path).copied().flatten().unwrap_or_default()
}

/// Has the files looked at again that have changed: these and those in them.
pub(crate) fn forget_detected(has_changed: impl Fn(&MachinePath) -> bool) {
    detected().retain(|path, _| !has_changed(path));
}

/// The icon of a file: its type's, with a mark for a scratch file.
pub fn file_icon_for(path: &MachinePath) -> &'static str {
    patched_icon(path, icon_of(of_file(path)))
}

/// `ScratchRootType.patchIcon`, over a file's own icon.
pub(crate) fn patched_icon(path: &MachinePath, icon: &'static str) -> &'static str {
    if crate::scratches::is_scratch(path) { jolt_ui::scratch_icon(icon) } else { icon }
}

/// The icon of the type of files with this name, without a look at the content.
pub fn file_icon(name: &str) -> &'static str {
    icon_of(of_name(name).unwrap_or(&UNKNOWN))
}
