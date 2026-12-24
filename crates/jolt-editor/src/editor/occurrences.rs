// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/highlighting/BackgroundHighlighter.kt
// - platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/IdentifierHighlighterUpdater.kt
// - platform/lsp-impl/src/impl/features/highlighting/LspDocumentHighlightCache.kt
// - platform/lang-impl/src/com/intellij/codeInsight/daemon/impl/actions/GotoElementUnderCaretUsageBase.java
// - platform/lang-impl/src/com/intellij/codeInsight/highlighting/HighlightUsagesHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/highlighting/HighlightUsagesHandlerBase.java
// - platform/lang-impl/src/com/intellij/codeInsight/highlighting/HighlightManagerImpl.java
// - platform/lang-impl/src/com/intellij/codeInsight/highlighting/EscapeHandler.java
// - platform/lang-impl/src/com/intellij/find/impl/FindManagerImpl.java (highlightNextHighlighter)

//! The usages of what the caret is at, and the other occurrences of the selected text, highlighted as the caret moves, and
//! those that Highlight Usages in File keeps highlighted.

use std::ops::Range;

use super::*;
use crate::settings::CodeEditingSettings;

/// `editor.highlight.selected.text.max.occurrences.threshold`: with more, none are highlighted.
const MOST_OCCURRENCES: usize = 50;
/// `HighlighterLayer.ELEMENT_UNDER_CARET`.
const LAYER: i32 = 5500;

/// `HighlightManagerImpl.OCCURRENCE_LAYER`: below the selection.
const OCCURRENCE_LAYER: i32 = 5999;

/// Where something is used in the text, and whether it is written there.
pub type Occurrence = (Range<usize>, bool);

/// Knows where things are used in the file.
pub trait OccurrenceProvider {
    /// Where the thing at an offset is used, if there is anyone to ask.
    fn occurrences(&self, offset: usize, cx: &mut App) -> Option<gpui::Task<Vec<Occurrence>>>;
}

/// What the occurrences are for: the text, and what is selected in it or the caret.
struct Place {
    text: ropey::Rope,
    selection: Range<usize>,
    /// Nothing is looked for: a snippet is filled in, there are several carets or the find bar is open.
    busy: bool,
    /// Whether usages are wanted (`CodeEditingSettings::usages_at_caret`).
    usages: bool,
}

#[derive(Default)]
pub(super) struct Occurrences {
    provider: Option<Rc<dyn OccurrenceProvider>>,
    place: Option<Place>,
    /// The usages of what the caret is at, and the text they are known for: until the next answer they are the last text's.
    used_in: Option<ropey::Rope>,
    used: Vec<Occurrence>,
    /// The selected text that `same` has the other occurrences of.
    selected: String,
    same: Vec<Range<usize>>,
    request: Option<gpui::Task<()>>,
    /// What Highlight Usages in File highlighted, until Escape (`HighlightManagerImpl.getHighlighters`).
    kept: Vec<Occurrence>,
    /// Find Next and Previous found no more of `kept`: the next goes on from the other end (`HIGHLIGHTER_WAS_NOT_FOUND_KEY`).
    no_more: bool,
    /// Ranges in the colors of these attributes, until something is done (`HIDE_BY_ANY_KEY`).
    marked: Vec<(Range<usize>, &'static str)>,
}

impl Occurrences {
    fn all(&self) -> impl Iterator<Item = (&Range<usize>, bool)> {
        self.used.iter().map(|(range, written)| (range, *written)).chain(self.same.iter().map(|range| (range, false)))
    }

    fn kept(&self) -> impl Iterator<Item = (&Range<usize>, bool)> {
        self.kept.iter().map(|(range, written)| (range, *written))
    }

