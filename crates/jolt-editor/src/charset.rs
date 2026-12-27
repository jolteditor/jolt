// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/src/com/intellij/openapi/vfs/CharsetToolkit.java
// - platform/util/src/com/intellij/util/text/XmlCharsetDetector.java
// - platform/core-impl/src/com/intellij/openapi/fileEditor/impl/LoadTextUtil.java
// - platform/core-api/src/com/intellij/openapi/fileTypes/CharsetUtil.java
// - xml/xml-psi-impl/src/com/intellij/ide/highlighter/XmlLikeFileType.java
// - xml/xml-psi-impl/src/com/intellij/ide/highlighter/HtmlFileType.java
// - xml/xml-psi-impl/src/com/intellij/util/CharsetDetector.java
// - python/python-parser/src/com/jetbrains/python/PythonFileType.java
// - platform/diff-impl/src/com/intellij/diff/DiffContentFactoryImpl.java

//! The encodings of texts: which there are, which one a file is in, and turning its bytes into text and back.

mod tables;

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::{LazyLock, OnceLock};

use regex::Regex;

/// An encoding, named as Java names it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Charset(u8);

enum Coder {
    Utf8,
    /// Two bytes for a unit, the lower one first or last. Without an order the text says so at its start, and is written with
    /// the lower one last.
    Utf16(Option<bool>),
    Utf32(Option<bool>),
    /// The first characters of Unicode, one byte for each.
    Direct(u8),
    Table(OnceLock<Table>, &'static str),
    Library(&'static encoding_rs::Encoding),
}

struct Table {
    chars: Vec<char>,
    bytes: HashMap<char, u8>,
}

struct Info {
    name: &'static str,
    /// Others that `Charset.forName` knows it by, in lower case.
    aliases: &'static str,
    coder: Coder,
}

static INFOS: LazyLock<Vec<Info>> = LazyLock::new(|| {
    use Coder::*;
    let info = |name, aliases, coder| Info { name, aliases, coder };
    let mut infos = vec![
        // In the order of the constants below.
        info("UTF-8", "utf8 unicode-1-1-utf-8", Utf8),
        info(
            "US-ASCII",
            "ascii ascii7 us 646 iso646-us iso_646.irv:1983 iso_646.irv:1991 ansi_x3.4-1968 ansi_x3.4-1986 cp367 ibm367 csascii",
            Direct(0x7f),
        ),
        info(
            "ISO-8859-1",
            "latin1 l1 iso8859-1 iso8859_1 iso_8859-1 iso_8859_1 8859_1 iso_8859-1:1987 iso-ir-100 ibm819 ibm-819 cp819 819 csisolatin1",
            Direct(0xff),
        ),
        info("UTF-16", "utf16 utf_16 unicode unicodebig", Utf16(None)),
        info("UTF-16BE", "utf_16be x-utf-16be iso-10646-ucs-2 unicodebigunmarked", Utf16(Some(false))),
        info("UTF-16LE", "utf_16le x-utf-16le unicodelittleunmarked", Utf16(Some(true))),
        info("UTF-32", "utf32 utf_32", Utf32(None)),
        info("UTF-32BE", "utf_32be x-utf-32be", Utf32(Some(false))),
        info("UTF-32LE", "utf_32le x-utf-32le", Utf32(Some(true))),
        info("Big5", "csbig5", Library(encoding_rs::BIG5)),
        info(
            "EUC-JP",
            "eucjp euc_jp eucjis x-eucjp x-euc-jp cseucpkdfmtjapanese extended_unix_code_packed_format_for_japanese",
            Library(encoding_rs::EUC_JP),
        ),
        info("EUC-KR", "euckr euc_kr cseuckr ks_c_5601-1987 ksc5601 ksc5601-1987 ksc5601_1987 ksc_5601 5601", Library(encoding_rs::EUC_KR)),
        info("GB18030", "gb18030-2022", Library(encoding_rs::GB18030)),
        info("GB2312", "gb2312-80 gb2312-1980 euccn euc-cn euc_cn x-euc-cn", Library(encoding_rs::GBK)),
        info("GBK", "cp936 windows-936", Library(encoding_rs::GBK)),
        info("ISO-2022-JP", "iso2022jp jis jis_encoding csiso2022jp csjisencoding", Library(encoding_rs::ISO_2022_JP)),
        info("Shift_JIS", "sjis shift-jis x-sjis ms_kanji csshiftjis", Library(encoding_rs::SHIFT_JIS)),
        info("windows-31j", "ms932 windows-932 cswindows31j", Library(encoding_rs::SHIFT_JIS)),
        info("x-windows-949", "ms949 ms_949 windows949 windows-949", Library(encoding_rs::EUC_KR)),
        info("x-windows-950", "ms950 windows-950", Library(encoding_rs::BIG5)),
    ];
    infos.extend(tables::SINGLE_BYTE.iter().map(|(name, aliases, chars)| info(name, aliases, Table(OnceLock::new(), chars))));
    infos
});

const REPLACEMENT: char = char::REPLACEMENT_CHARACTER;

impl Charset {
    pub const UTF_8: Self = Self(0);
    pub const US_ASCII: Self = Self(1);
    pub const ISO_8859_1: Self = Self(2);
    pub const UTF_16: Self = Self(3);
    pub const UTF_16BE: Self = Self(4);
    pub const UTF_16LE: Self = Self(5);
    const UTF_32BE: Self = Self(7);
    const UTF_32LE: Self = Self(8);

    fn info(self) -> &'static Info {
        &INFOS[self.0 as usize]
    }

    pub fn name(self) -> &'static str {
        self.info().name
    }

