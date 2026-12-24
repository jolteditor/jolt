// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/preview/IntentionPreviewDiffResult.kt
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/preview/IntentionPreviewPopupUpdateProcessor.kt
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/preview/IntentionPreviewComponent.kt
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/preview/IntentionPreviewEditorsPanel.kt
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/preview/IntentionPreviewLoadingDecorator.kt
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/preview/PreviewHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/preview/LookupPreviewHandler.java

//! What an action of the context actions list, or a command in the list of suggestions, would change, beside the list.

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AppContext as _, Bounds, Context, Entity, Pixels, SharedString, Task, Window, div, point};
use gpui::{IntoElement, ParentElement as _, Render, Styled as _, px, size};
use jolt_diff::{ComparisonPolicy, DiffFragment, LineFragment, Utf16Text, compare_lines, compare_words};
use jolt_editor::markup::{RangeHighlighter, TargetArea};
use jolt_editor::{CommandPreview, Document, Editor, Excerpt};
use jolt_ui::popup_window::{self, PopupHost};
use jolt_ui::spinning_icon::SpinningIcon;
use jolt_ui::wrapped_text::{self, Run, WrappedText};
use jolt_ui::{ActiveTheme as _, current_theme};

/// `IntentionPreviewPopupUpdateProcessor.MAX_HEIGHT` (of each place shown) and `MIN_WIDTH`.
const MAX_HEIGHT: f32 = 300.;
const MIN_WIDTH: f32 = 300.;
/// `setBorder(JBUI.Borders.empty(0, 10))` of the editors, and what `recalculationEnds` adds below.
const EDITOR_INSET: f32 = 10.;
const BELOW_TEXT: f32 = 6.;
/// `IntentionPreviewComponent.BORDER`: above and below, left and right.
const MESSAGE_BORDER: (f32, f32) = (6., 10.);
/// `IntentionPreviewLoadingDecorator`'s delay, its gaps and `AsyncProcessIcon`'s size.
const LOADING_DELAY: Duration = Duration::from_millis(500);
const LOADING_GAP: f32 = 2.;
const LOADING_ICON: f32 = 16.;
/// `HighlighterLayer.ERROR + 1`.
const LAYER: i32 = 5001;

/// `CodeInsightBundle`'s texts.
const NO_PREVIEW: &str = "Some actions have no preview";
const LOADING: &str = "Loading\u{2026}";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Updated,
    Added,
    Deleted,
}

impl Change {
    fn key(self) -> &'static str {
        match self {
            Self::Updated => "DIFF_MODIFIED",
            Self::Added => "DIFF_INSERTED",
            Self::Deleted => "DIFF_DELETED",
        }
    }
}

/// `DiffInfo`: lines to show, where they start in the file, and the characters to mark.
#[derive(Clone, Debug, PartialEq)]
struct Place {
    text: String,
    first_line: Option<usize>,
    length: usize,
    marks: Vec<(Change, Range<usize>)>,
}

/// `IntentionPreviewDiffResult.create`: where `updated` differs from `original`.
fn places(original: &str, updated: &str) -> Vec<Place> {
    let (old, new) = (Utf16Text::new(original), Utf16Text::new(updated));
    let lines = |policy| compare_lines(&old.units, &new.units, policy).unwrap_or_default();
    let mut fragments = lines(ComparisonPolicy::TrimWhitespaces);
    if fragments.is_empty() {
        fragments = lines(ComparisonPolicy::Default);
    }
    squash(&fragments).into_iter().filter_map(|fragment| place(original, updated, &fragment)).collect()
}

/// The lines changed on each side.
type ChangedLines = [Range<usize>; 2];

/// `squash`: changes with one line between them are one.
fn squash(fragments: &[LineFragment]) -> Vec<ChangedLines> {
    let mut result: Vec<ChangedLines> = Vec::new();
    for next in fragments {
        match result.last_mut() {
            Some([old, new]) if next.start_line1 == old.end + 1 && next.start_line2 == new.end + 1 => {
                (old.end, new.end) = (next.end_line1, next.end_line2);
            }
            _ => result.push([next.start_line1..next.end_line1, next.start_line2..next.end_line2]),
        }
    }
    result
}