    /// The highlighters follow the text.
    pub(super) fn follow(&mut self, change: &crate::DocumentChange) {
        let moved = |range: &mut Range<usize>| {
            let to = crate::apply_change(range.clone(), change).filter(|range| !range.is_empty());
            to.map(|to| *range = to).is_some()
        };
        self.used.retain_mut(|(range, _)| moved(range));
        self.same.retain_mut(moved);
        self.kept.retain_mut(|(range, _)| moved(range));
        self.marked.clear();
    }
}

fn attributes_key(written: bool) -> &'static str {
    if written { "WRITE_IDENTIFIER_UNDER_CARET_ATTRIBUTES" } else { "IDENTIFIER_UNDER_CARET_ATTRIBUTES" }
}

/// `InplaceRefactoring.variableHighlights`, and what `HighlightUsagesHandlerBase.performHighlighting` takes.
fn renamed_key(typed_in: bool) -> &'static str {
    if typed_in { "WRITE_SEARCH_RESULT_ATTRIBUTES" } else { "SEARCH_RESULT_ATTRIBUTES" }
}

impl Editor {
    pub fn set_occurrence_provider(&mut self, provider: Option<Rc<dyn OccurrenceProvider>>) {
        self.occurrences.provider = provider;
        self.occurrences.place = None;
    }

    /// Asks again though nothing changed here: the provider may know more now.
    pub fn refresh_occurrences(&mut self, cx: &mut Context<Self>) {
        if self.occurrences.used.is_empty() && self.occurrences.request.as_ref().is_none_or(|request| request.is_ready()) {
            self.occurrences.place = None;
            cx.notify();
        }
    }

    /// Looks for the occurrences again once the caret, the selection or the text has changed.
    pub(super) fn watch_occurrences(&mut self, cx: &mut Context<Self>) {
        if self.embedded.is_some() || self.one_line {
            return;
        }
        let (start, end) = self.selected_chars();
        let off = !EditorSettings::get(cx).highlight_occurrences;
        let busy = off || self.fills_in() || !self.secondary.is_empty() || self.search.is_some();
        // With the option off the selection plays no part.
        let selection = if off { self.caret_offset()..self.caret_offset() } else { start..end };
        let usages = CodeEditingSettings::get(cx).usages_at_caret;
        let same_text = |place: &Place| place.text.is_instance(self.document.rope());
        let before = self.occurrences.place.as_ref();
        if before.is_some_and(|place| same_text(place) && place.selection == selection && (place.busy, place.usages) == (busy, usages)) {
            return;
        }
        let kept_text = before.is_some_and(same_text);
        self.occurrences.place = Some(Place { text: self.document.rope().clone(), selection: selection.clone(), busy, usages });
        if !selection.is_empty() {
            self.set_occurrences(|found| std::mem::take(&mut found.used).len(), cx);
            return self.find_selected(selection, busy, kept_text, cx);
        }
        self.occurrences.selected.clear();
        self.set_occurrences(|found| std::mem::take(&mut found.same).len(), cx);
        let start = selection.start;
        // `isCaretInVirtualSpace`.
        if self.caret.column > self.document.line_len(self.caret.line) {
            self.occurrences.request = None;
            return self.set_occurrences(|found| std::mem::take(&mut found.used).len(), cx);
        }
        // What is known of the text as it is holds for every place in it.
        let known = self.occurrences.used_in.as_ref().is_some_and(|text| text.is_instance(self.document.rope()));
        if known && usages && self.occurrences.used.iter().any(|(range, _)| range.contains(&start)) {
            self.occurrences.request = None;
            return;
        }
        if !usages || self.occurrences.provider.is_none() && !self.has_tags() {
            self.occurrences.request = None;
            return self.set_occurrences(|found| std::mem::take(&mut found.used).len(), cx);
        }
        let text = self.document.rope().clone();
        self.occurrences.request = Some(cx.spawn(async move |this, cx| {
            // What is asked hears of the text's last change first.
            let Ok(asked) = this.update(cx, |this, cx| this.ask_for_occurrences(start, cx)) else { return };
            let found = match asked {
                Some(asked) => asked.await,
                None => Vec::new(),
            };
            this.update(cx, |this, cx| {
                // The text has changed since, and is about to be asked about.
                if !text.is_instance(this.document.rope()) {
                    return;
                }
                this.occurrences.used_in = Some(text);
                this.set_occurrences(
                    |occurrences| {
                        let changed = occurrences.used != found;
                        occurrences.used = found;
                        changed.into()
                    },
                    cx,
                )
            })
            .ok();
        }));
    }