    /// `CharsetToolkit.getAvailableCharsets`: all, by name.
    pub fn all() -> Vec<Self> {
        let mut all: Vec<_> = (0..INFOS.len() as u8).map(Self).collect();
        all.sort_by_key(|charset| charset.name().to_lowercase());
        all
    }

    /// `CharsetToolkit.forName`.
    pub fn named(name: &str) -> Option<Self> {
        let name = name.trim().to_lowercase();
        let is_it = |info: &Info| info.name.eq_ignore_ascii_case(&name) || info.aliases.split(' ').any(|alias| alias == name);
        INFOS.iter().position(is_it).map(|index| Self(index as u8))
    }

    /// `getMandatoryBom`: what a file in it starts with, if it has to.
    pub fn mandatory_bom(self) -> Option<&'static [u8]> {
        Some(match self {
            Self::UTF_16LE => &[0xff, 0xfe],
            Self::UTF_16BE => &[0xfe, 0xff],
            Self::UTF_32BE => &[0, 0, 0xfe, 0xff],
            Self::UTF_32LE => &[0xff, 0xfe, 0, 0],
            _ => return None,
        })
    }

    /// `getPossibleBom`.
    pub fn possible_bom(self) -> Option<&'static [u8]> {
        if self == Self::UTF_8 { Some(&[0xef, 0xbb, 0xbf]) } else { self.mandatory_bom() }
    }

    /// `guessFromBOM`: the encoding that the first bytes name.
    pub fn of_bom(bytes: &[u8]) -> Option<Self> {
        let all = [Self::UTF_8, Self::UTF_32BE, Self::UTF_32LE, Self::UTF_16LE, Self::UTF_16BE];
        all.into_iter().find(|charset| bytes.starts_with(charset.possible_bom().unwrap()))
    }

    fn table(self) -> Option<&'static Table> {
        let Coder::Table(table, chars) = &self.info().coder else { return None };
        Some(table.get_or_init(|| {
            let half: Vec<char> = chars.chars().collect();
            let chars: Vec<char> = (0..256 - half.len()).map(|byte| byte as u8 as char).chain(half.iter().copied()).collect();
            let mut bytes = HashMap::new();
            for (byte, char) in chars.iter().enumerate().filter(|(_, char)| **char != REPLACEMENT) {
                bytes.entry(*char).or_insert(byte as u8);
            }
            Table { chars, bytes }
        }))
    }

    /// The text of `bytes`, and whether some of them stand for nothing in this encoding: those are U+FFFD in the text.
    pub fn decode(self, bytes: &[u8]) -> (Cow<'_, str>, bool) {
        let text: String = match &self.info().coder {
            Coder::Utf8 => {
                let text = String::from_utf8_lossy(bytes);
                let is_whole = matches!(text, Cow::Borrowed(_));
                return (text, !is_whole);
            }
            Coder::Library(encoding) => return encoding.decode_without_bom_handling(bytes),
            Coder::Direct(last) => bytes.iter().map(|byte| if byte <= last { *byte as char } else { REPLACEMENT }).collect(),
            Coder::Table(..) => {
                let table = &self.table().unwrap().chars;
                bytes.iter().map(|byte| table[*byte as usize]).collect()
            }
            Coder::Utf16(order) => {
                let marked = order.is_none().then(|| [[0xff, 0xfe], [0xfe, 0xff]].iter().position(|bom| bytes.starts_with(bom))).flatten();
                let bytes = if marked.is_some() { &bytes[2..] } else { bytes };
                let is_little = order.unwrap_or(marked == Some(0));
                let units =
                    bytes.as_chunks().0.iter().map(|&pair| if is_little { u16::from_le_bytes(pair) } else { u16::from_be_bytes(pair) });
                let rest = (bytes.len() % 2 == 1).then_some(REPLACEMENT);
                char::decode_utf16(units).map(|char| char.unwrap_or(REPLACEMENT)).chain(rest).collect()
            }
            Coder::Utf32(order) => {
                let is_marked = order.is_none() && bytes.starts_with(&[0xff, 0xfe, 0, 0]);
                let bytes = if is_marked || order.is_none() && bytes.starts_with(&[0, 0, 0xfe, 0xff]) { &bytes[4..] } else { bytes };
                let is_little = order.unwrap_or(is_marked);
                let units =
                    bytes.as_chunks().0.iter().map(|&four| if is_little { u32::from_le_bytes(four) } else { u32::from_be_bytes(four) });
                let rest = (!bytes.len().is_multiple_of(4)).then_some(REPLACEMENT);
                units.map(|unit| char::from_u32(unit).unwrap_or(REPLACEMENT)).chain(rest).collect()
            }
        };
        let is_lossy = text.contains(REPLACEMENT);
        (text.into(), is_lossy)
    }

    /// `text` in this encoding, with question marks for what it lacks, and whether there was any of that.
    pub fn encode(self, text: &str) -> (Vec<u8>, bool) {
        let mut is_lossy = false;
        let bytes = match &self.info().coder {
            Coder::Utf8 => text.as_bytes().to_vec(),
            Coder::Utf16(order) => {
                let bom = order.is_none().then_some(0xfeff);
                let units = bom.into_iter().chain(text.encode_utf16());
                units.flat_map(|unit| if *order == Some(true) { unit.to_le_bytes() } else { unit.to_be_bytes() }).collect()
            }
            Coder::Utf32(order) => text
                .chars()
                .flat_map(|char| if *order == Some(true) { (char as u32).to_le_bytes() } else { (char as u32).to_be_bytes() })
                .collect(),
            Coder::Direct(_) | Coder::Table(..) => {
                let bytes = text.chars().map(|char| {
                    self.byte_of(char).unwrap_or_else(|| {
                        is_lossy = true;
                        self.byte_of('?').unwrap_or(b'?')
                    })
                });
                bytes.collect()
            }
            Coder::Library(encoding) => {
                let mut encoder = encoding.new_encoder();
                let mut bytes = Vec::with_capacity(text.len() + 16);
                let mut rest = text;
                loop {
                    let room = encoder.max_buffer_length_from_utf8_without_replacement(rest.len()).unwrap_or(0);
                    bytes.reserve(room.max(16));
                    let (result, read) = encoder.encode_from_utf8_to_vec_without_replacement(rest, &mut bytes, true);
                    rest = &rest[read..];
                    match result {
                        encoding_rs::EncoderResult::InputEmpty => break,
                        encoding_rs::EncoderResult::OutputFull => {}
                        encoding_rs::EncoderResult::Unmappable(_) => {
                            is_lossy = true;
                            bytes.push(b'?');
                        }
                    }
                }
                bytes
            }
        };
        (bytes, is_lossy)
    }

    fn byte_of(self, char: char) -> Option<u8> {
        match &self.info().coder {
            Coder::Direct(last) => u8::try_from(char).ok().filter(|byte| byte <= last),
            _ => self.table()?.bytes.get(&char).copied(),
        }
    }

    /// Whether every text can be written in it.
    pub fn is_unicode(self) -> bool {
        matches!(self.info().coder, Coder::Utf8 | Coder::Utf16(_) | Coder::Utf32(_))
    }

    /// `CharsetUtil.findUnmappableCharacters`, the bytes of all in `text` that this encoding lacks, those beside each other as one.
    pub fn unmappable(self, text: &str) -> Vec<Range<usize>> {
        let mut found: Vec<Range<usize>> = Vec::new();
        if self.is_unicode() {
            return found;
        }
        let is_there = |char: char| match &self.info().coder {
            Coder::Library(_) => !self.encode(char.encode_utf8(&mut [0; 4])).1,
            _ => self.byte_of(char).is_some(),
        };
        let mut known = HashMap::new();
        for (at, char) in text.char_indices().filter(|(_, char)| !char.is_ascii()) {
            if !*known.entry(char).or_insert_with(|| is_there(char)) {
                match found.last_mut() {
                    Some(last) if last.end == at => last.end = at + char.len_utf8(),
                    _ => found.push(at..at + char.len_utf8()),
                }
            }
        }
        found
    }
}

