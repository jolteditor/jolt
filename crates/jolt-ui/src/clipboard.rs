// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/CopyPasteManagerWithHistory.java
// - platform/platform-impl/src/com/intellij/ide/CopyPasteManagerEx.java
// - platform/platform-impl/src/com/intellij/ide/ClipboardSynchronizer.java

//! Text copied in this application, shared across project windows and never persisted.
use std::time::Duration;

use futures::FutureExt as _;
use gpui::{App, ClipboardEntry, ClipboardItem, ClipboardKind, Context, ExternalPaths, Global, SharedString, Subscription, Task};
use jolt_util::machine_path::MachinePathBuf;

/// `clipboard.history.max.items` and `clipboard.history.max.memory` (registry.properties).
const MAX_ITEMS: usize = 100;
const MAX_MEMORY: usize = 10_000_000;

/// `XWinClipboardHandler`: how long to wait for the program that filled the clipboard, to learn what kind of thing it has, and to get
/// the thing itself. Only Linux has to ask that program, and one that is busy or stopped would hold up everything else.
const SHORT_TIMEOUT: Duration = Duration::from_millis(300);
const LONG_TIMEOUT: Duration = Duration::from_millis(2000);

/// Something copied (a `Transferable` with a text).
#[derive(Clone)]
pub struct Entry {
    pub text: SharedString,
    item: ClipboardItem,
    rich: Option<Rich>,
    /// Tells it from another one with the same text.
    id: usize,
}

/// What was copied, the last first (`myData`).
#[derive(Default)]
struct History {
    entries: Vec<Entry>,
    next_id: usize,
}
impl Global for History {}

impl History {
    /// `addNewContentToStack`: an entry that says the same goes.
    fn remember(&mut self, item: ClipboardItem, rich: Option<Rich>) {
        let text = item.text().unwrap_or_default();
        let carets =
            |item: &ClipboardItem| copied_with(item).map(|copied| copied.carets).filter(|carets| carets.len() != 1).unwrap_or_default();
        // `CaretStateTransferableData.areEquivalent`.
        let at = carets(&item);
        self.entries.iter().position(|old| old.text == text && carets(&old.item) == at).map(|old| self.entries.remove(old));
        self.add(item, rich, MAX_ITEMS, MAX_MEMORY);
    }

    /// `addToTheTopOfTheStack`.
    fn add(&mut self, item: ClipboardItem, rich: Option<Rich>, count: usize, limit: usize) {
        let text = item.text().unwrap_or_default();
        if text.is_empty() {
            return;
        }
        self.next_id += 1;
        self.entries.insert(0, Entry { text: text.into(), item, rich, id: self.next_id });
        self.entries.truncate(count);
        // `deleteAfterAllowedMaximum`, in Java's characters: the newest one and small ones stay.
        let size = |entry: &Entry| entry.text.encode_utf16().count();
        let mut total: usize = self.entries.iter().map(size).sum();
        for entry in self.entries.iter_mut().skip(1).rev() {
            if total <= limit {
                break;
            }
            let units = size(entry);
            if units > limit / count / 10 {
                // `clipboard.history.purged.item`.
                let purged = "<purged>";
                *entry = Entry { text: purged.into(), item: ClipboardItem::new_string(purged.into()), rich: None, id: entry.id };
                total = total - units + purged.len();
            }
        }
    }

    fn text(&self) -> Option<&SharedString> {
        self.entries.first().map(|entry| &entry.text)
    }
}

pub fn write(text: String, cx: &mut App) {
    copy(ClipboardItem::new_string(text), None, cx);
}

/// What an editor says about the text it copies.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Copied {
    /// Whole lines, copied with nothing selected (`CopyPasteOptions.isCopiedFromEmptySelection`).
    pub lines: bool,
    /// The characters each caret copied (`CaretStateTransferableData`).
    pub carets: Vec<(usize, usize)>,
    /// How the string it was copied from has it, if the text was unescaped (`RawText`).
    pub raw: Option<String>,
}

impl Copied {
    /// As the clipboard's metadata: `copied lines 0-3 4-6`, then the raw text on lines of its own.
    fn to_metadata(&self) -> String {
        let carets = self.carets.iter().map(|(start, end)| format!(" {start}-{end}"));
        let raw = self.raw.as_ref().map(|raw| format!("\n{raw}")).unwrap_or_default();
        format!("copied {}{}{raw}", if self.lines { "lines" } else { "text" }, carets.collect::<String>())
    }

