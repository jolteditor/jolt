// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/util/LspSnippets.kt
// - platform/analysis-impl/src/com/intellij/codeInsight/template/impl/TemplateState.java
// - platform/analysis-impl/src/com/intellij/codeInsight/template/impl/TemplateSegments.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/InteractiveTemplateStateProcessor.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/editorActions/EscapeHandler.java

//! Snippets of a language server (LSP's snippet syntax), and going through the variables of one or of a live template.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::rc::Rc;

use super::context_actions::offset_after;
use super::*;
use crate::live_templates::{Current, Expanded, Fill, Rules, Spot};

/// `LspSnippetPart`.
#[derive(Clone, Debug, PartialEq)]
enum Part {
    Text(String),
    /// `$1`, `${1:placeholder}` or `${1|a,b|}`.
    TabStop {
        index: usize,
        placeholder: Vec<Part>,
        choices: Vec<String>,
    },
    /// `$NAME` or `${NAME:default}`.
    Variable {
        name: String,
        default: Option<Vec<Part>>,
    },
}

/// A construct nested deeper than this is text (`MAX_NESTING`).
const MAX_NESTING: usize = 100;

/// `LspSnippetParser`: what does not parse is text, and a transformation is left out.
struct Parser<'a> {
    source: &'a [char],
    at: usize,
    nesting: usize,
}

fn is_name_start(character: char) -> bool {
    character == '_' || character.is_ascii_alphabetic()
}

fn push_text(parts: &mut Vec<Part>, text: &str) {
    match parts.last_mut() {
        Some(Part::Text(last)) => last.push_str(text),
        _ if text.is_empty() => {}
        _ => parts.push(Part::Text(text.to_owned())),
    }
}

impl Parser<'_> {
    fn parse(source: &str) -> Vec<Part> {
        let source: Vec<char> = source.chars().collect();
        Parser { source: &source, at: 0, nesting: 0 }.parts(false)
    }

    fn peek(&self) -> Option<char> {
        self.source.get(self.at).copied()
    }

    fn eat(&mut self, character: char) -> bool {
        let found = self.peek() == Some(character);
        self.at += usize::from(found);
        found
    }

    /// A character after a backslash that is one of `characters`.
    fn escaped(&mut self, characters: &str) -> Option<char> {
        let next = *self.source.get(self.at + 1)?;
        (self.peek() == Some('\\') && characters.contains(next)).then(|| {
            self.at += 2;
            next
        })
    }

    fn word(&mut self, is_part: impl Fn(char) -> bool) -> String {
        let start = self.at;
        while self.peek().is_some_and(&is_part) {
            self.at += 1;
        }
        self.source[start..self.at].iter().collect()
    }

    /// `parseAny`.
    fn parts(&mut self, until_brace: bool) -> Vec<Part> {
        let mut parts = Vec::new();
        while let Some(character) = self.peek() {
            if let Some(escaped) = self.escaped("$}\\") {
                push_text(&mut parts, escaped.encode_utf8(&mut [0; 4]));
            } else if character == '}' && until_brace {
                break;
            } else if character == '$' {
                let start = self.at;
                match self.dollar() {
                    Some(construct) => construct.into_iter().for_each(|part| match part {
                        Part::Text(text) => push_text(&mut parts, &text),
                        part => parts.push(part),
                    }),
                    None => {
                        self.at = start + 1;
                        push_text(&mut parts, "$");
                    }
                }
            } else {
                self.at += 1;
                push_text(&mut parts, character.encode_utf8(&mut [0; 4]));
            }
        }
        parts
    }

    /// What starts at a `$`, or none if it is just that.
    fn dollar(&mut self) -> Option<Vec<Part>> {
        let start = self.at;
        self.at += 1;
        let braces = self.eat('{');
        let first = self.peek()?;
        let bare = if first.is_ascii_digit() {
            let index = self.word(|character| character.is_ascii_digit()).parse().unwrap_or(usize::MAX);
            Part::TabStop { index, placeholder: Vec::new(), choices: Vec::new() }
        } else if is_name_start(first) {
            let name = self.word(|character| is_name_start(character) || character.is_ascii_digit());
            Part::Variable { name, default: None }
        } else {
            return None;
        };
        if !braces || self.eat('}') {
            return Some(vec![bare]);
        }
        if self.eat(':') {
            return self.content(start, bare);
        }
        if self.peek() == Some('/') {
            return self.transform().then(|| vec![bare]);
        }
        match bare {
            Part::TabStop { index, .. } if self.eat('|') => {
                let choices = self.choices()?;
                Some(vec![Part::TabStop { index, placeholder: vec![Part::Text(choices[0].clone())], choices }])
            }
            _ => None,
        }
    }

    /// The content of `construct`, which began at `start`, up to its brace. Without one it is text and what follows.
    fn content(&mut self, start: usize, mut construct: Part) -> Option<Vec<Part>> {
        if self.nesting >= MAX_NESTING {
            return None;
        }
        let opening: String = self.source[start..self.at].iter().collect();
        self.nesting += 1;
        let content = self.parts(true);
        self.nesting -= 1;
        if !self.eat('}') {
            return Some([vec![Part::Text(opening)], content].concat());
        }
        match &mut construct {
            Part::TabStop { placeholder, .. } => *placeholder = content,
            Part::Variable { default, .. } => *default = Some(content),
            Part::Text(_) => {}
        }
        Some(vec![construct])
    }

    /// What is after `${1|`.
    fn choices(&mut self) -> Option<Vec<String>> {
        let mut choices = vec![String::new()];
        loop {
            let last = choices.last_mut()?;
            if let Some(escaped) = self.escaped(",|\\$}") {
                last.push(escaped);
                continue;
            }
            let character = self.peek()?;
            self.at += 1;
            match character {
                ',' => choices.push(String::new()),
                '|' => return self.eat('}').then_some(choices),
                _ => last.push(character),
            }
        }
    }

    /// Skips `/regex/format/options}`; whether it is one. An entry of the format (`${1:+a/b}`) can have slashes.
    fn transform(&mut self) -> bool {
        let mut slashes = 0;
        while slashes < 3 {
            match self.peek() {
                None => return false,
                Some('\\') => self.at += 2,
                Some('/') => {
                    slashes += 1;
                    self.at += 1;
                }
                Some('$') if slashes == 2 && self.source.get(self.at + 1) == Some(&'{') => {
                    self.at = self.format_entry_end().unwrap_or(self.at + 1);
                }
                Some(_) => self.at += 1,
            }
        }
        self.word(char::is_alphabetic);
        self.eat('}')
    }

    fn format_entry_end(&self) -> Option<usize> {
        let digits = self.source[self.at + 2..].iter().take_while(|character| character.is_ascii_digit()).count();
        let mut at = self.at + 2 + digits;
        match self.source.get(at)? {
            _ if digits == 0 => return None,
            '}' => return Some(at + 1),
            ':' => at += 1,
            _ => return None,
        }
        loop {
            match self.source.get(at)? {
                '\\' => at += 2,
                '}' => return Some(at + 1),
                '{' => return None,
                _ => at += 1,
            }
        }
    }
}