impl Default for Charset {
    fn default() -> Self {
        Self::UTF_8
    }
}

impl std::fmt::Debug for Charset {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// `LoadTextUtil.AutoDetectionReason`: what in a file told its encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detected {
    Bom,
    Bytes,
}

/// What is known of a file before it is read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Expected {
    /// `EncodingRegistry.getEncoding`: the encoding chosen for it, its folder or the project, or the usual one.
    pub charset: Charset,
    /// What its type has instead of it, unless the bytes tell more (`PropertiesFileType.getCharset`).
    pub of_type: Option<Charset>,
    /// Whether its type is one of texts.
    pub is_text: bool,
}

type Source = fn(&Path) -> Expected;

static SOURCE: OnceLock<Source> = OnceLock::new();

/// Has `source` tell what is expected of each file; the first one stays.
pub fn set_source(source: Source) {
    SOURCE.set(source).ok();
}

/// What is expected of the file at `path`.
pub(crate) fn expected(path: &Path) -> Expected {
    SOURCE.get().map(|source| source(path)).unwrap_or_default()
}

/// How the bytes of a file are to be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Reading {
    pub charset: Charset,
    pub detected: Option<Detected>,
}

/// `CharsetToolkit.GuessedEncoding`.
#[derive(Clone, Copy, PartialEq)]
enum Guess {
    SevenBit,
    Utf8,
    NotUtf8,
    Binary,
}

