// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/vfs/encoding/EncodingUtil.java
// - platform/platform-impl/src/com/intellij/openapi/vfs/encoding/ChooseFileEncodingAction.java

//! The encodings to choose from for a file, and what comes of each.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, SharedString};
use jolt_editor::Document;
use jolt_editor::charset::{Charset, Detected};
use jolt_editor::document::{FileFormat, decode_in};
use jolt_ui::list_popup::{ListEntry, ListItem};
use jolt_ui::popup_menu::ActionTexts;

use crate::encodings;

/// The name of the type of properties files (`PropertiesBundle`'s `filetype.properties.description`).
const PROPERTIES: &str = "Properties";

/// Whether a file's type is the one of properties files.
pub fn is_properties(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("properties"))
}

/// What comes of an encoding (`EncodingUtil.Magic8`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Safety {
    /// The bytes and the text stay as they are.
    Absolutely,
    /// The file's bytes or the text change, but nothing is lost.
    IfYouInsist,
    /// Something is lost.
    NoWay,
}

/// Why a file's encoding can't be another (`EncodingUtil.FailReason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    ByFile,
    ByBom,
    ByBytes,
    ByFileType(&'static str),
}

impl Refusal {
    /// `reasonToString`.
    pub fn text(self, cx: &App) -> SharedString {
        match self {
            Self::ByFile => message("no.charset.set.reason.charset.hard.coded.in.file", &[], cx),
            Self::ByBom => message("no.charset.set.reason.charset.auto.detected.by.bom", &[], cx),
            Self::ByBytes => message("no.charset.set.reason.charset.auto.detected.from.content", &[], cx),
            Self::ByFileType(name) => message("no.charset.set.reason.disabled.for.file.type", &[name], cx),
        }
    }
}

pub fn message(key: &str, args: &[&str], cx: &App) -> SharedString {
    ActionTexts::message("messages.IdeBundle", key, args, cx).unwrap_or_default()
}

/// `checkCanConvert`: why the text can't be written in another encoding; `declared` is the one that it says it is in.
pub fn refuses_to_convert(path: &Path, declared: Option<Charset>) -> Option<Refusal> {
    declared.map(|_| Refusal::ByFile).or_else(|| is_properties(path).then_some(Refusal::ByFileType(PROPERTIES)))
}

/// `checkCanReload`: why the file can't be read in another one.
pub fn refuses_to_reload(path: &Path, declared: Option<Charset>, detected: Option<Detected>) -> Option<Refusal> {
    match detected {
        Some(Detected::Bom) => Some(Refusal::ByBom),
        Some(Detected::Bytes) => Some(Refusal::ByBytes),
        None => refuses_to_convert(path, declared),
    }
}

/// Whether files with this path may refuse other encodings in every way: properties files, and those whose text says what it is in.
pub fn may_refuse(path: &Path) -> bool {
    is_properties(path) || jolt_editor::charset::may_declare(path)
}

/// A file as it is now, on the disk and in its editor.
pub struct Subject {
    pub path: PathBuf,
    /// The file's.
    pub bytes: Vec<u8>,
    pub text: Arc<Document>,
    pub format: FileFormat,
    pub detected: Option<Detected>,
    /// The encoding that the text says it is in.
    pub declared: Option<Charset>,
}

impl Subject {
    /// The file as it is on the disk; none if it has no text.
    pub fn read(path: &Path) -> Option<Self> {
        let bytes = std::fs::read(path).ok()?;
        let text = jolt_editor::document::decode(&bytes, path)?;
        Some(Self {
            path: path.to_owned(),
            bytes,
            format: text.format,
            detected: text.detected,
            declared: text.declared_charset(),
            text: Arc::new(text),
        })
    }

    pub fn name(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }

    pub fn refuses_to_convert(&self) -> Option<Refusal> {
        refuses_to_convert(&self.path, self.declared)
    }

    pub fn refuses_to_reload(&self) -> Option<Refusal> {
        refuses_to_reload(&self.path, self.declared, self.detected)
    }

    /// `isSafeToReloadIn`.
    pub fn reloading(&self, charset: Charset) -> Safety {
        // The byte order mark is another's, or the one it must have is missing.
        let is_others = Charset::of_bom(&self.bytes).is_some_and(|of_bom| charset.possible_bom() != of_bom.possible_bom());
        let is_missing = charset.mandatory_bom().is_some_and(|bom| !self.bytes.starts_with(bom));
        if is_others || is_missing || self.detected.is_some() && self.format.charset == Charset::UTF_8 && charset != Charset::UTF_8 {
            return Safety::NoWay;
        }
        let read = decode_in(&self.bytes, charset);
        match read.misread {
            Some(_) => Safety::NoWay,
            None if read.same_text(&self.text) => Safety::Absolutely,
            None => Safety::IfYouInsist,
        }
    }

    /// `isSafeToConvertTo`.
    pub fn converting(&self, charset: Charset) -> Safety {
        let written = FileFormat { charset, bom: false, ..self.format }.encode(&self.text);
        if !decode_in(&written, charset).same_text(&self.text) {
            return Safety::NoWay;
        }
        if written == self.bytes { Safety::Absolutely } else { Safety::IfYouInsist }
    }

