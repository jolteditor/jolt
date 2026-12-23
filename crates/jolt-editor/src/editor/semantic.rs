// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/features/highlighting/LspSemanticTokensCache.kt
// - platform/lsp-impl/src/impl/features/highlightingCommon/LspHighlightingCache.kt

//! Colors by what names mean, over those of the syntax. They come a little after the text has
//! changed, and follow it until then.

use std::ops::Range;

use jolt_syntax::Span;

use super::*;

/// `DaemonCodeAnalyzerSettings.AUTO_REPARSE_DELAY`.
const DELAY: Duration = Duration::from_millis(300);
/// When to ask again after no answer, and how often.
const RETRY_DELAY: Duration = Duration::from_secs(1);
const RETRIES: usize = 5;

/// Knows what the names in the file are.
pub trait SemanticProvider {
    /// The names and their color keys, in the text's order; none if they can't be told now. None
    /// at all if there is no one to ask.
    fn names(&self, cx: &mut App) -> Option<gpui::Task<Option<Vec<Span>>>>;
}

#[derive(Default)]
pub(super) struct Semantics {
    provider: Option<Rc<dyn SemanticProvider>>,
    names: Rc<Vec<Span>>,
    /// The text last asked about.
    asked: Option<ropey::Rope>,
    failures: usize,
    request: Option<gpui::Task<()>>,
}

fn is_name_part(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// Moves the names with a change of the text. What is typed onto a name's end belongs to it.
fn follow(names: &mut Vec<Span>, change: &crate::DocumentChange) {
    let Range { start, end } = change.range;
    let is_name = change.text.chars().all(is_name_part);
    let first = names.partition_point(|name| name.range.end < start);
    let mut kept = first;
    for index in first..names.len() {
        let mut name = names[index].clone();
        if name.range.start < end || name.range.end == start {
            let is_within = name.range.start < start || name.range.start == start && start < end;
            let grows = is_name && is_within && end <= name.range.end;
            if grows {
                name.range.end = name.range.end + change.inserted - (end - start);
            } else if name.range.end > start {
                continue;
            }
        } else {
            let shift = |at: usize| at + change.inserted - (end - start);
            name.range = shift(name.range.start)..shift(name.range.end);
        }
        names[kept] = name;
        kept += 1;
    }
    names.truncate(kept);
}

/// `spans` with `names` in their place, both in the text's order, in `range`. Names in comments keep the
/// comment's color, and those that the syntax tells more about its.
pub(super) fn merged(spans: Vec<Span>, names: &[Span], range: Range<usize>) -> Vec<Span> {
    let first = names.partition_point(|name| name.range.end <= range.start);
    let names = names[first..].iter().take_while(|name| name.range.start < range.end);
    laid_over(spans, names, |under, name| jolt_syntax::is_comment(under.keys) || jolt_syntax::is_more_telling(under.keys, name.keys))
}

/// `spans` with `names` in their place, except those that start in a span that stays.
pub(crate) fn laid_over<'a>(spans: Vec<Span>, names: impl Iterator<Item = &'a Span>, stays: impl Fn(&Span, &Span) -> bool) -> Vec<Span> {
    let mut result = Vec::with_capacity(spans.len());
    let mut spans = std::collections::VecDeque::from(spans);
    for name in names {
        let under = spans.iter().find(|span| span.range.end > name.range.start);
        if under.is_some_and(|span| span.range.start <= name.range.start && stays(span, name)) {
            continue;
        }
        while let Some(span) = spans.pop_front_if(|span| span.range.start < name.range.end) {
            if span.range.start < name.range.start {
                result.push(Span { range: span.range.start..span.range.end.min(name.range.start), keys: span.keys });
            }
            if span.range.end > name.range.end {
                spans.push_front(Span { range: name.range.end..span.range.end, keys: span.keys });
                break;
            }
        }
        result.push(name.clone());
    }
    result.extend(spans);
    result
}

impl Editor {
    pub fn set_semantic_provider(&mut self, provider: Option<Rc<dyn SemanticProvider>>) {
        self.semantics = Semantics { provider, ..Semantics::default() };
    }

    /// Asks again though the text is the same: the provider knows more now.
    pub fn refresh_names(&mut self, cx: &mut Context<Self>) {
        (self.semantics.asked, self.semantics.failures) = (None, 0);
        cx.notify();
    }

    pub(super) fn names(&self) -> Rc<Vec<Span>> {
        self.semantics.names.clone()
    }

    pub(super) fn take_names(&mut self, source: &Self) {
        self.semantics.names = source.names();
    }

    pub(super) fn move_names(&mut self, change: &crate::DocumentChange) {
        if !self.semantics.names.is_empty() {
            follow(Rc::make_mut(&mut self.semantics.names), change);
        }
    }

