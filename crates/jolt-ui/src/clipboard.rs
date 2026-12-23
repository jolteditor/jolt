// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/CopyPasteManagerWithHistory.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/PasteFromHistoryAction.java
// - platform/platform-impl/src/com/intellij/ide/CopyPasteManagerEx.java
// - platform/platform-impl/src/com/intellij/openapi/editor/actions/ContentChooser.java

//! Text copied in this application, shared across project windows and never persisted.
use gpui::{App, ClipboardItem, Global, SharedString};

#[derive(Default)]
struct History(Vec<SharedString>);
impl Global for History {}

impl History {
    fn remember(&mut self, text: &str) {
        // registry.properties: clipboard.history.max.items and clipboard.history.max.memory
        self.remember_with_limits(text, 100, 10_000_000)
    }
    fn remember_with_limits(&mut self, text: &str, count: usize, limit: usize) {
        if text.is_empty() {
            return;
        }
        self.0.retain(|s| s.as_ref() != text);
        self.0.insert(0, text.to_owned().into());
        self.0.truncate(count);
        // StringSelection uses Java String.length. Keep the newest and small items.
        let mut total: usize = self.0.iter().map(|s| s.encode_utf16().count()).sum();
        for item in self.0.iter_mut().skip(1).rev() {
            if total <= limit {
                break;
            }
            let units = item.encode_utf16().count();
            if units > limit / count / 10 {
                *item = "<purged>".into();
                total = total - units + item.len();
            }
        }
    }
}