/// `CharsetToolkit.BINARY_THRESHOLD`: no text has characters below it.
const BINARY_THRESHOLD: u8 = 9;

/// `CharsetToolkit.guessFromContent`.
fn guess(bytes: &[u8]) -> Guess {
    if bytes.iter().any(|byte| *byte < BINARY_THRESHOLD) {
        return Guess::Binary;
    }
    if bytes.is_ascii() {
        return Guess::SevenBit;
    }
    // A character that the end cuts off doesn't count.
    match std::str::from_utf8(bytes) {
        Err(error) if error.error_len().is_some() => Guess::NotUtf8,
        _ => Guess::Utf8,
    }
}

/// Whether a file that starts with these bytes is one of text, whatever its encoding.
pub fn is_text(head: &[u8]) -> bool {
    Charset::of_bom(head).is_some() || guess(head) != Guess::Binary
}

/// `LoadTextUtil.restoreDetectedFromContentFlag`: what in the bytes just written to a file tells its encoding.
pub fn detected(bytes: &[u8]) -> Option<Detected> {
    match Charset::of_bom(bytes) {
        Some(_) => Some(Detected::Bom),
        None => (guess(bytes) == Guess::Utf8).then_some(Detected::Bytes),
    }
}

/// `LoadTextUtil.detectInternalCharsetAndSetBOM`: how to read the bytes of a file of `language`, or nothing if they are no text
/// (`FileTypeDetectionService`).
pub(crate) fn detect(bytes: &[u8], language: Option<&str>, expected: Expected) -> Option<Reading> {
    if let Some(charset) = Charset::of_bom(bytes) {
        return Some(Reading { charset, detected: Some(Detected::Bom) });
    }
    let guess = guess(bytes);
    let detected = (guess == Guess::Utf8).then_some(Detected::Bytes);
    // `guessFromBytes`: that of the project or the file counts if the text comes out of it unharmed.
    let is_safe = |charset: Charset| {
        let (text, is_lossy) = charset.decode(bytes);
        !is_lossy && charset.encode(&text).0 == bytes
    };
    let guessed = match guess {
        Guess::Utf8 => Some(Charset::UTF_8),
        Guess::NotUtf8 if expected.charset != Charset::UTF_8 && is_safe(expected.charset) => Some(expected.charset),
        _ => None,
    };
    let own = match language {
        // `XmlLikeFileType.getCharset`, `HtmlFileType.getCharset`.
        Some("xml" | "html") => guessed
            .or_else(|| declared(&Charset::ISO_8859_1.decode(bytes).0, language))
            .or((language == Some("xml")).then_some(Charset::UTF_8)),
        Some("python") => declared(&String::from_utf8_lossy(&bytes[..bytes.len().min(PYTHON_START)]), language),
        // `TomlFileType.getCharset`.
        Some("toml") => Some(Charset::UTF_8),
        _ => guessed.or(expected.of_type),
    };
    let charset = own.or(guessed).unwrap_or(expected.charset);
    // IntelliJ asks for the type of a file that has no known one and isn't in UTF-8, and takes any for a text if another encoding
    // was chosen (`processTextFromBinaryPresentationOrNull`).
    let has_low_bytes = matches!(charset.name(), "UTF-16" | "UTF-16BE" | "UTF-16LE" | "UTF-32" | "UTF-32BE" | "UTF-32LE");
    (expected.is_text || guess != Guess::Binary || has_low_bytes).then_some(Reading { charset, detected })
}