/// `LspSnippetTemplate`: a snippet's text, with the places its variables are at. The places of one variable say the same.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Snippet {
    pub text: String,
    /// In the text's order.
    segments: Vec<(Spot, Range<usize>)>,
    /// The variables in the order they are gone through, each with what there is to choose from.
    variables: Vec<Vec<String>>,
    /// What the variables of a live template say by themselves.
    rules: Option<Rc<Rules>>,
}

impl From<Expanded> for Snippet {
    fn from(expanded: Expanded) -> Self {
        let variables = expanded.rules.fills.iter().map(|_| Vec::new()).collect();
        Self { text: expanded.text, segments: expanded.spots, variables, rules: Some(expanded.rules) }
    }
}

impl Snippet {
    /// A text with these places to fill in, and where the caret ends.
    pub fn with_places(text: String, places: Vec<Range<usize>>, end: usize) -> Self {
        let variables = places.iter().map(|_| Vec::new()).collect();
        let mut segments: Vec<_> = places.into_iter().enumerate().map(|(index, place)| (Spot::Variable(index), place)).collect();
        segments.push((Spot::End, end..end));
        Self { text, segments, variables, rules: None }
    }

    /// `resolve` gives a variable's value, none for one that is unknown.
    pub fn parse(source: &str, resolve: impl Fn(&str) -> Option<String>) -> Self {
        let mut builder = Builder { resolve, segments: Vec::new(), numbered: BTreeMap::new(), unknown: Vec::new(), has_end: false };
        builder.add(Parser::parse(source));
        if !builder.has_end {
            builder.segments.push(Segment::End);
        }
        // The numbers in order, then the unknown ones.
        let numbers: Vec<usize> = builder.numbered.keys().copied().collect();
        let mut snippet = Self::default();
        let mut length = 0;
        for segment in builder.segments {
            let (variable, text) = match segment {
                Segment::Text(text) => {
                    length += text.chars().count();
                    snippet.text.push_str(&text);
                    continue;
                }
                Segment::Stop(number) => {
                    let index = numbers.iter().position(|known| *known == number).unwrap_or_default();
                    (Spot::Variable(index), &builder.numbered[&number].0)
                }
                Segment::Unknown(index) => (Spot::Variable(numbers.len() + index), &builder.unknown[index]),
                Segment::End => (Spot::End, &String::new()),
            };
            let start = length;
            length += text.chars().count();
            snippet.text.push_str(text);
            snippet.segments.push((variable, start..length));
        }
        snippet.variables = builder.numbered.into_values().map(|(_, choices)| choices).collect();
        snippet.variables.extend(builder.unknown.iter().map(|_| Vec::new()));
        snippet
    }
}