pub fn write(text: String, cx: &mut App) {
    put(ClipboardItem::new_string(text), cx);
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
    put(ClipboardItem::new_string_with_metadata(text, copied.to_metadata()), cx);
    if cx.has_global::<Private>() {
        cx.set_global(PrivateRich(rich));
    } else if let Some(rich) = rich {
        add_rich(&rich);
    }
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

/// The clipboard of a test, which leaves the system's alone.
struct Private(Option<ClipboardItem>);
impl Global for Private {}

/// Keeps what is copied from now on inside the application, for tests of it.
pub fn keep_private(text: Option<String>, cx: &mut App) {
    cx.set_global(Private(text.map(ClipboardItem::new_string)));
}

fn put(item: ClipboardItem, cx: &mut App) {
    cx.default_global::<History>().remember(&item.text().unwrap_or_default());
    match cx.has_global::<Private>() {
        true => cx.global_mut::<Private>().0 = Some(item),
        false => cx.write_to_clipboard(item),
    }
}

/// What the clipboard holds.
pub fn item(cx: &App) -> Option<ClipboardItem> {
    cx.try_global::<Private>().map_or_else(|| cx.read_from_clipboard(), |private| private.0.clone())
}

pub fn read(cx: &App) -> Option<String> {
    item(cx)?.text()
}

/// What was said of the text by [`write_copied`], if an editor copied it.
pub fn copied(cx: &App) -> Option<Copied> {
    let item = item(cx)?;
    let [gpui::ClipboardEntry::String(text)] = item.entries() else { return None };
    Copied::from_metadata(text.metadata.as_deref()?)
}

/// `addNewContentToStack` with what joined the newest entry, which it replaces.
pub fn write_joined(newest: Option<&str>, text: String, cx: &mut App) {
    if let Some(newest) = newest {
        let history = &mut cx.default_global::<History>().0;
        if history.first().is_some_and(|first| first.as_ref() == newest) {
            history.remove(0);
        }
    }
    write(text, cx);
}

pub fn entries(cx: &mut App) -> Vec<SharedString> {
    if let Some(value) = read(cx) {
        cx.default_global::<History>().remember(&value);
    }
    cx.default_global::<History>().0.clone()
}

#[test]
fn history_deduplicates_and_bounds_entries() {
    let mut h = History::default();
    for i in 0..120 {
        h.remember(&i.to_string())
    }
    h.remember("23");
    assert_eq!(h.0.len(), 100);
    assert_eq!(h.0[0], "23");
    assert_eq!(h.0[1], "119");
}

use crate::{
    ActiveTheme,
    current_theme::{editor, list},
    dialog::{DialogButton, DialogOptions, DialogResult, DialogWrapper},
    splitter::Splitter,
    uniform_list::{ScrollStrategy, UniformListScrollHandle, uniform_list},
};
use gpui::{Context, FocusHandle, Window, div, prelude::*, size};
use std::collections::BTreeSet;

struct Chooser {
    items: Vec<SharedString>,
    selected: BTreeSet<usize>,
    lead: usize,
    anchor: usize,
    preview: SharedString,
    delay: Option<gpui::Task<()>>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
}

fn normalize(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

impl Chooser {
    fn text(&self) -> String {
        self.selected.iter().map(|&i| normalize(&self.items[i])).collect::<Vec<_>>().join("\n")
    }
    fn select(&mut self, i: usize, extend: bool, toggle: bool, cx: &mut Context<Self>) {
        self.lead = i;
        if !toggle {
            self.selected.clear()
        }
        if extend {
            self.selected.extend(i.min(self.anchor)..=i.max(self.anchor));
        } else {
            self.anchor = i;
            if !self.selected.remove(&i) {
                self.selected.insert(i);
            }
        }
        self.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
        self.delay = Some(cx.spawn(async move |this, cx| {
            // ContentChooser.valueChanged cancels the old alarm and waits 100 ms.
            cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
            this.update(cx, |this, cx| {
                this.preview = this.text().into();
                cx.notify()
            })
            .ok();
        }));
        cx.notify();
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&next) = self.selected.first() else { return };
        for &i in self.selected.iter().rev() {
            let value = self.items.remove(i);
            let history = &mut cx.default_global::<History>().0;
            if let Some(at) = history.iter().position(|v| *v == value) {
                history.remove(at);
                if at == 0 {
                    let replacement = history.first().map(|s| s.to_string()).unwrap_or_default();
                    if cx.read_from_clipboard().and_then(|c| c.text()).as_deref() == Some(value.as_ref()) {
                        cx.write_to_clipboard(ClipboardItem::new_string(replacement));
                    }
                }
            }
        }
        if self.items.is_empty() {
            DialogWrapper::close_window(DialogResult::Cancel, window, cx)
        } else {
            self.select(next.min(self.items.len() - 1), false, false, cx)
        }
    }

    fn key(&mut self, event: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let last = self.items.len() - 1;
        let i = match key.key.as_str() {
            "up" => self.lead.saturating_sub(1),
            "down" => (self.lead + 1).min(last),
            "home" => 0,
            "end" => last,
            "delete" | "backspace" => return self.delete(window, cx),
            _ => {
                let Ok(n) = key.key.parse::<usize>() else { return };
                let i = if n == 0 { 9 } else { n - 1 };
                if i <= last {
                    self.select(i, false, false, cx);
                    // Defer OK until the digit event is consumed.
                    window.defer(cx, |window, cx| DialogWrapper::close_window(DialogResult::Button(2), window, cx));
                }
                cx.stop_propagation();
                return;
            }
        };
        self.select(i, key.modifiers.shift, false, cx);
        cx.stop_propagation();
    }
}

impl Render for Chooser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        // ContentChooser.componentResized uses the list width in character cells plus ten.
        let cell = crate::text_metrics::java_string_width("i", &t.editor_font(), t.editor_font_size, window);
        let limit = (window.viewport_size().width / cell).floor() as usize + 10;
        let items = self.items.clone();
        let selected = self.selected.clone();
        let owner = cx.weak_entity();
        let rows = uniform_list("history", items.len(), move |range, _, cx| {
            let t = cx.theme();
            let digits = items.len().to_string().len();
            range
                .map(|i| {
                    let owner = owner.clone();
                    let short = normalize(&items[i].chars().take(limit).collect::<String>()).replace('\n', "⏎");
                    div()
                        .id(("clip", i))
                        .w_full()
                        .flex()
                        .items_center()
                        .h(list::row_height(t))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .when(selected.contains(&i), |d| d.bg(t.color_or("List.selectionBackground", 0x2E436E)))
                        .child(crate::icon(crate::icons::file_types::TEXT))
                        .child(div().text_color(crate::current_theme::window::info_foreground(t)).child(format!("{:<digits$}  ", i + 1)))
                        .child(short)
                        .on_mouse_down(gpui::MouseButton::Left, move |e, window, cx| {
                            owner.update(cx, |this, cx| this.select(i, e.modifiers.shift, e.modifiers.platform, cx)).ok();
                            if e.click_count == 2 {
                                DialogWrapper::close_window(DialogResult::Button(2), window, cx)
                            }
                            cx.stop_propagation();
                        })
                })
                .collect()
        })
        .track_scroll(&self.scroll)
        .size_full();
        let toolbar = div().flex().flex_none().child(
            crate::ActionButton::new("delete-clip", crate::icons::general::REMOVE)
                .disabled(self.selected.is_empty())
                .on_click(cx.listener(|this, _, window, cx| this.delete(window, cx))),
        );
        let rows = div().size_full().flex().flex_col().child(toolbar).child(div().flex_1().min_h_0().child(rows));
        let pane = div().id("clip-preview").size_full().overflow_scroll().whitespace_nowrap().child(self.preview.clone());
        let t = cx.theme();
        div()
            .size_full()
            .bg(editor::background(t))
            .text_color(editor::foreground(t))
            .font(t.editor_font())
            .text_size(t.editor_font_size)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .child(Splitter::new("clipboard-history", true, 0.3, rows, pane))
    }
}