fn place(original: &str, updated: &str, [old, new]: &ChangedLines) -> Option<Place> {
    let old_text = lines_text(original, old);
    let new_text = lines_text(updated, new);
    let first_line = Some(old.start);
    let all = |text: &str| 0..text.chars().count();
    if new_text.trim().is_empty() {
        if old_text.trim().is_empty() {
            return None;
        }
        let marks = vec![(Change::Deleted, all(&old_text))];
        return Some(Place { text: old_text, first_line, length: old.len(), marks });
    }
    let mut marks = Vec::new();
    if old.len() == 1 && new.len() == 1 || old_text.contains(&new_text) {
        let (old_units, new_units) = (Utf16Text::new(&old_text), Utf16Text::new(&new_text));
        let compare = |policy| compare_words(&old_units.units, &new_units.units, policy).unwrap_or_default();
        let mut words = compare(ComparisonPolicy::IgnoreWhitespaces);
        if words.is_empty() {
            words = compare(ComparisonPolicy::Default);
        }
        let in_old = |word: &DiffFragment| old_units.char_offset(word.start_offset1)..old_units.char_offset(word.end_offset1);
        let in_new = |word: &DiffFragment| new_units.char_offset(word.start_offset2)..new_units.char_offset(word.end_offset2);
        let deleted = |word: &DiffFragment| word.start_offset2 == word.end_offset2;
        if words.iter().all(deleted) {
            let marks = words.iter().map(|word| (Change::Deleted, in_old(word))).collect();
            return Some(Place { text: old_text, first_line, length: old.len(), marks });
        }
        marks = match (words.first(), words.last()) {
            (Some(first), Some(last)) if words.iter().any(deleted) => vec![(Change::Updated, in_new(first).start..in_new(last).end)],
            _ => {
                let change = |word: &DiffFragment| if word.start_offset1 == word.end_offset1 { Change::Added } else { Change::Updated };
                words.iter().map(|word| (change(word), in_new(word))).collect()
            }
        };
    }
    Some(Place { text: new_text, first_line, length: new.len(), marks })
}

/// The text of some lines, without empty ones around it or the indent they share.
fn lines_text(text: &str, lines: &Range<usize>) -> String {
    let start = |line: usize| match line {
        0 => 0,
        line => text.match_indices('\n').nth(line - 1).map_or(text.len(), |(at, _)| at + 1),
    };
    trim_indent(text[start(lines.start)..start(lines.end)].trim_matches('\n'))
}

/// Kotlin's `trimIndent`.
fn trim_indent(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let blank = |line: &str| line.trim().is_empty();
    let indent = |line: &&str| line.chars().take_while(|c| c.is_whitespace()).count();
    let common = lines.iter().filter(|line| !blank(line)).map(indent).min().unwrap_or(0);
    let last = lines.len() - 1;
    let kept = lines.iter().enumerate().filter(|(index, line)| !((*index == 0 || *index == last) && blank(line)));
    let cut = kept.map(|(_, line)| line.char_indices().nth(common).map_or("", |(at, _)| &line[at..]));
    cut.collect::<Vec<_>>().join("\n")
}

/// `shorten`: no more than `most` lines, then a row of dots.
fn shorten(places: Vec<Place>, most: usize) -> Vec<Place> {
    let dots = || Place { text: "...".into(), first_line: None, length: 1, marks: Vec::new() };
    let mut length = 0;
    for (index, place) in places.iter().enumerate() {
        let next = length + place.length;
        if next < most {
            length = next;
            continue;
        }
        if next == most && index + 1 == places.len() {
            return places;
        }
        let mut shown = places[..=index].to_vec();
        if next > most {
            shown[index] = cut_lines(place, most - length);
        }
        shown.push(dots());
        return shown;
    }
    places
}

/// `DiffInfo.cutLines`, which leaves the line numbers' room as it was.
fn cut_lines(place: &Place, length: usize) -> Place {
    let text = place.text.split('\n').take(length).collect::<Vec<_>>().join("\n");
    let end = text.chars().count();
    let marks = place.marks.iter().filter(|(_, range)| range.start < end);
    let marks = marks.map(|(change, range)| (*change, range.start..range.end.min(end))).collect();
    Place { text, length, marks, ..place.clone() }
}

