// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/src/com/intellij/openapi/vcs/actions/InlineDiffFromAnnotation.java
// - platform/vcs-impl/src/com/intellij/openapi/vcs/annotate/DefaultLineModificationDetailsProvider.java
// - platform/diff-impl/src/com/intellij/diff/tools/fragmented/LineNumberConvertor.java (fromIterable, convertApproximate)

//! What a commit changed in a line, marked in the text while the mouse is over the line's annotation.

use std::collections::BTreeMap;
use std::ops::Range;
use std::time::Duration;

use gpui::{AppContext as _, Context};
use jolt_diff::{ComparisonPolicy, DiffFragment, DiffIterable, InnerFragmentsPolicy, LineOffsets};
use jolt_editor::Editor;
use jolt_editor::markup::RangeHighlighter;
use jolt_git::BlameLine;
use jolt_ui::{ActiveTheme as _, Theme};
use jolt_util::machine_path::MachinePath;

use crate::diff_viewer::{DiffType, TOP_PRIORITY};
use crate::git::Repository;

/// How long the mouse stays on a line before its changes show.
const DELAY: Duration = Duration::from_millis(100);

/// A part of a line that a commit changed (`InnerChange`), by its UTF-16 units.
#[derive(Clone, Debug, PartialEq)]
struct InnerChange {
    range: Range<usize>,
    kind: DiffType,
}

/// `AnnotatedLineModificationDetails`: a line after its commit, and what is changed in it.
#[derive(Debug, PartialEq)]
struct LineChanges {
    text: Vec<u16>,
    changes: Vec<InnerChange>,
}

/// Marks what the commit of a line changed in it, which the editor shows as its line `shown`, if the mouse stays there.
pub(super) fn show(repository: &Repository, line: BlameLine, shown: usize, cx: &mut Context<Editor>) {
    let repository = repository.clone();
    cx.spawn(async move |editor, cx| {
        cx.background_executor().timer(DELAY).await;
        let is_hovered = |editor: &Editor| editor.hovered_annotation() == Some(shown);
        if !editor.read_with(cx, |editor, _| is_hovered(editor)).unwrap_or(false) {
            return;
        }
        let Some(changes) = cx.background_spawn(async move { LineChanges::read(&repository, &line).await }).await else { return };
        editor
            .update(cx, |editor, cx| {
                if is_hovered(editor) && shown < editor.document().line_count() {
                    let marks = changes.marks(editor, shown, cx.theme());
                    editor.mark_hovered_annotation(marks, cx);
                }
            })
            .ok();
    })
    .detach();
}

impl LineChanges {
    async fn read(repository: &Repository, line: &BlameLine) -> Option<Self> {
        let read = async |hash: &str, path: &jolt_util::machine_path::MachinePath| {
            let path = repository.root().join(path);
            let bytes = repository.file_content(hash, &path).await.ok()?;
            Some(crate::encodings::text_of_revision(repository, &bytes, &path).await.encode_utf16().collect::<Vec<_>>())
        };
        let after = read(&line.commit.hash, MachinePath::new(&line.commit.path)).await?;
        let before = match &line.commit.previous {
            Some((hash, path)) => read(hash, MachinePath::new(path)).await,
            None => None,
        };
        Self::of(before.as_deref(), &after, line.original_line)
    }

    /// `createDetailsFor`: what changed in a line of `after`, none if nothing did.
    fn of(before: Option<&[u16]>, after: &[u16], line: usize) -> Option<Self> {
        let offsets = LineOffsets::new(after);
        if line >= offsets.line_count() {
            return None;
        }
        let (start, end) = (offsets.line_start(line), offsets.line_end(line));
        let text = after[start..end].to_vec();
        let whole = |kind| Self { changes: vec![InnerChange { range: 0..text.len(), kind }], text: text.clone() };
        let is_blank = String::from_utf16_lossy(&text).trim().is_empty();
        // The whole file is new, and a blank line is always taken as new.
        let Some(before) = before.filter(|_| !is_blank) else { return Some(whole(DiffType::Inserted)) };
        let fragments = jolt_diff::compare_lines_inner(before, after, ComparisonPolicy::Default, InnerFragmentsPolicy::Words).ok()?;
        let fragment = fragments.into_iter().find(|fragment| (fragment.start_line2..fragment.end_line2).contains(&line))?;
        if fragment.start_line1 == fragment.end_line1 {
            return Some(whole(DiffType::Inserted));
        }
        let Some(inner) = fragment.inner_fragments else { return Some(whole(DiffType::Modified)) };
        let window = start - fragment.start_offset2..end - fragment.start_offset2;
        let within = |part: &&DiffFragment| part.end_offset2 >= window.start && part.start_offset2 <= window.end;
        let changes = inner.iter().filter(within).map(|part| InnerChange {
            range: part.start_offset2.saturating_sub(window.start)..(part.end_offset2 - window.start).min(text.len()),
            kind: DiffType::of(part.start_offset1 == part.end_offset1, part.start_offset2 == part.end_offset2),
        });
        Some(Self { changes: changes.collect(), text })
    }