/// A snippet's text, without its places to stop at.
pub fn plain_text(source: &str) -> String {
    Snippet::parse(source, |_| None).text
}

enum Segment {
    Text(String),
    Stop(usize),
    Unknown(usize),
    End,
}

struct Builder<F> {
    resolve: F,
    segments: Vec<Segment>,
    /// Each number's text and choices.
    numbered: BTreeMap<usize, (String, Vec<String>)>,
    /// The names of variables without a value.
    unknown: Vec<String>,
    has_end: bool,
}

impl<F: Fn(&str) -> Option<String>> Builder<F> {
    fn add(&mut self, parts: Vec<Part>) {
        for part in parts {
            match part {
                Part::Text(text) => self.segments.push(Segment::Text(text)),
                Part::TabStop { index: 0, placeholder, .. } => {
                    self.segments.push(Segment::Text(self.flatten(&placeholder)));
                    if !std::mem::replace(&mut self.has_end, true) {
                        self.segments.push(Segment::End);
                    }
                }
                Part::TabStop { index, placeholder, choices } => {
                    if self.numbered.get(&index).is_none_or(|(text, choices)| text.is_empty() && choices.is_empty()) {
                        self.numbered.insert(index, (self.flatten(&placeholder), choices));
                    }
                    self.segments.push(Segment::Stop(index));
                }
                Part::Variable { name, default } => match ((self.resolve)(&name), default) {
                    (Some(value), _) if !value.is_empty() => self.segments.push(Segment::Text(value)),
                    (_, Some(default)) => self.add(default),
                    (None, None) => {
                        let known = self.unknown.iter().position(|known| *known == name);
                        let index = known.unwrap_or_else(|| {
                            self.unknown.push(name);
                            self.unknown.len() - 1
                        });
                        self.segments.push(Segment::Unknown(index));
                    }
                    (Some(_), None) => {}
                },
            }
        }
    }

    /// The text of a placeholder: what is nested in it has no places of its own.
    fn flatten(&self, parts: &[Part]) -> String {
        let text = |part: &Part| match part {
            Part::Text(text) => text.clone(),
            Part::TabStop { placeholder, .. } => self.flatten(placeholder),
            Part::Variable { name, default } => match ((self.resolve)(name), default) {
                (Some(value), _) if !value.is_empty() => value,
                (_, Some(default)) => self.flatten(default),
                (value, None) => value.unwrap_or_else(|| name.clone()),
            },
        };
        parts.iter().map(text).collect()
    }
}

/// Where a template and its places are.
#[derive(Clone, Debug, PartialEq)]
struct Places {
    range: Range<usize>,
    segments: Vec<Range<usize>>,
}

/// A snippet whose places are being filled in (`TemplateState`).
#[derive(Clone)]
pub(super) struct Template {
    places: Places,
    /// What each place is.
    of: Vec<Spot>,
    variables: Vec<Vec<String>>,
    rules: Option<Rc<Rules>>,
    /// The variables that were typed in, which say that from then on.
    typed: BTreeSet<usize>,
    /// The variable being typed.
    current: usize,
    /// The place that is written now, if not the one typed in.
    writing: Option<usize>,
    /// Where all was with so many steps to undo.
    known: BTreeMap<usize, Places>,
    run: Option<Run>,
}

/// Changes of a variable that has several places, which are one step to undo.
#[derive(Clone)]
struct Run {
    /// The steps to undo that were there before.
    steps: usize,
    before: Arc<Document>,
    caret_before: Position,
    anchor_before: Option<Position>,
    /// What it changed: from here, and up to so many characters before the end.
    first: usize,
    rest: usize,
    typing: bool,
    /// Where it left the caret.
    caret: Position,
}