pub fn choose(window: &mut Window, cx: &mut App) {
    let items = entries(cx);
    let Some(first) = items.first() else { return };
    let preview = normalize(first).into();
    let chooser = cx.new(|cx| Chooser {
        items,
        selected: BTreeSet::from([0]),
        lead: 0,
        anchor: 0,
        preview,
        delay: None,
        scroll: UniformListScrollHandle::new(),
        focus: cx.focus_handle(),
    });
    let parent = window.window_handle();
    let options = DialogOptions {
        title: "Choose Content to Paste".into(),
        content: chooser.clone().into(),
        content_size: size(500., 500.),
        content_min_size: None,
        buttons: vec![DialogButton::new("Cancel"), DialogButton::new("Paste as Plain Text"), DialogButton::default("Paste")],
        focus: Some(chooser.read(cx).focus.clone()),
        help: true,
        content_border: true,
        south_additional: None,
        do_not_ask: None,
        left_buttons: vec![],
        pack: None,
        error: None,
        before_close: None,
    };
    DialogWrapper::open(
        options,
        window,
        move |result, cx| {
            let id = match result {
                DialogResult::Button(1) => "EditorPasteSimple",
                DialogResult::Button(2) => "$Paste",
                _ => return,
            };
            let view = chooser.read(cx);
            if view.selected.is_empty() {
                return;
            }
            let value = if view.selected.len() == 1 { view.items[*view.selected.first().unwrap()].to_string() } else { view.text() };
            write(value, cx);
            cx.update_window(parent, |_, window, cx| window.dispatch_action(Box::new(crate::PerformAction { id: id.into() }), cx)).ok();
        },
        cx,
    )
}

#[test]
fn clipboard_budget_keeps_newest_and_small_items() {
    let mut h = History::default();
    h.remember("small");
    h.remember_with_limits(&"😀".repeat(501), 10, 1000);
    assert_eq!(h.0[0].encode_utf16().count(), 1002);
    h.remember_with_limits("latest", 10, 1000);
    assert_eq!(h.0[1], "<purged>");
    assert_eq!(h.0[2], "small");
    assert_eq!(normalize("a\r\nb\rc"), "a\nb\nc");
}