    /// The icon of an encoding offered for the file (`fillCharsetActions`).
    fn icon(&self, charset: Charset) -> Option<&'static str> {
        let reloading = self.reloading(charset);
        if reloading == Safety::Absolutely {
            return None;
        }
        match (reloading, self.converting(charset)) {
            (_, Safety::Absolutely) => None,
            (Safety::NoWay, Safety::NoWay) => Some("expui/status/error.svg"),
            _ => Some("expui/status/warning.svg"),
        }
    }

    /// `checkCanConvertAndReload`: why the file's encoding can't be another in any way.
    pub fn refusal(&self) -> Option<Refusal> {
        self.refuses_to_convert().and_then(|_| self.refuses_to_reload())
    }
}

/// What an encoding is chosen for.
#[derive(Clone)]
pub enum Target {
    File(Rc<Subject>),
    Folder(PathBuf),
    /// What goes for files without an encoding of their own; it can be taken away too.
    Default,
}

impl Target {
    /// The encoding that isn't offered, as it is the one there is.
    fn current(&self) -> Option<Charset> {
        match self {
            Self::File(subject) => Some(subject.format.charset),
            Self::Folder(path) => Some(encodings::of(path)),
            Self::Default => None,
        }
    }

    /// An encoding to choose; those for a file keep room for an icon without one.
    fn item(&self, charset: Charset) -> ListEntry {
        // An action's text, whose first underscore marks a mnemonic: "ShiftJIS".
        let item = ListItem::new(format!("{CHARSET}{}", charset.name()), jolt_actions::strip_mnemonic(charset.name()));
        ListEntry::Item(match self {
            Self::File(subject) => item.icon(subject.icon(charset).unwrap_or(jolt_ui::list_popup::EMPTY_ICON)),
            _ => item,
        })
    }

    /// `createCharsetsActionGroup`: the encodings that are chosen most, without the one there is, and all of them in the group
    /// after them; or that group.
    pub fn entries(&self, group: Option<&str>, root: Option<&Path>, cx: &App) -> Vec<ListEntry> {
        if group == Some(MORE) {
            return Charset::all().into_iter().map(|charset| self.item(charset)).collect();
        }
        let none = matches!(self, Self::Default).then(|| {
            let text = ActionTexts::message("messages.LangBundle", "action.set.system.default.encoding.text", &[], cx);
            ListEntry::Item(ListItem::new(NONE, text.unwrap_or_default()))
        });
        let favorites = encodings::favorites(root).into_iter().filter(|charset| Some(*charset) != self.current());
        let more = ListItem::new(MORE, message("action.text.more", &[], cx)).submenu(true);
        none.into_iter().chain(favorites.map(|charset| self.item(charset))).chain([ListEntry::Item(more)]).collect()
    }
}

/// The items of the popup: an encoding by its name, the group with all of them, and none (`NO_ENCODING`).
const CHARSET: &str = "charset:";
const MORE: &str = "more-charsets";
const NONE: &str = "no-charset";

/// What an item of the popup stands for: an encoding, or that there is to be none.
pub fn chosen(id: &str) -> Option<Option<Charset>> {
    if id == NONE { Some(None) } else { Charset::named(id.strip_prefix(CHARSET)?).map(Some) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jolt_editor::charset;

    fn subject(bytes: &[u8], charset: Charset) -> Subject {
        let text = decode_in(bytes, charset);
        let detected = charset::detected(bytes);
        Subject { path: "/a.txt".into(), bytes: bytes.into(), format: text.format, text: Arc::new(text), detected, declared: None }
    }

    #[test]
    fn what_is_safe() {
        use Safety::*;
        let of = |subject: &Subject, name: &str| {
            let charset = Charset::named(name).unwrap();
            (subject.reloading(charset), subject.converting(charset))
        };
        let ascii = subject(b"plain\r\n", Charset::UTF_8);
        assert_eq!(of(&ascii, "ISO-8859-1"), (Absolutely, Absolutely));
        assert_eq!(of(&ascii, "UTF-16"), (NoWay, IfYouInsist));
        assert_eq!(of(&ascii, "UTF-16LE"), (NoWay, IfYouInsist));
        // Read in UTF-8 though it isn't: two characters are lost already.
        let wrong = subject(b"caf\xe9 \x93", Charset::UTF_8);
        assert_eq!(of(&wrong, "ISO-8859-1"), (IfYouInsist, NoWay));
        assert_eq!(of(&wrong, "US-ASCII"), (NoWay, NoWay));
        // Its bytes say that it is in UTF-8.
        let found = subject("café".as_bytes(), Charset::UTF_8);
        assert_eq!(of(&found, "ISO-8859-1"), (NoWay, IfYouInsist));
        assert_eq!(of(&found, "US-ASCII"), (NoWay, NoWay));
        assert_eq!(found.refuses_to_reload(), Some(Refusal::ByBytes));
        assert_eq!(found.refuses_to_convert(), None);
        let marked = subject(b"\xef\xbb\xbfa", Charset::UTF_8);
        assert_eq!(of(&marked, "ISO-8859-1"), (NoWay, IfYouInsist));
        assert_eq!(marked.refuses_to_reload(), Some(Refusal::ByBom));
        let latin = subject(b"caf\xe9", Charset::ISO_8859_1);
        assert_eq!(of(&latin, "windows-1252"), (Absolutely, Absolutely));
        assert_eq!(of(&latin, "windows-1251"), (IfYouInsist, NoWay));
        assert_eq!(of(&latin, "UTF-8"), (NoWay, IfYouInsist));
    }
}