impl Template {
    fn new(at: usize, snippet: &Snippet) -> Self {
        let segments = snippet.segments.iter().map(|(_, range)| at + range.start..at + range.end).collect();
        Self {
            places: Places { range: at..at + snippet.text.chars().count(), segments },
            of: snippet.segments.iter().map(|(spot, _)| *spot).collect(),
            variables: snippet.variables.clone(),
            rules: snippet.rules.clone(),
            typed: BTreeSet::new(),
            current: 0,
            writing: None,
            known: BTreeMap::new(),
            run: None,
        }
    }

    /// The place of a variable where it is typed: its first (`getVariableSegmentNumber`).
    fn find(&self, spot: Spot) -> Option<Range<usize>> {
        self.of.iter().position(|other| *other == spot).map(|index| self.places.segments[index].clone())
    }

    fn current_place(&self) -> Range<usize> {
        self.find(Spot::Variable(self.current)).unwrap_or(self.places.range.end..self.places.range.end)
    }

    /// Where the caret goes in the end.
    fn end(&self) -> usize {
        self.find(Spot::End).unwrap_or(self.places.range.clone()).start
    }

    /// Whether a change of the current variable changes other places.
    fn has_followers(&self) -> bool {
        let places = self.of.iter().filter(|spot| **spot == Spot::Variable(self.current)).count();
        let follows = |rules: &Rc<Rules>| rules.fills.iter().enumerate().any(|(index, fill)| self.follows(index, fill, true));
        places > 1 || self.rules.as_ref().is_some_and(follows)
    }

    /// Whether a variable is calculated again when the current one says something else, at once or when that is left.
    fn follows(&self, index: usize, fill: &Fill, at_once: bool) -> bool {
        index > self.current && !self.typed.contains(&index) && fill.follows() && (!at_once || fill.expression.is_quick())
    }

    /// The template as it is in a document, for what its variables say by themselves.
    fn look<T>(&self, doc: &Document, look: impl FnOnce(Current) -> T) -> Option<T> {
        let rules = self.rules.as_deref()?;
        let Range { start, end } = self.places.range;
        let place = |range: &Range<usize>| range.start.saturating_sub(start)..range.end.saturating_sub(start);
        let spots = self.of.iter().copied().zip(self.places.segments.iter().map(place)).collect();
        Some(look(Current { text: doc.text(start, end), spots, rules }))
    }

    /// The places whose text changes with the current variable's, with that text.
    fn changes(&self, doc: &Document, at_once: bool) -> Vec<(usize, String)> {
        let changes = |now: Current| now.recalculated(self.current, |index, fill| self.follows(index, fill, at_once));
        self.look(doc, changes).unwrap_or_else(|| {
            let place = self.current_place();
            let text = doc.text(place.start, place.end);
            let is_other = |index: &usize| {
                let other = &self.places.segments[*index];
                self.of[*index] == Spot::Variable(self.current) && doc.text(other.start, other.end) != text
            };
            (0..self.of.len()).filter(is_other).map(|index| (index, text.clone())).collect()
        })
    }

    /// `getNextVariableNumber`: the first of these variables to stop at.
    fn stop(&self, doc: &Document, mut variables: impl Iterator<Item = usize>) -> Option<usize> {
        let is_stop = |variable: &usize| {
            self.find(Spot::Variable(*variable)).is_some() && self.look(doc, |now| now.is_stop(*variable)).unwrap_or(true)
        };
        variables.find(is_stop)
    }

    /// Follows a change of the text; whether its places are still there. Text at the edges of the place being written is in
    /// it, and those beside it make room.
    fn changed(&mut self, start: usize, end: usize, inserted: usize) -> bool {
        let moved = |offset: usize| offset + inserted - (end - start);
        let holds = |range: &Range<usize>| range.start <= start && end <= range.end;
        let Places { range, segments } = &mut self.places;
        let own = self.of.iter().position(|spot| *spot == Spot::Variable(self.current));
        let written = self.writing.or(own).filter(|index| holds(&segments[*index]));
        let written = written.or_else(|| segments.iter().position(|segment| !segment.is_empty() && holds(segment)));
        for (index, segment) in segments.iter_mut().enumerate() {
            match written {
                Some(written) if index == written => segment.end = moved(segment.end),
                Some(written) if index > written => *segment = moved(segment.start)..moved(segment.end),
                Some(_) => {}
                None if segment.start >= end => *segment = moved(segment.start)..moved(segment.end),
                None if segment.end <= start => {}
                None => return false,
            }
        }
        if written.is_none() && end <= range.start {
            *range = moved(range.start)..moved(range.end);
        } else if holds(range) && (written.is_some() || start < range.end) {
            range.end = moved(range.end);
        }
        true
    }
}