    fn from_metadata(text: &str) -> Option<Self> {
        let (text, raw) = text.split_once('\n').map_or((text, None), |(text, raw)| (text, Some(raw.to_owned())));
        let mut parts = text.strip_prefix("copied ")?.split(' ');
        let lines = parts.next()? == "lines";
        let carets = parts.map(|part| part.split_once('-').and_then(|(start, end)| Some((start.parse().ok()?, end.parse().ok()?))));
        Some(Self { lines, carets: carets.collect::<Option<_>>()?, raw })
    }
}

#[test]
fn what_was_copied_survives_the_clipboard() {
    let copied = Copied { lines: true, carets: vec![(0, 3), (4, 6)], raw: Some("a\nb".into()) };
    assert_eq!(Copied::from_metadata(&copied.to_metadata()), Some(copied));
    assert_eq!(Copied::from_metadata("{}"), None);
}

/// Copied text with its colors, for other applications.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rich {
    pub html: String,
    pub rtf: String,
}

/// The rich text that went with the last copy to a test's private clipboard.
#[derive(Default)]
struct PrivateRich(Option<Rich>);
impl Global for PrivateRich {}

pub fn private_rich(cx: &App) -> Option<Rich> {
    cx.try_global::<PrivateRich>()?.0.clone()
}

pub fn write_copied(text: String, copied: Copied, rich: Option<Rich>, cx: &mut App) {
    copy(ClipboardItem::new_string_with_metadata(text, copied.to_metadata()), rich, cx);
}

/// `CopyPasteManager.setContents`.
/// The image editor copies the original pixels, without the grid or background.
pub fn write_image(image: &gpui::Image, cx: &mut App) {
    put(ClipboardItem::new_image(image), None, cx);
}

fn copy(item: ClipboardItem, rich: Option<Rich>, cx: &mut App) {
    cx.default_global::<History>().remember(item.clone(), rich.clone());
    put(item, rich, cx);
}

/// Adds the forms gpui has no way to write to what it just put on the clipboard.
#[cfg(target_os = "macos")]
fn add_rich(rich: &Rich) {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeHTML, NSPasteboardTypeRTF};
    let pasteboard = NSPasteboard::generalPasteboard();
    // SAFETY: the types are AppKit's own constants, and there is no owner.
    let types = unsafe { [NSPasteboardTypeHTML, NSPasteboardTypeRTF] };
    unsafe { pasteboard.addTypes_owner(&objc2_foundation::NSArray::from_slice(&types), None) };
    for (kind, text) in types.into_iter().zip([&rich.html, &rich.rtf]) {
        pasteboard.setData_forType(Some(&objc2_foundation::NSData::with_bytes(text.as_bytes())), kind);
    }
}

#[cfg(not(target_os = "macos"))]
fn add_rich(_: &Rich) {}

/// The files last copied here, and the text that went with them. They count as on the clipboard as long as it has the text,
/// where files can't be written to it.
struct WrittenFiles {
    paths: Vec<MachinePathBuf>,
    text: String,
}
impl Global for WrittenFiles {}

/// Copies files and folders, with a text for what takes no files (`PsiCopyPasteManager.MyTransferable`).
pub fn write_files(paths: &[MachinePathBuf], text: String, cx: &mut App) {
    let item = ClipboardItem::new_string(text.clone());
    cx.default_global::<History>().remember(item.clone(), None);
    if cx.has_global::<Private>() {
        let files = ClipboardEntry::ExternalPaths(ExternalPaths(paths.iter().filter_map(|path| path.as_local().map(Into::into)).collect()));
        let entries = std::iter::once(files).chain(item.into_entries()).collect();
        return put(ClipboardItem { entries }, None, cx);
    }
    put(item, None, cx);
    add_files(paths);
    cx.set_global(WrittenFiles { paths: paths.to_vec(), text });
}

