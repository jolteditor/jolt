// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community, for HTML, XML and JSX:
// - xml/impl/src/com/intellij/codeInsight/editorActions/XmlTagNameSynchronizer.kt
// - xml/impl/src/com/intellij/codeInsight/editorActions/XmlTagNameSynchronizerImpl.java

//! Keeps the names of an element's two tags the same while one of them is edited.

use std::ops::Range;

use super::context_actions::offset_after;
use super::*;
use crate::settings::SmartKeysSettings;

/// How far from the caret a tag's name can start (`createTagNameMarker`).
const NAME_REACH: usize = 50;

/// The two names, in characters: the edited one, and the one that follows.
#[derive(Clone)]
pub(super) struct TagNames {
    edited: Range<usize>,
    other: Range<usize>,
    /// The steps to undo when the last edit was typed, which another one joins.
    typed: Option<usize>,
}

/// `XmlUtil.isValidTagNameChar`.
fn is_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, ':' | '_' | '-' | '.')
}

impl Editor {
    /// Before the characters `start..end` are replaced: finds the names that are to stay the same.
    pub(super) fn before_tag_name_edit(&mut self, start: usize, end: usize, inserted: &str, cx: &App) {
        let names = self.tag_names.take();
        let is_free = self.secondary.is_empty() && !self.fills_in() && !self.programmatic && !self.one_line && self.marked.is_none();
        if !is_free || !SmartKeysSettings::get(cx).tags.same_names || !inserted.chars().all(is_name) {
            return;
        }
        let fits = |names: &TagNames| names.edited.start <= start && end <= names.edited.end;
        self.tag_names = names.filter(fits).or_else(|| self.find_tag_names(start).filter(fits));
    }

    fn find_tag_names(&mut self, at: usize) -> Option<TagNames> {
        if !self.document.syntax()?.language().has_tags() {
            return None;
        }
        let mut before = self.document.rope().chars_at(at).reversed().take(NAME_REACH).skip_while(|c| is_name(*c));
        match before.next()? {
            '<' => {}
            '/' if before.next() == Some('<') => {}
            _ => return None,
        }
        self.document.parse(Some(highlighting::PARSE_BUDGET));
        let rope = self.document.rope();
        let tags = self.document.syntax()?.tags(rope)?;
        // One that is being written may get the name of another element first.
        let tag = tags.named_at(rope.char_to_byte(at)).filter(|tag| tag.is_ended)?;
        let other = tags.parts.get(tag.pair?).filter(|other| other.is_ended && other.name == tag.name)?;
        let chars = |range: &Range<usize>| rope.byte_to_char(range.start)..rope.byte_to_char(range.end);
        Some(TagNames { edited: chars(&tag.name_range), other: chars(&other.name_range), typed: None })
    }

    /// After `removed` characters at `start` became `inserted` ones: writes the name into the other tag, as a part of the same
    /// step to undo.
    pub(super) fn repeat_tag_name(&mut self, start: usize, removed: usize, inserted: usize, typing: bool, cx: &mut Context<Self>) {
        let Some(TagNames { mut edited, mut other, typed }) = self.tag_names.take() else { return };
        let moved = |at: usize| at - removed + inserted;
        edited.end = moved(edited.end);
        if other.start >= start + removed && other.start > edited.start {
            other = moved(other.start)..moved(other.end);
        }
        // What is typed on is one step.
        if typing
            && typed.is_some_and(|steps| steps + 1 == self.undo.len())
            && let Some(step) = self.undo.last_mut()
        {
            step.transparent = true;
        }
        let name = self.document.text(edited.start, edited.end);
        let before = self.document.text(other.start, other.end);
        if name != before {
            let edits = [(other.clone(), name.clone())];
            let (caret_before, anchor_before) = (self.caret, self.anchor);
            let caret = offset_after(self.char_index(self.caret), &edits);
            let anchor = self.anchor.map(|anchor| offset_after(self.char_index(anchor), &edits));
            self.without_scrolling(|this| this.apply(other.start, other.end, &name, None, cx));
            self.caret = self.position_of(caret);
            self.anchor = anchor.map(|anchor| self.position_of(anchor)).filter(|anchor| *anchor != self.caret);
            self.undo.push(Edit {
                extra_before: Vec::new(),
                extra_after: Vec::new(),
                start: other.start,
                removed: before,
                inserted: name.clone(),
                caret_before,
                anchor_before,
                after: Some((self.caret, self.anchor)),
                typing: false,
                command: None,
                transparent: true,
            });
            let (old, new) = (other.len(), name.chars().count());
            other.end = other.start + new;
            if edited.start > other.start {
                edited = edited.start + new - old..edited.end + new - old;
            }
        }
        self.tag_names = Some(TagNames { edited, other, typed: typing.then_some(self.undo.len()) });
    }
}