/// What the preview shows (`IntentionPreviewInfo`).
enum Contents {
    Message(SharedString),
    Places(Rc<Vec<(Arc<Document>, Excerpt, Vec<RangeHighlighter>)>>),
}

/// What is known of an action's preview.
#[derive(Clone)]
enum Known {
    /// Nothing to show.
    None,
    Text(SharedString),
    Places(Rc<Vec<Place>>),
}

/// `createHtmlPanel`: the width of a message's text.
fn message_width(cx: &App) -> f32 {
    (MIN_WIDTH * f32::from(cx.theme().ui_font_size).min(24.) / 12.).floor()
}

fn message_run(text: &SharedString, cx: &App) -> Run {
    let theme = cx.theme();
    Run::new(text.clone(), jolt_ui::fonts::ui_font(&theme.ui_font_family), theme.color_or("Label.foreground", 0xD1D3D9))
}

struct PreviewView {
    contents: Contents,
    /// The editors with their heights, made once the window is there.
    editors: Vec<(Entity<Editor>, f32)>,
    /// The next one is taking a while.
    loading: bool,
    spinner: Entity<SpinningIcon>,
}

impl PreviewView {
    fn show(&mut self, contents: Contents, cx: &mut Context<Self>) {
        self.contents = contents;
        self.editors.clear();
        self.loading = false;
        cx.notify();
    }

    /// The size of its contents, at most `widest` wide.
    fn size(contents: &Contents, widest: f32, cx: &App) -> gpui::Size<f32> {
        match contents {
            Contents::Message(text) => {
                let width = message_width(cx);
                let lines = wrapped_text::layout(&[message_run(text, cx)], width, cx.theme().ui_font_size, true, cx, cx);
                size(width + 2. * MESSAGE_BORDER.1, wrapped_text::height(&lines) + 2. * MESSAGE_BORDER.0)
            }
            Contents::Places(places) => {
                let widths = places.iter().map(|(document, excerpt, _)| excerpt.width(document, cx) + 2. * EDITOR_INSET);
                let width = widths.fold(MIN_WIDTH, f32::max).min(widest);
                let heights = places.iter().map(|(document, excerpt, _)| editor_height(document, excerpt, width, cx));
                // A line between each two.
                size(width, heights.sum::<f32>() + places.len().saturating_sub(1) as f32)
            }
        }
    }
}

fn editor_height(document: &Document, excerpt: &Excerpt, width: f32, cx: &App) -> f32 {
    (excerpt.height(document, width - 2. * EDITOR_INSET, cx) + BELOW_TEXT).min(MAX_HEIGHT)
}

impl Render for PreviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let border = popup_window::default_content_border(cx);
        let content = match &self.contents {
            Contents::Message(text) => {
                let theme = cx.theme();
                let text = WrappedText::new(vec![message_run(text, cx)], message_width(cx), theme.ui_font_size).break_words();
                let label = div().absolute().left(px(MESSAGE_BORDER.1)).top(px(MESSAGE_BORDER.0)).child(text);
                div().relative().size_full().bg(theme.color_or("Popup.background", 0x26282C)).child(label)
            }
            Contents::Places(places) => {
                if self.editors.is_empty() {
                    let width = f32::from(window.viewport_size().width) - 2. * popup_window::border_inset(border);
                    for (document, excerpt, marks) in places.iter() {
                        let height = editor_height(document, excerpt, width, cx);
                        let (document, excerpt, marks) = (document.clone(), *excerpt, marks.clone());
                        self.editors.push((cx.new(|cx| excerpt.editor(document, marks, window, cx)), height));
                    }
                }
                let theme = cx.theme();
                // `createSeparatorLine`.
                let line = theme
                    .scheme_color("METHOD_SEPARATORS_COLOR")
                    .unwrap_or_else(|| theme.color_or("Group.separatorColor", if theme.is_dark() { 0x515151 } else { 0xCDCDCD }));
                let mut column = div().flex().flex_col().size_full().bg(current_theme::editor::background(theme));
                for (index, (editor, height)) in self.editors.iter().enumerate() {
                    if index > 0 {
                        column = column.child(div().flex_none().w_full().h(px(1.)).bg(line));
                    }
                    column = column.child(div().flex_none().w_full().h(px(*height)).px(px(EDITOR_INSET)).child(editor.clone()));
                }
                column
            }
        };
        let background = current_theme::editor::background(cx.theme());
        let veil = self.loading.then(|| {
            let icon = div()
                .flex_none()
                .h_full()
                .p(px(LOADING_GAP))
                .bg(background)
                .child(div().size(px(LOADING_ICON)).child(self.spinner.clone()));
            div().absolute().size_full().flex().child(div().flex_1().bg(background.opacity(0.6))).child(icon)
        });
        popup_window::bordered(border, div().relative().size_full().overflow_hidden().child(content).children(veil))
    }
}