/// Adds the files, which gpui can only read, to what it just put on the clipboard.
#[cfg(target_os = "macos")]
fn add_files(paths: &[MachinePathBuf]) {
    use objc2_app_kit::NSPasteboard;
    use objc2_foundation::{NSArray, NSString};
    #[expect(deprecated, reason = "the form that gpui reads, and that other applications know")]
    let kind = unsafe { objc2_app_kit::NSFilenamesPboardType };
    let pasteboard = NSPasteboard::generalPasteboard();
    // SAFETY: the type is AppKit's own constant, there is no owner, and a list of strings is what the type holds.
    unsafe { pasteboard.addTypes_owner(&NSArray::from_slice(&[kind]), None) };
    let names: Vec<_> = paths.iter().filter_map(|path| path.as_local()).map(|path| NSString::from_str(&path.to_string_lossy())).collect();
    unsafe { pasteboard.setPropertyList_forType(&NSArray::from_retained_slice(&names), kind) };
}

#[cfg(not(target_os = "macos"))]
fn add_files(_: &[MachinePathBuf]) {}

/// The files and folders on the clipboard, of this application or another one.
pub fn files(cx: &App) -> Vec<MachinePathBuf> {
    item(cx).map(|item| files_in(&item, cx)).unwrap_or_default()
}

/// Whether the clipboard has files or folders, for an action that is only shown yet (`areDataFlavorsAvailable`).
pub fn has_files(cx: &App) -> bool {
    item_within(SHORT_TIMEOUT, ClipboardKind::Standard, cx).is_some_and(|item| !files_in(&item, cx).is_empty())
}

/// The files and folders in what the clipboard holds.
pub fn files_in(item: &ClipboardItem, cx: &App) -> Vec<MachinePathBuf> {
    let files = item.entries().iter().find_map(|entry| match entry {
        ClipboardEntry::ExternalPaths(files) => Some(files.paths().iter().map(Into::into).collect()),
        _ => None,
    });
    let written = || {
        let written = cx.try_global::<WrittenFiles>().filter(|_| !cx.has_global::<Private>())?;
        (item.text()? == written.text).then(|| written.paths.clone())
    };
    files.or_else(written).unwrap_or_default()
}

/// Tells when something is copied in this application.
pub fn observe<T: 'static>(cx: &mut Context<T>, changed: impl FnMut(&mut T, &mut Context<T>) + 'static) -> Subscription {
    cx.observe_global::<History>(changed)
}

/// The clipboard of a test, which leaves the system's alone.
struct Private(Option<ClipboardItem>);
impl Global for Private {}

/// Keeps what is copied from now on inside the application, for tests of it.
pub fn keep_private(text: Option<String>, cx: &mut App) {
    cx.set_global(Private(text.map(ClipboardItem::new_string)));
}

/// Keeps what is copied inside the application as well, with only `texts` copied so far, the last first.
pub fn keep_private_history(texts: impl DoubleEndedIterator<Item = String>, cx: &mut App) {
    keep_private(None, cx);
    cx.set_global(History::default());
    texts.rev().for_each(|text| write(text, cx));
}

/// `setSystemClipboardContent`.
fn put(item: ClipboardItem, rich: Option<Rich>, cx: &mut App) {
    if cx.has_global::<Private>() {
        cx.global_mut::<Private>().0 = Some(item);
        cx.set_global(PrivateRich(rich));
        return;
    }
    cx.write_clipboard(ClipboardKind::Standard, item);
    if let Some(rich) = rich {
        add_rich(&rich);
    }
}

/// What the clipboard holds.
pub fn item(cx: &App) -> Option<ClipboardItem> {
    item_within(LONG_TIMEOUT, ClipboardKind::Standard, cx)
}

/// What the clipboard holds, without waiting for it.
pub fn item_later(cx: &App) -> Task<Option<ClipboardItem>> {
    if let Some(private) = cx.try_global::<Private>() {
        return Task::ready(private.0.clone());
    }
    let read = cx.read_clipboard_async(ClipboardKind::Standard);
    cx.background_executor().spawn(async move { read.await.ok().flatten() })
}

/// What a clipboard holds, if that is known in time.
fn item_within(limit: Duration, kind: ClipboardKind, cx: &App) -> Option<ClipboardItem> {
    if let Some(private) = cx.try_global::<Private>() {
        return private.0.clone().filter(|_| kind == ClipboardKind::Standard);
    }
    let mut read = cx.read_clipboard_async(kind);
    let known = (&mut read).now_or_never();
    known.or_else(|| cx.foreground_executor().block_with_timeout(limit, read).ok())?.ok()?
}