impl Editor {
    /// The values of the variables of a snippet that goes in place of `range` (`LspSnippetVariables`).
    pub(super) fn snippet_variables(&self, range: Range<usize>) -> impl Fn(&str) -> Option<String> {
        let start = self.position_of(range.start);
        let end = self.position_of(range.end);
        let line = self.document.line_slice(start.line, 0, start.column)
            + &self.document.line_slice(end.line, end.column, self.document.line_len(end.line));
        let path = self.document.path().map(std::path::Path::to_path_buf).unwrap_or_default();
        move |name| {
            let text = |part: Option<&std::ffi::OsStr>| part.unwrap_or_default().to_string_lossy().into_owned();
            Some(match name {
                "TM_FILENAME" => text(path.file_name()),
                "TM_FILENAME_BASE" => text(path.file_stem()),
                "TM_DIRECTORY" => text(path.parent().map(|parent| parent.as_os_str())),
                "TM_FILEPATH" => text(Some(path.as_os_str())),
                "TM_LINE_INDEX" => start.line.to_string(),
                "TM_LINE_NUMBER" => (start.line + 1).to_string(),
                "TM_CURRENT_LINE" => line.clone(),
                // That text is gone by then.
                "TM_SELECTED_TEXT" | "TM_CURRENT_WORD" => String::new(),
                _ => return None,
            })
        }
    }

    /// Starts going through a snippet just inserted at `at`.
    pub(super) fn start_template(&mut self, at: usize, snippet: &Snippet, cx: &mut Context<Self>) {
        let mut template = Template::new(at, snippet);
        template.known.insert(self.undo.len(), template.places.clone());
        let first = template.stop(&self.document, 0..template.variables.len());
        template.current = first.unwrap_or_default();
        self.templates.push(template);
        if first.is_some() { self.focus_variable(cx) } else { self.leave_template(cx) }
    }

    fn select_place(&mut self, place: Range<usize>, cx: &mut Context<Self>) {
        self.anchor = (!place.is_empty()).then(|| self.position_of(place.start));
        self.move_caret(self.position_of(place.end), cx);
        cx.notify();
    }

    /// Where the caret goes after the last variable, with a template active.
    pub(super) fn end_of_template(&self) -> Option<usize> {
        self.templates.last().map(Template::end)
    }