/// What is selected in a list.
pub(crate) struct Previewed {
    /// What tells it from the others.
    pub key: SharedString,
    pub preview: Option<CommandPreview>,
}

/// Tells what is selected in a list, and where on the screen the list is.
pub(crate) type PreviewedList = Rc<dyn Fn(&App) -> (Option<Previewed>, Option<Bounds<Pixels>>)>;

/// `IntentionPreviewPopupUpdateProcessor` with its `PreviewHandler`: the preview of one list.
pub(crate) struct IntentionPreview {
    path: PathBuf,
    list: PreviewedList,
    /// Whether to show previews at all.
    shown: bool,
    /// Asked for by its key: an action without a preview then says so.
    just_activated: bool,
    /// The previews known, by action; none where there is nothing to show.
    known: HashMap<SharedString, Known>,
    view: Option<Entity<PreviewView>>,
    host: Option<PopupHost>,
    asked: Option<(SharedString, Task<()>)>,
}

impl IntentionPreview {
    pub fn new(path: PathBuf, list: PreviewedList, cx: &mut Context<Self>) -> Self {
        let mut preview = Self {
            path,
            list,
            shown: jolt_settings::shows_intention_preview(cx),
            just_activated: false,
            known: HashMap::new(),
            view: None,
            host: None,
            asked: None,
        };
        preview.update(cx);
        preview
    }