/// `DiffContentFactoryImpl.guessCharset`: the encoding of a revision of a file that is in the encoding `own` now, or whose type
/// has one of its own.
pub fn of_revision(bytes: &[u8], language: Option<&str>, own: Charset, of_type: Option<Charset>) -> Charset {
    if let Some(charset) = Charset::of_bom(bytes) {
        return charset;
    }
    if has_declarations(language) || language == Some("toml") || of_type.is_some() {
        let expected = Expected { charset: own, of_type, is_text: true };
        return detect(bytes, language, expected).map_or(own, |reading| reading.charset);
    }
    // `takeCharsetOrGuessUTF`.
    if own == Charset::UTF_8 || !own.decode(bytes).1 || std::str::from_utf8(bytes).is_err() { own } else { Charset::UTF_8 }
}

/// How much of a Python file is looked at for its encoding, in bytes.
const PYTHON_START: usize = 256;
/// `MAX_CHARSET_ENCODING_LINE`.
const PYTHON_LINES: usize = 2;

/// Whether texts in `language` may say what encoding they are in (`overridesExtractCharsetFromContent`).
pub(crate) fn has_declarations(language: Option<&str>) -> bool {
    matches!(language, Some("xml" | "html" | "python"))
}

/// The same of the texts of files with this path.
pub fn may_declare(path: &std::path::Path) -> bool {
    has_declarations(jolt_syntax::Language::for_path(path).map(|language| language.name))
}