    /// `focusCurrentExpression`: selects what the variable says, with the list of what else there is to choose.
    pub(super) fn focus_variable(&mut self, cx: &mut Context<Self>) {
        let Some(template) = self.templates.last_mut() else { return };
        template.run = None;
        let place = template.current_place();
        let own = template.look(&self.document, |now| now.choices(template.current));
        let (choices, completes) = own.unwrap_or_else(|| (template.variables[template.current].clone(), false));
        self.select_place(place.clone(), cx);
        if completes || !choices.is_empty() {
            let this = cx.weak_entity();
            let id = cx.entity_id();
            cx.defer(move |cx| {
                let offer = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    if completes { this.complete(true, window, cx) } else { this.offer_choices(place, choices, window, cx) }
                };
                cx.with_window(id, |window, cx| this.update(cx, |this, cx| offer(this, window, cx)).ok());
            });
        }
    }

    /// `nextTab`.
    fn next_variable(&mut self, cx: &mut Context<Self>) {
        let Some(template) = self.templates.last_mut() else { return };
        template.run = None;
        let next = template.stop(&self.document, template.current + 1..template.variables.len());
        let changes = template.changes(&self.document, false);
        if !changes.is_empty() {
            let place = template.current_place();
            let run = Run {
                steps: self.undo.len(),
                before: self.document.clone(),
                caret_before: self.caret,
                anchor_before: self.anchor,
                first: place.start,
                rest: self.document.len_chars() - place.end,
                typing: false,
                caret: self.caret,
            };
            self.write_changes(run, changes, cx);
            self.note_places();
        }
        let Some(template) = self.templates.last_mut() else { return };
        match next {
            Some(next) => {
                template.current = next;
                self.focus_variable(cx);
            }
            None => self.leave_template(cx),
        }
    }

    /// `isCaretOutsideCurrentSegment`.
    pub(super) fn is_in_variable(&self) -> bool {
        let place = self.templates.last().map(Template::current_place);
        self.secondary.is_empty() && place.is_some_and(|place| (place.start..=place.end).contains(&self.caret_offset()))
    }

    /// `TemplateState.gotoEnd`.
    pub(super) fn leave_template(&mut self, cx: &mut Context<Self>) {
        let Some(template) = self.templates.pop() else { return };
        let selected = template.find(Spot::SelectionStart).zip(template.find(Spot::SelectionEnd));
        // Around a selection without a place to end at the caret stays.
        let is_kept = template.rules.is_some() && template.find(Spot::End).is_none();
        match selected {
            Some((start, end)) => self.select_place(start.start..end.start, cx),
            None if is_kept => cx.notify(),
            None => self.select_place(template.end()..template.end(), cx),
        }
    }

    /// The keys of a template (`NextTemplateVariable`, `PreviousTemplateVariable` and Escape); whether
    /// the action was one.
    pub(super) fn template_action(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        let is_inside = self.is_in_variable();
        let Some(template) = self.templates.last_mut() else { return false };
        match id {
            "EditorTab" | "EditorEnter" | "NextTemplateVariable" if is_inside => {
                self.next_variable(cx);
                true
            }
            "EditorUnindentSelection" | "PreviousTemplateVariable" if is_inside => {
                if let Some(previous) = template.stop(&self.document, (0..template.current).rev()) {
                    template.current = previous;
                    self.focus_variable(cx);
                }
                true
            }
            // `EscapeHandler`: the selection goes first.
            "EditorEscape" => {
                if self.anchor.take().is_none() {
                    self.templates.pop();
                }
                cx.notify();
                true
            }
            _ => false,
        }
    }

    /// `considerNextTabOnLookupItemSelected`: what was chosen from the list is all there is to say.
    pub(super) fn leave_choice(&mut self, cx: &mut Context<Self>) {
        let place = self.templates.last().map(Template::current_place);
        if place.is_some_and(|place| !place.is_empty() && place.end == self.caret_offset()) {
            self.next_variable(cx);
        }
    }

    pub(super) fn templates_changed(&mut self, start: usize, end: usize, inserted: usize) {
        let parts = self.parts_changed.take().unwrap_or_else(|| vec![(start, end, inserted)]);
        // From the last, as each leaves those before it where they are.
        self.templates.retain_mut(|template| parts.iter().rev().all(|(start, end, inserted)| template.changed(*start, *end, *inserted)));
    }

    /// Before an edit: one made with the caret elsewhere ends the template (`myDocumentChangesTerminateTemplate`), as do
    /// Backspace before its place and Delete after it.
    pub(super) fn before_template_edit(&mut self, start: usize, end: usize, typing: bool, cx: &mut Context<Self>) {
        let (caret, steps, inside) = (self.caret_offset(), self.undo.len(), self.is_in_variable());
        let Some(template) = self.templates.last_mut() else { return };
        let place = template.current_place();
        let erases = self.anchor.is_none() && start < end && (end == caret && caret == place.start || start == caret && caret == place.end);
        if !inside || erases {
            self.templates.clear();
            return cx.notify();
        }
        template.known.entry(steps).or_insert_with(|| template.places.clone());
        template.typed.insert(template.current);
        if !template.has_followers() {
            return;
        }
        // `CommandProcessor` groups consecutive typing.
        let goes_on = |run: &Run| typing && run.typing && start == end && steps == run.steps + 1 && run.caret == self.caret;
        if !template.run.as_ref().is_some_and(goes_on) {
            template.run = Some(Run {
                steps,
                before: self.document.clone(),
                caret_before: self.caret,
                anchor_before: self.anchor,
                first: start,
                rest: self.document.len_chars() - end,
                typing,
                caret: self.caret,
            });
        }
        if let Some(last) = self.undo.last_mut() {
            last.typing = false;
        }
    }

    /// After an edit: the variable's other places say the same, and what is made of it follows (`calcResults`).
    pub(super) fn after_template_edit(&mut self, cx: &mut Context<Self>) {
        let Some(template) = self.templates.last_mut() else { return };
        let changes = template.changes(&self.document, true);
        if !changes.is_empty()
            && let Some(run) = template.run.take()
        {
            let run = self.write_changes(run, changes, cx);
            if let Some(template) = self.templates.last_mut() {
                template.run = Some(run);
            }
        }
        self.note_places();
    }

    /// Writes the texts of places, as one step to undo with what came before.
    fn write_changes(&mut self, mut run: Run, changes: Vec<(usize, String)>, cx: &mut Context<Self>) -> Run {
        let Some(template) = self.templates.last() else { return run };
        let place = template.current_place();
        let edits: Vec<_> = changes.iter().map(|(index, text)| (template.places.segments[*index].clone(), text.clone())).collect();
        let first = edits.first().map_or(place.start, |(first, _)| first.start.min(place.start));
        let caret = offset_after(self.char_index(self.caret), &edits);
        let anchor = self.anchor.map(|anchor| offset_after(self.char_index(anchor), &edits));
        self.without_scrolling(|this| {
            for ((index, text), (place, _)) in changes.iter().zip(&edits).rev() {
                if let Some(template) = this.templates.last_mut() {
                    template.writing = Some(*index);
                }
                this.apply(place.start, place.end, text, None, cx);
            }
        });
        self.caret = self.position_of(caret);
        self.anchor = anchor.map(|anchor| self.position_of(anchor)).filter(|anchor| *anchor != self.caret);
        if let Some(template) = self.templates.last_mut() {
            template.writing = None;
            let last = changes.last().map_or(0, |(index, _)| template.places.segments[*index].end);
            run.rest = run.rest.min(self.document.len_chars() - last.max(template.current_place().end));
        }
        run.first = run.first.min(first);
        run.caret = self.caret;
        self.join_steps(run.steps, &run.before, (run.first, run.rest), (run.caret_before, run.anchor_before), (self.caret, self.anchor));
        run
    }

    fn note_places(&mut self) {
        let steps = self.undo.len();
        for template in &mut self.templates {
            template.known.split_off(&steps);
            template.known.insert(steps, template.places.clone());
        }
    }

    /// After a step was undone or done again: the templates are as they were at that step.
    pub(super) fn restore_templates(&mut self, before: Vec<Template>) {
        let steps = self.undo.len();
        if before.iter().any(|template| template.known.contains_key(&steps)) {
            self.templates = before;
            self.templates.retain_mut(|template| {
                let known = template.known.get(&steps).cloned();
                known.map(|places| template.places = places).is_some()
            });
        }
    }

    /// The places to outline: the current one's and the others' (`LIVE_TEMPLATE_ATTRIBUTES` and
    /// `LIVE_TEMPLATE_INACTIVE_SEGMENT`). The place where the caret ends has none, nor has one that says the same as another.
    pub(super) fn template_outlines(&self) -> Vec<(Range<usize>, &'static str)> {
        let renamed = self.renamed_place().map(|place| (place, "LIVE_TEMPLATE_ATTRIBUTES"));
        let Some(template) = self.templates.last() else { return renamed.into_iter().collect() };
        let key = |variable| if variable == template.current { "LIVE_TEMPLATE_ATTRIBUTES" } else { "LIVE_TEMPLATE_INACTIVE_SEGMENT" };
        let place = |variable| Some((template.find(Spot::Variable(variable))?, key(variable)));
        (0..template.variables.len()).filter_map(place).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Part {
        Part::Text(text.into())
    }

    fn stop(index: usize, placeholder: &[Part]) -> Part {
        Part::TabStop { index, placeholder: placeholder.to_vec(), choices: Vec::new() }
    }

    fn variable(name: &str, default: Option<&str>) -> Part {
        Part::Variable { name: name.into(), default: default.map(|default| vec![text(default)]) }
    }

    /// The text with `[variable text]` at its places, `|` where the caret ends.
    fn marked(source: &str, resolve: impl Fn(&str) -> Option<String>) -> String {
        let snippet = Snippet::parse(source, resolve);
        let characters: Vec<char> = snippet.text.chars().collect();
        let (mut marked, mut at) = (String::new(), 0);
        for (variable, range) in &snippet.segments {
            marked.extend(&characters[at..range.start]);
            let inside: String = characters[range.clone()].iter().collect();
            marked += &if let Spot::Variable(variable) = variable { format!("[{variable} {inside}]") } else { "|".into() };
            at = range.end;
        }
        marked.extend(&characters[at..]);
        marked
    }

    #[test]
    fn the_grammar() {
        let parse = Parser::parse;
        assert_eq!(parse("f($1, ${2})$0"), [text("f("), stop(1, &[]), text(", "), stop(2, &[]), text(")"), stop(0, &[])]);
        let choices = vec!["a".to_owned(), "b,c".to_owned(), "d|".to_owned()];
        assert_eq!(parse(r"${1|a,b\,c,d\||}"), [Part::TabStop { index: 1, placeholder: vec![text("a")], choices }]);
        assert_eq!(
            parse("$TM_FILENAME ${X:def} ${Y}"),
            [variable("TM_FILENAME", None), text(" "), variable("X", Some("def")), text(" "), variable("Y", None)]
        );
        assert_eq!(parse("${1:foo(${2:bar})}"), [stop(1, &[text("foo("), stop(2, &[text("bar")]), text(")")])]);
        assert_eq!(parse(r"a\$b\}c\\d"), [text(r"a$b}c\d")]);
        assert_eq!(parse(r"\n"), [text(r"\n")]);
        assert_eq!(parse("${1:open"), [text("${1:open")]);
        assert_eq!(parse("cost $ 5 ${"), [text("cost $ 5 ${")]);
        assert_eq!(parse(r"${1/(.*)/${1:/upcase}/g} ${TM_FILENAME/a\/b/c/}"), [stop(1, &[]), text(" "), variable("TM_FILENAME", None)]);
        assert_eq!(parse("${1/(a)/${1:+x/y}/}!"), [stop(1, &[]), text("!")]);
        assert_eq!(parse("}"), [text("}")]);
        assert_eq!(parse("${1:a ${2:b} ${3:c"), [text("${1:a "), stop(2, &[text("b")]), text(" ${3:c")]);
        let unclosed = "${1:".repeat(10_000);
        assert_eq!(parse(&unclosed), [text(&unclosed)]);
    }

    #[test]
    fn the_places() {
        let unknown = |_: &str| None;
        assert_eq!(marked("${2:b} ${1:a} $2 $0;", unknown), "[1 b] [0 a] [1 b] |;");
        assert_eq!(marked("${1:foo(${2:bar})} ${3|x,y|}", unknown), "[0 foo(bar)] [1 x]|");
        assert_eq!(marked("$1 ${1:a}", unknown), "[0 a] [0 a]|");
        assert_eq!(marked("foo($0)", unknown), "foo(|)");
        assert_eq!(marked("${0:x}", unknown), "x|");
        assert_eq!(marked("let $0var_name = 1;", unknown), "let |var_name = 1;");
        let known = |name: &str| match name {
            "TM_FILENAME" => Some("é.kt".to_owned()),
            "TM_SELECTED_TEXT" => Some(String::new()),
            _ => None,
        };
        assert_eq!(marked("$TM_FILENAME ${TM_SELECTED_TEXT:${1:sel}} $UNKNOWN $1", known), "é.kt [0 sel] [1 UNKNOWN] [0 sel]|");
        assert_eq!(marked("${1:$TM_SELECTED_TEXT} ${2:${TM_SELECTED_TEXT:dflt}}", known), "[0 ] [1 dflt]|");
    }

    #[test]
    fn a_template_follows_the_text() {
        // "f(a, b, a)", from 10.
        let mut template = Template::new(10, &Snippet::parse("f(${1:a}, ${2:b}, $1)", |_| None));
        let places = |template: &Template| template.places.segments.iter().map(|place| (place.start, place.end)).collect::<Vec<_>>();
        assert!(template.changed(12, 13, 3));
        assert_eq!((template.places.range.clone(), places(&template)), (10..22, vec![(12, 15), (17, 18), (20, 21), (22, 22)]));
        assert!(template.changed(15, 15, 1));
        assert_eq!(places(&template), [(12, 16), (18, 19), (21, 22), (23, 23)]);
        assert!(template.changed(0, 0, 5));
        assert_eq!(places(&template), [(17, 21), (23, 24), (26, 27), (28, 28)]);
        assert!(template.changed(40, 41, 0));
        assert!(template.changed(22, 23, 0));
        assert_eq!(places(&template), [(17, 21), (22, 23), (25, 26), (27, 27)]);
        assert!(!template.changed(20, 22, 0));
        // Places without text beside each other.
        let mut template = Template::new(0, &Snippet::parse("$1$1$2", |_| None));
        assert!(template.changed(0, 0, 1));
        assert_eq!(places(&template), [(0, 1), (1, 1), (1, 1), (1, 1)]);
        template.writing = Some(1);
        assert!(template.changed(1, 1, 1));
        assert_eq!(places(&template), [(0, 1), (1, 2), (2, 2), (2, 2)]);
    }
}