    /// `maybeShowPreview`: the key turns previews on or off, also for other lists.
    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        let shows = !(self.shown && self.host.is_some());
        jolt_settings::set_shows_intention_preview(shows, cx);
        if shows {
            self.shown = true;
            self.just_activated = true;
            self.update(cx);
        } else {
            self.close(cx);
        }
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.shown = false;
        self.asked = None;
        self.view = None;
        self.hide(cx);
    }

    fn hide(&mut self, cx: &mut Context<Self>) {
        if let Some(host) = self.host.take() {
            host.close(cx);
        }
    }

    /// `updatePopup`: shows the preview of the selected action.
    pub fn update(&mut self, cx: &mut Context<Self>) {
        let Some(Previewed { key, preview }) = (self.list)(cx).0.filter(|_| self.shown) else { return };
        if self.asked.as_ref().is_some_and(|(asked, _)| *asked == key) {
            return;
        }
        self.asked = None;
        let known = match &preview {
            Some(CommandPreview::Text(text)) => Some(Known::Text(text.clone())),
            _ => self.known.get(&key).cloned(),
        };
        if let Some(known) = known {
            return self.select(known, cx);
        }
        match &self.view {
            None => {
                self.open_view(cx);
                self.place(&Contents::Message(LOADING.into()), cx);
            }
            Some(view) => {
                // `updatePopup` begins the wait again.
                view.update(cx, |view, cx| {
                    view.loading = false;
                    cx.notify();
                });
            }
        }
        let changed = match preview {
            Some(CommandPreview::Changed { of, changed, unchanged }) => Some((of, changed(cx), unchanged)),
            _ => None,
        };
        let asked = key.clone();
        let task = cx.spawn(async move |this, cx| {
            let slow = this.update(cx, |_, cx| {
                cx.spawn(async move |this: gpui::WeakEntity<Self>, cx| {
                    cx.background_executor().timer(LOADING_DELAY).await;
                    this.update(cx, |this, cx| {
                        if let Some(view) = &this.view {
                            view.update(cx, |view, cx| {
                                view.loading = true;
                                cx.notify();
                            });
                        }
                    })
                    .ok();
                })
            });
            let (mut found, mut otherwise) = (Vec::new(), None);
            if let Some((document, changed, unchanged)) = changed {
                otherwise = unchanged;
                if let Some(changed) = changed.await {
                    found = cx.background_spawn(async move { places(&document.contents(), &changed) }).await;
                }
            }
            drop(slow);
            this.update(cx, |this, cx| {
                let found = match otherwise {
                    _ if !found.is_empty() => Known::Places(Rc::new(found)),
                    Some(text) => Known::Text(text),
                    None => Known::None,
                };
                this.asked = None;
                this.known.insert(key, found.clone());
                this.select(found, cx);
            })
            .ok();
        });
        self.asked = Some((asked, task));
    }

    fn open_view(&mut self, cx: &mut Context<Self>) -> Entity<PreviewView> {
        let spinner = cx.new(|_| SpinningIcon::default());
        let view = cx.new(|_| PreviewView { contents: Contents::Message(LOADING.into()), editors: Vec::new(), loading: false, spinner });
        self.view = Some(view.clone());
        view
    }

    /// `select`: shows a preview; without one, nothing, unless the key asked for it.
    fn select(&mut self, found: Known, cx: &mut Context<Self>) {
        let contents = match found {
            Known::Places(places) => self.contents(&places, cx),
            Known::Text(text) => Contents::Message(text),
            Known::None if self.just_activated => Contents::Message(NO_PREVIEW.into()),
            Known::None => {
                if let Some(view) = &self.view {
                    view.update(cx, |view, _| view.loading = false);
                }
                return self.hide(cx);
            }
        };
        self.just_activated = false;
        let view = self.view.clone().unwrap_or_else(|| self.open_view(cx));
        self.place(&contents, cx);
        view.update(cx, |view, cx| view.show(contents, cx));
    }

    fn contents(&self, places: &[Place], cx: &App) -> Contents {
        let line_height = Excerpt::line_height(cx).max(1.);
        let most = self.anchor(cx).map_or(usize::MAX, |(list, screen)| {
            ((f32::from(screen.size.height - list.top()) / line_height) as usize).saturating_sub(1).max(2)
        });
        let places = shorten(places.to_vec(), most);
        let largest_number = places.iter().filter_map(|place| Some(place.first_line? + place.length)).max().unwrap_or(0);
        let shown = places.into_iter().map(|place| {
            let mut document = Document::from_text(&place.text);
            if place.first_line.is_some() {
                document.set_language(&self.path);
            }
            let marks = place.marks.into_iter().map(|(change, range)| {
                let mut mark = RangeHighlighter::new(TargetArea::Exact { start: range.start, end: range.end }, LAYER);
                mark.background =
                    cx.theme().scheme_attributes(change.key()).and_then(|attributes| attributes.background).map(jolt_ui::hsla);
                mark
            });
            (Arc::new(document), Excerpt { first_line: place.first_line, largest_number }, marks.collect())
        });
        Contents::Places(Rc::new(shown.collect()))
    }

    /// Where the list and its screen are.
    fn anchor(&self, cx: &App) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        let list = (self.list)(cx).1?;
        let displays = cx.displays();
        let display = displays.iter().find(|display| display.bounds().contains(&list.origin));
        // Without a screen (it is asleep), any place will do.
        let everywhere = Bounds::new(point(px(0.), px(0.)), size(px(f32::MAX), px(f32::MAX)));
        Some((list, display.map_or(everywhere, |display| display.visible_bounds())))
    }

    /// `adjustPosition`: puts the window beside the list, in the size for `contents`.
    fn place(&mut self, contents: &Contents, cx: &mut Context<Self>) {
        let Some((list, screen)) = self.anchor(cx) else { return };
        let gap = popup_window::beside(list, size(px(MIN_WIDTH), px(1.)), screen);
        // `renderPreview`: up to the screen's edge, or to the list when at its left.
        let widest = if gap.left() < list.left() { gap.right() - screen.left() } else { screen.right() - gap.left() };
        let border = 2. * popup_window::border_inset(popup_window::default_content_border(cx));
        let wanted = PreviewView::size(contents, f32::from(widest) - border, cx).map(|side| px(side + border));
        if wanted.width > screen.size.width || wanted.height > screen.size.height {
            return self.hide(cx);
        }
        let bounds = popup_window::beside(list, wanted, screen);
        match (&self.host, &self.view) {
            (Some(host), _) => host.place(bounds, cx),
            (None, Some(view)) => self.host = Some(PopupHost::open(view.clone(), bounds, cx)),
            (None, None) => {}
        }
    }
}