/// `CharsetUtil.extractCharsetFromFileContent`: the encoding that a text in `language` says it is in. XML is in UTF-8 unless it says
/// something else; other languages have no such declarations.
pub fn from_content(text: &str, language: Option<&str>) -> Option<Charset> {
    declared(text, language).or((language == Some("xml")).then_some(Charset::UTF_8))
}

fn declared(text: &str, language: Option<&str>) -> Option<Charset> {
    match language? {
        "xml" => of_prolog(text),
        "html" => of_prolog(text).or_else(|| of_meta_tag(text)),
        // `ENCODING_PATTERN`, `normalizeCharset`.
        "python" => {
            static CODING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"coding[:=]\s*([-\w.]+)").unwrap());
            let name = text.lines().take(PYTHON_LINES).find_map(|line| Some(CODING.captures(line)?[1].to_lowercase()))?;
            Charset::named(if name == "latin-1" { "iso-8859-1" } else { &name })
        }
        _ => None,
    }
}

/// `XmlCharsetDetector.extractXmlEncodingFromProlog`.
fn of_prolog(text: &str) -> Option<Charset> {
    static ENCODING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"encoding\s*=\s*(?:"([^"]*)"|'([^']*)')"#).unwrap());
    let prolog = text.trim_start().strip_prefix("<?xml")?;
    let prolog = prolog.split("?>").next()?;
    let found = ENCODING.captures(prolog)?;
    Charset::named(found.get(1).or(found.get(2))?.as_str())
}