    fn has_tags(&self) -> bool {
        self.document.syntax().is_some_and(|syntax| syntax.language().has_tags())
    }

    /// Where the thing at an offset is used. The names of an element's two tags need nobody to ask.
    fn ask_for_occurrences(&mut self, offset: usize, cx: &mut App) -> Option<gpui::Task<Vec<Occurrence>>> {
        if self.has_tags() {
            self.document.parse(Some(highlighting::PARSE_BUDGET));
            let rope = self.document.rope();
            let names = self.document.syntax().map(|syntax| syntax.tag_names_at(rope, rope.char_to_byte(offset))).unwrap_or_default();
            if !names.is_empty() {
                let names = names.into_iter().map(|name| (rope.byte_to_char(name.start)..rope.byte_to_char(name.end), false));
                return Some(gpui::Task::ready(names.collect()));
            }
        }
        self.occurrences.provider.clone()?.occurrences(offset, cx)
    }

    /// `highlightSelection`: the selected text elsewhere, whatever its case, if it is on one line.
    fn find_selected(&mut self, selection: Range<usize>, busy: bool, kept_text: bool, cx: &mut Context<Self>) {
        let one_line = self.position_of(selection.start).line == self.position_of(selection.end).line;
        let wanted = one_line && !busy;
        let selected = if wanted { self.document.text(selection.start, selection.end) } else { String::new() };
        let searcher = (!selected.trim().is_empty()).then(|| Search::new(&selected, SearchOptions::default())).flatten();
        let Some(Ok(searcher)) = searcher else {
            self.occurrences.request = None;
            self.occurrences.selected.clear();
            return self.set_occurrences(|found| std::mem::take(&mut found.same).len(), cx);
        };
        if kept_text && selected == self.occurrences.selected {
            return;
        }
        let (document, text) = (self.document.clone(), self.document.rope().clone());
        let found = cx.background_spawn(async move { searcher.find_all(&document, MOST_OCCURRENCES + 1) });
        self.occurrences.request = Some(cx.spawn(async move |this, cx| {
            let mut found = found.await;
            if found.len() > MOST_OCCURRENCES {
                found.clear();
            }
            let same = found.into_iter().map(|(start, end)| start..end).filter(|range| *range != selection).collect();
            this.update(cx, |this, cx| {
                if !text.is_instance(this.document.rope()) {
                    return;
                }
                this.set_occurrences(
                    |occurrences| {
                        (occurrences.same, occurrences.selected) = (same, selected);
                        1
                    },
                    cx,
                )
            })
            .ok();
        }));
    }

    /// `GotoElementUnderCaretUsageBase`: to the next or previous usage of what the caret is at, and round the text's end.
    pub(super) fn go_to_usage(&mut self, forward: bool, cx: &mut Context<Self>) {
        let usages = self.occurrences.used.iter().map(|(range, _)| range);
        let Some(start) = next_usage(usages, self.caret_offset(), forward) else { return };
        self.anchor = None;
        self.layout.reveal(start);
        self.layout.reveal(start + 1);
        self.move_caret(self.position_of(start), cx);
    }