/// `intention.preview.adv.toggle.text`.
pub(crate) fn advertisement(cx: &App) -> SharedString {
    let shortcut = jolt_ui::popup_menu::ActionShortcuts::text("QuickJavaDoc", cx).unwrap_or_default();
    format!("Press {shortcut} to toggle preview").into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(original: &str, updated: &str) -> Vec<(String, usize, usize, Vec<(Change, Range<usize>)>)> {
        let places = places(original, updated).into_iter();
        places.map(|place| (place.text, place.first_line.unwrap(), place.length, place.marks)).collect()
    }

    const TEXT: &str = "fn a() -> u32 {\n    1\n}\nfn b() -> u32 {\n    2\n}\nfn c() {}\n";

    #[test]
    fn a_word_is_marked_in_its_line() {
        let found = shown(TEXT, &TEXT.replace("b() -> u32", "b() -> u64"));
        assert_eq!(found, [("fn b() -> u64 {".into(), 3, 1, vec![(Change::Updated, 10..13)])]);
        let found = shown(TEXT, &TEXT.replace("c()", "c(x: u8)"));
        assert_eq!(found, [("fn c(x: u8) {}".into(), 6, 1, vec![(Change::Added, 5..10)])]);
    }

    #[test]
    fn what_goes_shows_as_it_was() {
        let found = shown(TEXT, &TEXT.replace("b() -> u32", "b()"));
        assert_eq!(found, [("fn b() -> u32 {".into(), 3, 1, vec![(Change::Deleted, 7..13)])]);
        let found = shown(TEXT, &TEXT.replace("fn b() -> u32 {\n    2\n}\n", ""));
        assert_eq!(found, [("fn b() -> u32 {\n    2\n}".into(), 3, 3, vec![(Change::Deleted, 0..23)])]);
    }

    #[test]
    fn new_lines_lose_their_indent() {
        let found = shown(TEXT, &TEXT.replace("    1\n", "    1;\n        3\n"));
        assert_eq!(found, [("1;\n    3".into(), 1, 2, vec![])]);
        assert_eq!(trim_indent("\n  a\n\n    b\n "), "a\n\n  b");
    }

    #[test]
    fn near_changes_are_one_place() {
        let near = TEXT.replace("a()", "x()").replace("}\nfn b()", "};\nfn b()");
        assert_eq!(shown(TEXT, &near), [("fn x() -> u32 {\n    1\n};".into(), 0, 3, vec![])]);
        assert_eq!(shown(TEXT, &TEXT.replace("a()", "x()").replace("c()", "y()")).len(), 2);
        assert_eq!(shown(TEXT, TEXT), []);
    }

    #[test]
    fn too_many_lines_end_in_dots() {
        let place = |length: usize| Place {
            text: vec!["ab"; length].join("\n"),
            first_line: Some(1),
            length,
            marks: vec![(Change::Deleted, 1..8)],
        };
        let lengths = |places: Vec<Place>| places.iter().map(|place| (place.length, place.first_line)).collect::<Vec<_>>();
        assert_eq!(lengths(shorten(vec![place(3), place(2)], 5)), [(3, Some(1)), (2, Some(1))]);
        assert_eq!(lengths(shorten(vec![place(3), place(2), place(1)], 5)), [(3, Some(1)), (2, Some(1)), (1, None)]);
        let cut = shorten(vec![place(3), place(4)], 5);
        assert_eq!(cut[1], Place { text: "ab\nab".into(), first_line: Some(1), length: 2, marks: vec![(Change::Deleted, 1..5)] });
        assert_eq!(lengths(cut), [(3, Some(1)), (2, Some(1)), (1, None)]);
    }
}