/// `CharsetDetector.detectCharsetFromMetaTag`: what a `meta` tag of the head says.
fn of_meta_tag(text: &str) -> Option<Charset> {
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<!--.*?-->|<(/?[a-zA-Z][-\w:]*)[^>]*>").unwrap());
    static CHARSET: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?i)\bcharset\s*=\s*["']?\s*([-\w.:]+)"#).unwrap());
    let mut is_in_head = false;
    for tag in TAG.captures_iter(text) {
        let Some(name) = tag.get(1) else { continue };
        match name.as_str().to_lowercase().as_str() {
            "html" => {}
            "head" => is_in_head = true,
            "/head" => return None,
            _ if !is_in_head => return None,
            "meta" => {
                if let Some(found) = CHARSET.captures(&tag[0]) {
                    return Charset::named(&found[1]);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: Expected = Expected { charset: Charset::UTF_8, of_type: None, is_text: true };

    fn read(bytes: &[u8], language: Option<&str>, charset: Charset, is_text: bool) -> Option<(&'static str, Option<Detected>)> {
        detect(bytes, language, Expected { charset, of_type: None, is_text }).map(|reading| (reading.charset.name(), reading.detected))
    }

    #[test]
    fn names() {
        let named = |name| Charset::named(name).map(Charset::name);
        for (name, expected) in [
            ("utf-8", "UTF-8"),
            ("UTF8", "UTF-8"),
            ("latin1", "ISO-8859-1"),
            ("cp1252", "windows-1252"),
            ("Windows-1251", "windows-1251"),
            ("sjis", "Shift_JIS"),
            ("cp437", "IBM437"),
            ("macroman", "x-MacRoman"),
        ] {
            assert_eq!(named(name), Some(expected), "{name}");
        }
        assert_eq!((named("nothing"), named("")), (None, None));
        let constants = [Charset::UTF_16BE, Charset::UTF_16LE, Charset::UTF_32BE, Charset::UTF_32LE].map(Charset::name);
        assert_eq!(constants, ["UTF-16BE", "UTF-16LE", "UTF-32BE", "UTF-32LE"]);
    }

    #[test]
    fn there_and_back() {
        for charset in Charset::all() {
            let (bytes, is_lossy) = charset.encode("Some text (1).\n");
            assert!(!is_lossy, "{charset:?}");
            assert_eq!(charset.decode(&bytes), ("Some text (1).\n".into(), false), "{charset:?}");
            // Every byte that stands for something comes back, unless two stand for the same.
            if let Some(table) = charset.table() {
                assert_eq!(table.chars.len(), 256, "{charset:?}");
                assert!(table.bytes.len() > 150, "{charset:?}");
            }
        }
    }

    #[test]
    fn texts() {
        let named = |name| Charset::named(name).unwrap();
        for (name, text, bytes) in [
            ("ISO-8859-1", "é\u{80}", &b"\xe9\x80"[..]),
            ("windows-1252", "é€–", b"\xe9\x80\x96"),
            ("windows-1251", "Привет", b"\xcf\xf0\xe8\xe2\xe5\xf2"),
            ("KOI8-R", "Привет", b"\xf0\xd2\xc9\xd7\xc5\xd4"),
            ("IBM437", "é█", b"\x82\xdb"),
            ("IBM037", "Ab\n", b"\xc1\x82\x15"),
            ("Shift_JIS", "日本", b"\x93\xfa\x96\x7b"),
            ("EUC-JP", "日本", b"\xc6\xfc\xcb\xdc"),
            ("GBK", "中文", b"\xd6\xd0\xce\xc4"),
            ("Big5", "中文", b"\xa4\xa4\xa4\xe5"),
            ("EUC-KR", "한글", b"\xc7\xd1\xb1\xdb"),
            ("UTF-16", "a😀", b"\xfe\xff\0a\xd8\x3d\xde\0"),
            ("UTF-16LE", "a", b"a\0"),
            ("UTF-32BE", "a", b"\0\0\0a"),
        ] {
            assert_eq!(named(name).encode(text), (bytes.to_vec(), false), "{name}");
            assert_eq!(named(name).decode(bytes), (text.into(), false), "{name}");
        }
        assert_eq!(Charset::US_ASCII.encode("aé"), (b"a?".to_vec(), true));
        assert_eq!(named("Shift_JIS").encode("aéb"), (b"a?b".to_vec(), true));
        assert_eq!(Charset::US_ASCII.decode(b"a\xe9"), ("a\u{fffd}".into(), true));
        assert_eq!(Charset::UTF_8.decode(b"a\xe9b"), ("a\u{fffd}b".into(), true));
        assert_eq!(named("windows-1252").decode(b"\x81"), ("\u{fffd}".into(), true));
        assert_eq!(Charset::UTF_16LE.decode(b"a\0b"), ("a\u{fffd}".into(), true));
    }

    #[test]
    fn unmappable_characters() {
        assert_eq!(Charset::ISO_8859_1.unmappable("aé–—b☃"), [3..9, 10..13]);
        assert_eq!(Charset::named("Shift_JIS").unwrap().unmappable("日本é"), [6..8]);
        assert!(Charset::UTF_16LE.unmappable("☃").is_empty());
    }

    #[test]
    fn by_the_first_bytes() {
        for (bytes, name) in [
            (&b"\xef\xbb\xbfa"[..], "UTF-8"),
            (b"\xff\xfea\0", "UTF-16LE"),
            (b"\xfe\xff\0a", "UTF-16BE"),
            (b"\xff\xfe\0\0a\0\0\0", "UTF-32LE"),
            (b"\0\0\xfe\xff\0\0\0a", "UTF-32BE"),
        ] {
            assert_eq!(read(bytes, None, Charset::ISO_8859_1, false), Some((name, Some(Detected::Bom))));
        }
    }

    #[test]
    fn of_revisions() {
        let (utf8, latin, ascii) = (Charset::UTF_8, Charset::ISO_8859_1, Charset::named("US-ASCII").unwrap());
        assert_eq!(of_revision(b"caf\xe9", None, latin, None), latin);
        assert_eq!(of_revision(b"caf\xe9", None, utf8, None), utf8);
        assert_eq!(of_revision("café".as_bytes(), None, latin, None), latin);
        assert_eq!(of_revision("café".as_bytes(), None, ascii, None), utf8);
        assert_eq!(of_revision(b"\xef\xbb\xbfa", None, latin, None), utf8);
        assert_eq!(of_revision(b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><a>\xe9</a>", Some("xml"), utf8, None), latin);
        assert_eq!(of_revision(b"a=\xe9b", None, utf8, Some(latin)), latin);
    }

    #[test]
    fn by_the_content() {
        let (utf8, latin) = ("é".as_bytes(), b"\xe9 \n");
        // UTF-8 counts whatever was chosen.
        assert_eq!(read(utf8, None, Charset::ISO_8859_1, true), Some(("UTF-8", Some(Detected::Bytes))));
        assert_eq!(read(latin, None, Charset::ISO_8859_1, true), Some(("ISO-8859-1", None)));
        assert_eq!(read(latin, None, Charset::UTF_8, true), Some(("UTF-8", None)));
        // A file of an unknown type is a text too, in a wrong encoding.
        assert_eq!(read(latin, None, Charset::UTF_8, false), Some(("UTF-8", None)));
        assert_eq!(read(latin, None, Charset::ISO_8859_1, false), Some(("ISO-8859-1", None)));
        assert_eq!(read(b"a\0b", None, Charset::UTF_8, false), None);
        assert_eq!(read(b"a\0b", None, Charset::ISO_8859_1, false), None);
        assert_eq!(read(b"a\0", None, Charset::UTF_16LE, false), Some(("UTF-16LE", None)));
        assert_eq!(read(b"a\0b", None, Charset::UTF_8, true), Some(("UTF-8", None)));
        assert_eq!(read(b"a", None, Charset::ISO_8859_1, false), Some(("ISO-8859-1", None)));
        assert_eq!(read(b"", None, Charset::UTF_8, false), Some(("UTF-8", None)));
        // Cut off within a character.
        assert_eq!(guess(b"a\xc3") as u8, Guess::Utf8 as u8);
    }

    #[test]
    fn by_what_the_text_says() {
        let name = |text: &str, language| {
            // At the very end the character would count as one that is cut off.
            let bytes = Charset::ISO_8859_1.encode(&format!("{text}\n")).0;
            detect(&bytes, Some(language), TEXT).unwrap().charset.name()
        };
        assert_eq!(name("<?xml version='1.0' encoding='windows-1251'?><a>é</a>", "xml"), "windows-1251");
        assert_eq!(name("<?xml version='1.0'?><a encoding='windows-1251'>é</a>", "xml"), "UTF-8");
        assert_eq!(name("<!DOCTYPE html>\n<html><head><meta charset=\"koi8-r\"><body>é", "html"), "KOI8-R");
        let equivalent = "<HEAD><title>é</title><META http-equiv=Content-Type content='text/html; charset=windows-1251'>";
        assert_eq!(name(equivalent, "html"), "windows-1251");
        assert_eq!(name("<head><!-- <meta charset='koi8-r'> --><meta charset='latin1'>é", "html"), "ISO-8859-1");
        assert_eq!(name("<meta charset='koi8-r'>é", "html"), "UTF-8");
        assert_eq!(name("<head></head><body><meta charset='koi8-r'>é", "html"), "UTF-8");
        assert_eq!(name("#!/bin/python\n# -*- coding: latin-1 -*-\ns = 'é'", "python"), "ISO-8859-1");
        assert_eq!(name("#\n#\n# coding=latin-1\ns = 'é'", "python"), "UTF-8");
        assert_eq!(from_content("<a/>", Some("xml")), Some(Charset::UTF_8));
        assert_eq!((from_content("<a/>", Some("html")), from_content("a", None)), (None, None));
    }
}