    /// Colors the text with `spans`, which are of a larger text this one was taken from.
    pub fn set_colors(&mut self, spans: Vec<Span>, cx: &mut Context<Self>) {
        self.semantics.names = Rc::new(spans);
        cx.notify();
    }

    /// The colors of some of the text, by syntax and by meaning.
    pub fn colored(&self, range: Range<usize>) -> Vec<Span> {
        merged(self.document.highlights(range.clone()), &self.semantics.names, range)
    }

    /// Asks about the text shown, if it isn't the one asked about before.
    pub(super) fn watch_names(&mut self, cx: &mut Context<Self>) {
        let Some(provider) = self.semantics.provider.clone() else { return };
        if self.semantics.asked.as_ref().is_some_and(|text| text.is_instance(self.document.rope())) {
            return;
        }
        let delay = if self.semantics.failures > 0 {
            RETRY_DELAY
        } else if self.semantics.asked.is_some() {
            DELAY
        } else {
            Duration::ZERO
        };
        let text = self.document.rope().clone();
        self.semantics.asked = Some(text.clone());
        self.semantics.request = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            // What is asked hears of the text's last change first.
            let Ok(Some(asked)) = this.update(cx, |_, cx| provider.names(cx)) else { return };
            let names = asked.await;
            this.update(cx, |this, cx| {
                if !text.is_instance(this.document.rope()) {
                    return;
                }
                match names {
                    Some(names) => {
                        this.semantics.failures = 0;
                        if *this.semantics.names != names {
                            this.semantics.names = Rc::new(names);
                            cx.notify();
                        }
                    }
                    None if this.semantics.failures < RETRIES => {
                        this.semantics.failures += 1;
                        this.semantics.asked = None;
                        cx.notify();
                    }
                    None => {}
                }
            })
            .ok();
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: jolt_syntax::Keys = &["A"];
    const B: jolt_syntax::Keys = &["B"];

    fn spans(ranges: &[Range<usize>], keys: jolt_syntax::Keys) -> Vec<Span> {
        ranges.iter().map(|range| Span { range: range.clone(), keys }).collect()
    }

    #[test]
    fn names_go_over_the_syntax() {
        let found = merged(spans(&[0..4, 5..12, 14..16], A), &spans(&[1..2, 6..8, 12..13, 14..16, 30..31], B), 0..20);
        let expected = [(0..1, A), (1..2, B), (2..4, A), (5..6, A), (6..8, B), (8..12, A), (12..13, B), (14..16, B)];
        assert_eq!(found, expected.map(|(range, keys)| Span { range, keys }));
        let comment = spans(&[0..9], &["DEFAULT_LINE_COMMENT"]);
        assert_eq!(merged(comment.clone(), &spans(&[2..4, 6..8], B), 0..20), comment);
        let field = spans(&[0..9], &["DEFAULT_INSTANCE_FIELD"]);
        assert_eq!(merged(field.clone(), &spans(&[0..9], &["DEFAULT_LOCAL_VARIABLE"]), 0..20), field);
        let builtin = spans(&[0..3], &["PY.BUILTIN_NAME"]);
        assert_eq!(merged(builtin.clone(), &spans(&[0..3], &["DEFAULT_CLASS_REFERENCE"]), 0..20), builtin);
        let own = spans(&[0..3], &["DEFAULT_PARAMETER"]);
        assert_eq!(merged(builtin, &own, 0..20), own);
    }

    #[test]
    fn names_follow_the_text() {
        let after = |range: Range<usize>, text: &str| {
            let mut names = spans(&[0..3, 5..8, 10..13], A);
            let position = |column| Position { line: 0, column };
            follow(
                &mut names,
                &crate::DocumentChange {
                    start: position(range.start),
                    end: position(range.end),
                    inserted_lines: 0,
                    inserted: text.chars().count(),
                    range,
                    text: text.into(),
                },
            );
            names.into_iter().map(|name| name.range).collect::<Vec<_>>()
        };
        assert_eq!(after(8..8, "x"), [0..3, 5..9, 11..14]);
        assert_eq!(after(6..7, "xyz"), [0..3, 5..10, 12..15]);
        assert_eq!(after(5..8, "ab"), [0..3, 5..7, 9..12]);
        assert_eq!(after(8..8, " "), [0..3, 5..8, 11..14]);
        assert_eq!(after(6..6, " "), [0..3, 11..14]);
        assert_eq!(after(5..5, "x"), [0..3, 6..9, 11..14]);
        assert_eq!(after(2..11, ""), Vec::<Range<usize>>::new());
        assert_eq!(after(20..20, "x"), [0..3, 5..8, 10..13]);
    }
}