    /// `adjustChangesToCurrent`: where the changes are in the line as it is now, which can differ in its white space.
    fn adjusted_to(&self, current: &[u16]) -> Vec<InnerChange> {
        if self.text == current {
            return self.changes.clone();
        }
        let Ok(delta) = jolt_diff::compare_words(&self.text, current, ComparisonPolicy::Default) else { return Vec::new() };
        let ranges =
            delta.iter().map(|part| jolt_diff::Range::new(part.start_offset1, part.end_offset1, part.start_offset2, part.end_offset2));
        let iterable = DiffIterable::create(ranges.collect(), self.text.len(), current.len());
        let parts: BTreeMap<_, _> =
            iterable.iterate_all().into_iter().map(|(range, _)| (range.start1, (range.start2, range.end2))).collect();
        let convert = |offset: usize| match parts.range(..=offset).next_back() {
            Some((start, (other_start, other_end))) => (other_start + offset - start).min(*other_end),
            None => 0,
        };
        self.changes.iter().map(|change| InnerChange { range: convert(change.range.start)..convert(change.range.end), ..*change }).collect()
    }

    /// `addHighlighters`.
    fn marks(&self, editor: &Editor, line: usize, theme: &Theme) -> Vec<RangeHighlighter> {
        let mut marks = match self.changes.as_slice() {
            [only] if only.range == (0..self.text.len()) => vec![only.kind.lines(line..line + 1, false, theme)],
            _ => {
                let document = editor.document();
                let start = document.char_index(line, 0);
                let current = document.text(start, start + document.line_len(line));
                let units: Vec<u16> = current.encode_utf16().collect();
                let offset = |units_before: usize| start + char::decode_utf16(units[..units_before].iter().copied()).count();
                let words = self.adjusted_to(&units);
                let words = words.into_iter().map(|word| word.kind.inline(offset(word.range.start)..offset(word.range.end), theme));
                std::iter::once(DiffType::Modified.lines(line..line + 1, true, theme)).chain(words).collect()
            }
        };
        for mark in &mut marks {
            mark.layer += TOP_PRIORITY;
        }
        marks
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changes(before: Option<&str>, after: &str, line: usize) -> Option<(String, Vec<InnerChange>)> {
        let units = |text: &str| text.encode_utf16().collect::<Vec<_>>();
        let before = before.map(units);
        LineChanges::of(before.as_deref(), &units(after), line).map(|line| (String::from_utf16_lossy(&line.text), line.changes))
    }

    fn change(range: Range<usize>, kind: DiffType) -> InnerChange {
        InnerChange { range, kind }
    }

    #[test]
    fn tells_what_changed_in_a_line() {
        let whole = |text: &str, kind| Some((text.to_owned(), vec![change(0..text.len(), kind)]));
        assert_eq!(changes(None, "one\ntwo\n", 1), whole("two", DiffType::Inserted));
        assert_eq!(changes(Some("one\n"), "one\ntwo\n", 1), whole("two", DiffType::Inserted));
        assert_eq!(changes(Some("one\n"), "one\ntwo\n", 0), None);
        assert_eq!(changes(Some("one\n"), "one\n", 7), None);
        assert_eq!(
            changes(Some("a small store\n"), "a big store here\n", 0),
            Some(("a big store here".to_owned(), vec![change(2..5, DiffType::Modified), change(11..16, DiffType::Inserted)]))
        );
    }

    #[test]
    fn follows_white_space_that_changed_since() {
        let units = |text: &str| text.encode_utf16().collect::<Vec<_>>();
        let line = LineChanges { text: units("a big store"), changes: vec![change(2..5, DiffType::Modified)] };
        assert_eq!(line.adjusted_to(&units("    a big store")), [change(6..9, DiffType::Modified)]);
        assert_eq!(line.adjusted_to(&units("a big store")), line.changes);
    }
}