    /// `HighlightUsagesHandler.invoke`: the usages in the file of what the caret is at stay highlighted; done again at one
    /// of them, no longer. The selected text, or a word nobody knows the usages of, is looked for with the find bar.
    pub(super) fn highlight_usages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text().filter(|text| !text.is_empty()) {
            return self.find_too(&text, window, cx);
        }
        let caret = self.caret_offset();
        cx.spawn_in(window, async move |this, cx| {
            // What is asked hears of the text's last change first.
            let Ok((text, asked)) = this.update(cx, |this, cx| (this.document.rope().clone(), this.ask_for_occurrences(caret, cx))) else {
                return;
            };
            let Some(asked) = asked else {
                this.update_in(cx, |this, window, cx| this.highlight_word(window, cx)).ok();
                return;
            };
            let found = asked.await;
            this.update(cx, |this, cx| {
                if text.is_instance(this.document.rope()) {
                    this.keep_highlighted(found, caret, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// `performHighlighting`.
    fn keep_highlighted(&mut self, found: Vec<Occurrence>, caret: usize, cx: &mut Context<Self>) {
        let kept = &mut self.occurrences.kept;
        // `isClearHighlights`.
        if kept.iter().any(|(range, _)| (range.start..=range.end).contains(&caret)) {
            kept.retain(|usage| !found.contains(usage));
        } else {
            kept.extend(found);
        }
        self.set_occurrences(|_| 1, cx);
    }

    /// `handleNoUsageTargets`.
    fn highlight_word(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let word = self.identifier_around(self.caret_offset());
        if !word.is_empty() {
            self.find_too(&self.document.text(word.start, word.end), window, cx);
        }
    }

    /// `doRangeHighlighting`: the find bar looks for `text`, along with what it has found already.
    fn find_too(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(bar) = self.search_bar.clone().filter(|_| self.search_position().is_some_and(|(_, count)| count > 0)) {
            return bar.update(cx, |bar, cx| {
                let (old, options) = bar.query(cx);
                let old = if options.regex { old } else { crate::search::escape_to_regexp(&old) };
                bar.set_query(&format!("{old}|{}", crate::search::escape_to_regexp(text)), true, cx);
            });
        }
        match self.search_bar.clone() {
            Some(bar) => bar.update(cx, |bar, cx| bar.set_query(text, false, cx)),
            None => self.open_search_for(text, window, cx),
        }
    }

    /// `HighlightManagerImpl.hideHighlights`, by Escape: whether there were any.
    pub(super) fn hide_kept(&mut self, cx: &mut Context<Self>) -> bool {
        let hides = self.secondary.is_empty() && !self.occurrences.kept.is_empty();
        if hides {
            self.occurrences.no_more = false;
            self.set_occurrences(|found| std::mem::take(&mut found.kept).len(), cx);
        }
        hides
    }

    pub(super) fn mark_ranges(&mut self, marks: Vec<(Range<usize>, &'static str)>, cx: &mut Context<Self>) {
        let changed = self.occurrences.marked.len() + marks.len();
        self.set_occurrences(|found| std::mem::replace(&mut found.marked, marks).len().max(changed), cx);
    }

    /// What looks selected without being so.
    pub(super) fn shown_selection(&self) -> Option<(Position, Position)> {
        let (range, _) = self.occurrences.marked.iter().find(|(_, key)| *key == super::surrounding::SELECTED)?;
        Some((self.position_of(range.start), self.position_of(range.end)))
    }

    /// `highlightNextHighlighter`: Find Next and Previous go to what Highlight Usages in File highlighted. False if there
    /// is nothing.
    pub(super) fn find_next_kept(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        if self.occurrences.kept.is_empty() {
            return false;
        }
        self.secondary.clear();
        let kept = &self.occurrences.kept;
        let find = |offset: usize, again: bool| {
            let ranges = kept.iter().map(|(range, _)| range);
            if forward {
                ranges.filter(|range| range.start > offset || again && range.start == offset).min_by_key(|range| range.start)
            } else {
                ranges.filter(|range| range.end < offset || again && range.end == offset).max_by_key(|range| range.end)
            }
            .cloned()
        };
        let (mut found, mut again) = (find(self.caret_offset(), false), false);
        if found.is_none() && self.occurrences.no_more {
            (found, again) = (find(if forward { 0 } else { self.document.len_chars() }, true), true);
        }
        let Some(range) = found else {
            self.occurrences.no_more = true;
            self.show_no_more(forward, cx);
            return true;
        };
        self.occurrences.no_more = false;
        self.hint = None;
        for offset in [range.start, range.end, range.start + 1] {
            self.layout.reveal(offset);
        }
        self.anchor = Some(self.position_of(range.end));
        self.caret = self.position_of(range.start);
        self.preferred_column = None;
        self.scroll_toward(self.caret, forward != again, cx);
        self.restart_blink(cx);
        cx.notify();
        true
    }

    fn show_no_more(&mut self, forward: bool, cx: &mut Context<Self>) {
        let message =
            |key: &str, args: &[&str]| jolt_ui::popup_menu::ActionTexts::message("messages.FindBundle", key, args, cx).unwrap_or_default();
        let text = message("find.highlight.no.more.highlights.found", &[]);
        let (side, action) = if forward { ("top", "FindNext") } else { ("bottom", "FindPrevious") };
        let text = match jolt_ui::popup_menu::ActionShortcuts::text(action, cx) {
            Some(shortcut) => message(&format!("find.search.again.from.{side}.hotkey.message"), &[&text, &shortcut]),
            None => message(&format!("find.search.again.from.{side}.action.message"), &[&text]),
        };
        self.show_hint(EditorHint::new(text, HintPosition::Below), self.caret_offset(), cx);
    }

    /// Changes the occurrences by `change`, which tells how many changed.
    fn set_occurrences(&mut self, change: impl FnOnce(&mut Occurrences) -> usize, cx: &mut Context<Self>) {
        if change(&mut self.occurrences) > 0 {
            self.update_stripe_marks(cx);
            cx.notify();
        }
    }

    /// The occurrences over the text, above the problems.
    pub(super) fn painted_occurrences(&self, span: impl Fn((Position, Position)) -> Span, cx: &App) -> Vec<diagnostics::PaintedDiagnostic> {
        let theme = cx.theme();
        let paint = |(range, written): (&Range<usize>, bool)| {
            Some(diagnostics::PaintedDiagnostic {
                span: span((self.position_of(range.start), self.position_of(range.end))),
                after_end_of_line: false,
                attributes: theme.scheme_attributes(attributes_key(written))?.clone(),
            })
        };
        let renamed = self.renamed_places().chain(self.occurrences.kept()).filter_map(|(range, typed_in)| {
            Some(diagnostics::PaintedDiagnostic {
                span: span((self.position_of(range.start), self.position_of(range.end))),
                after_end_of_line: false,
                attributes: theme.scheme_attributes(renamed_key(typed_in))?.clone(),
            })
        });
        let marked = self.occurrences.marked.iter().filter_map(|(range, key)| {
            Some(diagnostics::PaintedDiagnostic {
                span: span((self.position_of(range.start), self.position_of(range.end))),
                after_end_of_line: false,
                attributes: theme.scheme_attributes(key)?.clone(),
            })
        });
        // `TemplateState.getSegmentHighlighter`, at `HighlighterLayer.ELEMENT_UNDER_CARET - 1`.
        let background = Some(theme.editor_scheme().default_background());
        let boxes = self.template_outlines().into_iter().map(|(range, _)| diagnostics::PaintedDiagnostic {
            span: span((self.position_of(range.start), self.position_of(range.end))),
            after_end_of_line: false,
            attributes: jolt_theme::TextAttributes { background, ..Default::default() },
        });
        let shown = self.occurrences.all().filter(|_| self.renaming.is_none());
        renamed.chain(shown.filter_map(paint)).chain(boxes).chain(marked).collect()
    }

    /// `getLineTextErrorStripeTooltip`, for the usages only. The blanks it puts around the text don't show in HTML.
    fn line_tooltip(&self, offset: usize) -> SharedString {
        const LONGEST: usize = 140;
        let line = self.document.position_of(offset).0;
        let start = self.char_index(Position { line, column: 0 });
        let len = self.document.line_len(line);
        let text = self.document.text(start, start + len.min(LONGEST));
        let dots = if len > LONGEST { "..." } else { "" };
        jolt_ui::notification_balloon::escape_html(&format!("{}{dots}", text.trim())).into()
    }

    /// Their marks in the stripe: the place, the color, the layer and the tooltip.
    #[allow(clippy::type_complexity)]
    pub(super) fn occurrence_marks(&self, cx: &App) -> Vec<(Range<usize>, Hsla, i32, Option<SharedString>)> {
        let color = |written| cx.theme().scheme_attributes(attributes_key(written)).and_then(|it| it.error_stripe).map(hsla);
        let used = self.occurrences.used.len();
        let mark = |(index, (range, written)): (usize, (&Range<usize>, bool))| {
            let tooltip = (index < used).then(|| self.line_tooltip(range.start));
            Some((range.clone(), color(written)?, LAYER, tooltip))
        };
        let shown = self.occurrences.all().filter(|_| self.renaming.is_none());
        let mut marks: Vec<_> = shown.enumerate().filter_map(mark).collect();
        marks.extend(self.renamed_places().chain(self.occurrences.kept()).filter_map(|(range, typed_in)| {
            let color = cx.theme().scheme_attributes(renamed_key(typed_in))?.error_stripe?;
            Some((range.clone(), hsla(color), OCCURRENCE_LAYER, Some(self.line_tooltip(range.start))))
        }));
        marks.extend(self.occurrences.marked.iter().filter_map(|(range, key)| {
            let color = cx.theme().scheme_attributes(key)?.error_stripe?;
            Some((range.clone(), hsla(color), OCCURRENCE_LAYER, None))
        }));
        marks
    }

    /// The occurrences highlighted now, for the debug port.
    pub fn highlighted_occurrences(&self) -> Vec<Occurrence> {
        self.occurrences.all().map(|(range, written)| (range.clone(), written)).collect()
    }

    /// What Highlight Usages in File highlighted, for the debug port.
    pub fn kept_occurrences(&self) -> &[Occurrence] {
        &self.occurrences.kept
    }
}

/// Where the usage after or before the caret starts, else the first or last one's.
fn next_usage<'a>(usages: impl Iterator<Item = &'a Range<usize>> + Clone, caret: usize, forward: bool) -> Option<usize> {
    let ahead = |range: &&Range<usize>| if forward { range.start > caret } else { range.end < caret };
    let nearest = |found: &mut dyn Iterator<Item = usize>| if forward { found.min() } else { found.max() };
    nearest(&mut usages.clone().filter(ahead).map(|range| range.start)).or_else(|| nearest(&mut usages.map(|range| range.start)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn going_through_the_usages() {
        let usages = [10..13, 2..5, 20..23];
        let next = |caret, forward| next_usage(usages.iter(), caret, forward);
        assert_eq!((next(3, true), next(10, true), next(21, true)), (Some(10), Some(20), Some(2)));
        assert_eq!((next(11, false), next(13, false), next(3, false)), (Some(2), Some(2), Some(20)));
        assert_eq!(next_usage([].iter(), 3, true), None);
    }

    #[test]
    fn occurrences_follow_the_text() {
        let mut occurrences = Occurrences { used: vec![(2..5, true), (8..11, false)], same: vec![20..23], ..Default::default() };
        let at = Position::default();
        let change = |range, text: &str| crate::DocumentChange {
            start: at,
            end: at,
            inserted_lines: 0,
            range,
            inserted: text.chars().count(),
            text: text.into(),
        };
        // Text before them moves them, and replacing one takes it away.
        occurrences.follow(&change(0..1, "abc"));
        assert_eq!(occurrences.used, [(4..7, true), (10..13, false)]);
        occurrences.follow(&change(9..14, ""));
        assert_eq!((occurrences.used, occurrences.same), (vec![(4..7, true)], vec![17..20]));
    }
}