pub fn read(cx: &App) -> Option<String> {
    item(cx)?.text()
}

/// The text selected last in any program (`Toolkit.getSystemSelection`), which a middle click pastes. Only Linux has it.
pub mod system_selection {
    use super::*;

    pub const EXISTS: bool = cfg!(any(target_os = "linux", target_os = "freebsd"));

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub fn write(text: String, cx: &mut App) {
        if !cx.has_global::<Private>() {
            cx.write_clipboard(ClipboardKind::Primary, ClipboardItem::new_string(text));
        }
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub fn read(cx: &App) -> Option<String> {
        item_within(LONG_TIMEOUT, ClipboardKind::Primary, cx)?.text()
    }

    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    pub fn write(_: String, _: &mut App) {}

    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    pub fn read(_: &App) -> Option<String> {
        None
    }
}

/// What was said of the text by [`write_copied`], if an editor copied it.
pub fn copied(cx: &App) -> Option<Copied> {
    copied_with(&item(cx)?)
}

fn copied_with(item: &ClipboardItem) -> Option<Copied> {
    let [gpui::ClipboardEntry::String(text)] = item.entries() else { return None };
    Copied::from_metadata(text.metadata.as_deref()?)
}

/// `addNewContentToStack` with what joined the newest entry, which it replaces.
pub fn write_joined(newest: Option<&str>, text: String, cx: &mut App) {
    if let Some(newest) = newest {
        let history = cx.default_global::<History>();
        if history.text().is_some_and(|first| first.as_ref() == newest) {
            history.entries.remove(0);
        }
    }
    write(text, cx);
}

/// What was copied, the last first, with what another application has put on the clipboard (`getAllContents`).
pub fn entries(cx: &mut App) -> Vec<Entry> {
    let current = item(cx);
    let history = cx.default_global::<History>();
    if let Some(text) = current.and_then(|item| item.text())
        && history.text().is_none_or(|first| *first != text)
    {
        history.add(ClipboardItem::new_string(text), None, MAX_ITEMS, MAX_MEMORY);
    }
    history.entries.clone()
}

/// `removeContent`: without the last one copied, the one before it goes on the clipboard.
pub fn forget(entry: &Entry, cx: &mut App) {
    let history = cx.default_global::<History>();
    let Some(at) = history.entries.iter().position(|old| old.id == entry.id) else { return };
    history.entries.remove(at);
    if at == 0 {
        let next = history.entries.first().cloned();
        let (item, rich) = next.map_or_else(|| (ClipboardItem::new_string(String::new()), None), |next| (next.item, next.rich));
        put(item, rich, cx);
    }
}

/// `moveContentToStackTop`: copies it again.
pub fn bring_back(entry: &Entry, cx: &mut App) {
    let history = cx.default_global::<History>();
    history.entries.retain(|old| old.id != entry.id);
    history.entries.insert(0, entry.clone());
    put(entry.item.clone(), entry.rich.clone(), cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(history: &History) -> Vec<&str> {
        history.entries.iter().map(|entry| entry.text.as_ref()).collect()
    }

    #[test]
    fn copying_again_moves_the_entry_up() {
        let mut history = History::default();
        for text in 0..120 {
            history.remember(ClipboardItem::new_string(text.to_string()), None);
        }
        history.remember(ClipboardItem::new_string("23".into()), None);
        assert_eq!(history.entries.len(), 100);
        assert_eq!(texts(&history)[..2], ["23", "119"]);
        // Several carets' text isn't the same as one's.
        let copied = Copied { carets: vec![(0, 1), (1, 2)], ..Default::default() };
        history.remember(ClipboardItem::new_string_with_metadata("23".into(), copied.to_metadata()), None);
        assert_eq!(texts(&history)[..3], ["23", "23", "119"]);
    }

    #[test]
    fn the_budget_keeps_the_newest_and_small_entries() {
        let mut history = History::default();
        for text in ["small", &"😀".repeat(501)] {
            history.add(ClipboardItem::new_string(text.into()), None, 10, 1000);
        }
        assert_eq!(texts(&history)[0].encode_utf16().count(), 1002);
        history.add(ClipboardItem::new_string("latest".into()), None, 10, 1000);
        assert_eq!(texts(&history), ["latest", "<purged>", "small"]);
    }
}
