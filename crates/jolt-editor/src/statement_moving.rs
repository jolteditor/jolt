// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/moveUpDown/MoveStatementHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/moveUpDown/MoverWrapper.java
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/moveLeftRight/MoveElementLeftRightActionHandler.java

//! Move Statement and Move Element: what the syntax tree says to move, as a change of the text.

use std::ops::Range;

use jolt_syntax::{Between, Indent, Moved, Movement};

use crate::editor::caret_state::CaretState;
use crate::line_actions::{Replacement, line_end, lines, separator, transform};
use crate::{Document, Position};

pub(crate) const PARSE_BUDGET: std::time::Duration = std::time::Duration::from_millis(100);

pub(crate) struct Change {
    replacement: Replacement,
    places: Places,
}

/// Where each line of a change goes: for the line `first + i`, the new line and how many columns it gets.
pub(crate) struct Places {
    first: usize,
    lines: Vec<(usize, isize)>,
}

impl Change {
    pub fn into_parts(self) -> (Replacement, Places) {
        (self.replacement, self.places)
    }
}

impl Places {
    /// Where a position in the changed lines goes.
    pub fn moved(&self, at: Position) -> Position {
        let Some((line, columns)) = at.line.checked_sub(self.first).and_then(|index| self.lines.get(index)) else { return at };
        Position { line: *line, column: at.column.saturating_add_signed(*columns) }
    }
}

pub(crate) fn blanks(line: &str) -> &str {
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// The lines `range` as they are after `edits`, with the indentation of the first one replaced.
fn taken(doc: &Document, range: Range<usize>, moved: &Moved, indent: Option<Indent>) -> Vec<(usize, String, isize)> {
    let rope = doc.rope();
    let own = doc.line(range.start);
    let own = blanks(&own).to_owned();
    let indent = indent.map(|indent| {
        let (line, deeper) = match indent {
            Indent::Like(line) => (line, false),
            Indent::Deeper(line) => (line, true),
        };
        let line = doc.line(line);
        let like = blanks(&line);
        let (level, tabs) = doc.indent_style();
        let tabs = if like.is_empty() { tabs } else { like.starts_with('\t') };
        let level = if tabs { "\t".to_owned() } else { " ".repeat(level) };
        format!("{like}{}", if deeper { level.as_str() } else { "" })
    });
    let literals = doc.literals(doc.char_index(range.start, 0)..line_end(doc, range.end - 1));
    range
        .map(|line| {
            let start = rope.line_to_byte(line);
            let mut text = doc.line(line);
            for (edit, new) in moved.edits.iter().rev().filter(|(edit, _)| rope.byte_to_line(edit.start) == line) {
                text.replace_range(edit.start - start..edit.end - start, new);
            }
            let offset = doc.char_index(line, 0);
            let in_literal = literals.iter().any(|(literal, _)| literal.start < offset && offset < literal.end);
            let had = blanks(&text).chars().count();
            if let Some(indent) = indent.as_ref().filter(|_| !in_literal && !text.trim().is_empty()) {
                // Other lines keep what they have more than the first.
                let rest = text.strip_prefix(&own).unwrap_or(text.trim_start_matches([' ', '\t']));
                text = format!("{indent}{rest}");
            }
            let columns = blanks(&text).chars().count() as isize - had as isize;
            (line, text, columns)
        })
        .collect()
}

/// `surroundWithCodeBlock`, then the move into the block.
fn surrounded(
    doc: &Document,
    edits: [(usize, &str); 2],
    caret: Position,
    selection: Option<(Position, Position)>,
    down: bool,
) -> Option<Change> {
    let [(open, brace), (close, end)] = edits.map(|(byte, text)| (doc.rope().byte_to_char(byte), text));
    let header = doc.position_of(open).0;
    let mut after = doc.clone();
    let line = doc.line(header);
    after.replace(close, close, &format!("{}{}{end}", separator(doc, header), blanks(&line)));
    after.replace(open, open, brace);
    after.parse(Some(PARSE_BUDGET));
    // What is after the block is a line further down.
    let to = |at: Position| if at.line > doc.position_of(close).0 { Position { line: at.line + 1, ..at } } else { at };
    let mut change = change(&after, to(caret), selection.map(|(a, b)| (to(a), to(b))), down)?;
    let own = &mut change.replacement;
    let tail = (after.len_chars() - own.end).min(doc.len_chars() - close);
    let start = own.start.min(open);
    let mut whole = after;
    whole.replace(own.start, own.end, &own.text);
    (own.start, own.end) = (start, doc.len_chars() - tail);
    own.text = whole.text(start, whole.len_chars() - tail);
    change.places.lines.clear();
    Some(change)
}

pub(crate) fn change(doc: &Document, caret: Position, selection: Option<(Position, Position)>, down: bool) -> Option<Change> {
    let (from, to) = lines(selection.unwrap_or((caret, caret)));
    let selected = selection.map(|_| selected_bytes(doc, caret, selection));
    let moved = match doc.syntax().and_then(|syntax| syntax.statement_movement(doc.rope(), from..to + 1, selected, down)) {
        Some(Movement::Prohibited) => return None,
        Some(Movement::Surround(edits)) => return surrounded(doc, edits, caret, selection, down),
        Some(Movement::Lines(moved)) => moved,
        None => {
            // `LineMover`.
            let replacement = transform(doc, caret, selection, if down { "MoveLineDown" } else { "MoveLineUp" })?;
            let (first, last) = if down { (from, to + 1) } else { (from - 1, to) };
            let place = |line| match (down, line) {
                (true, line) if line == last => first,
                (true, line) => line + 1,
                (false, line) if line == first => last,
                (false, line) => line - 1,
            };
            let lines = (first..=last).map(|line| (place(line), 0)).collect();
            return Some(Change { replacement, places: Places { first, lines } });
        }
    };
    let own = taken(doc, moved.own.clone(), &moved, moved.indent);
    let other = if moved.other.is_empty() { Vec::new() } else { taken(doc, moved.other.clone(), &moved, moved.other_indent) };
    let between = if down { moved.own.end..moved.other.start } else { moved.other.end..moved.own.start };
    let between = match moved.between {
        Between::Stays if !between.is_empty() => taken(doc, between, &moved, None),
        Between::Stays | Between::Goes => Vec::new(),
        Between::Blank => vec![(usize::MAX, String::new(), 0)],
    };
    let pass = moved.leaves_pass.then(|| {
        let line = doc.line(moved.own.start);
        (usize::MAX, format!("{}pass", blanks(&line)), 0)
    });
    let mut first = moved.own.start.min(moved.other.start);
    let mut end = moved.own.end.max(moved.other.end);
    if let Some(removed) = moved.removed {
        first = first.min(removed);
        end = end.max(removed + 1);
    }
    // An element that is the last one now, or isn't any more.
    let edited = moved.edits.iter().map(|(range, _)| doc.rope().byte_to_line(range.start));
    let (start, stop) = edited.fold((first, end), |(start, stop), line| (start.min(line), stop.max(line + 1)));
    let rest = |lines: Range<usize>| if lines.is_empty() { Vec::new() } else { taken(doc, lines, &moved, None) };
    let (before, behind) = (rest(start..first), rest(end..stop));
    (first, end) = (start, stop);
    let new: Vec<_> = if down {
        pass.into_iter().chain(other).chain(between).chain(own).collect()
    } else {
        own.into_iter().chain(between).chain(other).chain(pass).collect()
    };
    let new: Vec<_> = before.into_iter().chain(new).chain(behind).collect();
    let mut places: Vec<_> = (first..end).map(|line| (line, 0)).collect();
    let mut text = String::new();
    for (index, (line, row, columns)) in new.iter().enumerate() {
        if index > 0 {
            // The line breaks stay, for a last line without one.
            let at = (first + index - 1).min(end - 1);
            let at = if at + 1 < doc.line_count() { at } else { at.saturating_sub(1) };
            text.push_str(&if doc.line_count() > 1 { separator(doc, at) } else { "\n".to_owned() });
        }
        text.push_str(row);
        if let Some(place) = line.checked_sub(first).and_then(|line| places.get_mut(line)) {
            *place = (first + index, *columns);
        }
    }
    let mut change = Change {
        replacement: Replacement { start: doc.char_index(first, 0), end: line_end(doc, end - 1), text, after: CaretState::at(caret) },
        places: Places { first, lines: places },
    };
    let count = doc.line_count() + new.len() - (end - first);
    // Relative to the lines that move.
    let place = |at: Position| {
        if at.line >= moved.own.end {
            // The start of the line after them, or their end where there is none now.
            let last = change.places.moved(Position { line: moved.own.end - 1, column: 0 }).line;
            return match new.get(last - first) {
                Some((_, row, _)) if last + 1 == count => Position { line: last, column: row.chars().count() },
                _ => Position { line: last + 1, column: at.column },
            };
        }
        let to = change.places.moved(at);
        // Whole lines stay selected from their start.
        if selection.is_some() && at.column == 0 { Position { column: 0, ..to } } else { to }
    };
    let after = state(caret, selection).moved(place);
    change.replacement.after = after;
    Some(change)
}

fn state(caret: Position, selection: Option<(Position, Position)>) -> CaretState {
    selection.map_or(CaretState::at(caret), |selection| CaretState::selecting(selection, caret))
}

/// The bytes selected, or where the caret is.
fn selected_bytes(doc: &Document, caret: Position, selection: Option<(Position, Position)>) -> Range<usize> {
    let byte = |at: Position| doc.rope().char_to_byte(doc.char_index(at.line, at.column));
    selection.map_or(byte(caret)..byte(caret), |(a, b)| byte(a)..byte(b))
}

/// `isEnabledForCaret`.
pub(crate) fn has_elements(doc: &Document, caret: Position, selection: Option<(Position, Position)>) -> bool {
    doc.syntax().is_some_and(|syntax| syntax.movable_elements(selected_bytes(doc, caret, selection)).is_some())
}

/// Where the element at a caret goes, and what of it is selected.
pub(crate) fn element_change(doc: &Document, caret: Position, selection: Option<(Position, Position)>, left: bool) -> Option<Replacement> {
    let selected = selected_bytes(doc, caret, selection);
    let elements = doc.syntax()?.movable_elements(selected.clone())?;
    let (own, other) = jolt_syntax::element_movement(&elements, &selected, left)?;
    let to_chars = |range: Range<usize>| doc.rope().byte_to_char(range.start)..doc.rope().byte_to_char(range.end);
    let (own, other) = (to_chars(own), to_chars(other));
    let (first, second) = if left { (&other, &own) } else { (&own, &other) };
    let text = doc.text(second.start, second.end) + &doc.text(first.end, second.start) + &doc.text(first.start, first.end);
    let start = if left { first.start } else { second.end - own.len() };
    let mut after = doc.rope().clone();
    after.remove(first.start..second.end);
    after.insert(first.start, &text);
    let place = |at: Position| {
        let offset = start + doc.char_index(at.line, at.column).clamp(own.start, own.end) - own.start;
        let line = after.char_to_line(offset);
        Position { line, column: offset - after.line_to_char(line) }
    };
    Some(Replacement { start: first.start, end: second.end, text, after: state(caret, selection).moved(place) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elements_change_places() {
        let check = |name: &str, left: &str, right: &str| {
            assert_eq!(with(name, left, |doc, caret, selection| element_change(doc, caret, selection, false)), right, "right");
            assert_eq!(with(name, right, |doc, caret, selection| element_change(doc, caret, selection, true)), left, "left");
        };
        check("a.rs", "fn f(a|: u8, b: B<C, D>) {}", "fn f(b: B<C, D>, a|: u8) {}");
        check("a.rs", "fn f(b: B<C|, D>) {}", "fn f(b: B<D, C|>) {}");
        check("a.go", "package a\nvar x = a| + g(1) + c\n", "package a\nvar x = g(1) + a| + c\n");
        check("a.py", "f(|a, b|, c=1)\n", "f(c=1, |a, b|)\n");
        check("a.html", "<p a|=\"1\" b>x</p>", "<p b a|=\"1\">x</p>");
        check("a.java", "class A { private| static int a, b; }", "class A { static private| int a, b; }");
        check("a.java", "class A { int a|, b; }", "class A { int b, a|; }");
        // Not out of the list, and only where there is one.
        assert_eq!(
            with("a.rs", "fn f(a|: u8, b: u8) {}", |doc, caret, selection| element_change(doc, caret, selection, true)),
            "fn f(a|: u8, b: u8) {}"
        );
        assert_eq!(
            with("a.rs", "fn f|(a: u8, b: u8) {}", |doc, caret, selection| element_change(doc, caret, selection, true)),
            "fn f|(a: u8, b: u8) {}"
        );
    }

    /// With the caret, or a selection, between `|`.
    fn moved(name: &str, text: &str, down: bool) -> String {
        with(name, text, |doc, caret, selection| change(doc, caret, selection, down).map(|change| change.replacement))
    }

    fn with(name: &str, text: &str, change: impl Fn(&Document, Position, Option<(Position, Position)>) -> Option<Replacement>) -> String {
        let mut doc = Document::from_text(&text.replace('|', ""));
        doc.set_language(jolt_util::machine_path::MachinePath::new(name));
        doc.parse(None);
        let marks: Vec<_> = text.chars().enumerate().filter(|(_, c)| *c == '|').map(|(index, _)| index).collect();
        let at = |offset| {
            let (line, column) = doc.position_of(offset);
            Position { line, column }
        };
        let start = at(marks[0]);
        let end = marks.get(1).map_or(start, |end| at(end - 1));
        let Some(change) = change(&doc, end, (start != end).then_some((start, end))) else { return text.to_owned() };
        let Replacement { start, end, text, after } = change;
        doc.replace(start, end, &text);
        let mut result: Vec<_> = doc.rope().chars().collect();
        let mut marks: Vec<_> = [after.lead, after.caret].map(|at| doc.char_index(at.line, at.column)).to_vec();
        marks.sort();
        marks.dedup();
        for mark in marks.into_iter().rev() {
            result.insert(mark, '|');
        }
        result.into_iter().collect()
    }

    /// Down from the one to the other, and up again.
    #[track_caller]
    fn check(name: &str, upper: &str, lower: &str) {
        assert_eq!(moved(name, upper, true), lower, "down");
        assert_eq!(moved(name, lower, false), upper, "up");
    }

    #[track_caller]
    fn stays(name: &str, text: &str, down: bool) {
        assert_eq!(moved(name, text, down), text);
    }

    #[test]
    fn statements_pass_each_other() {
        check("a.rs", "fn f() {\n    a|(\n        1,\n    );\n    b();\n}\n", "fn f() {\n    b();\n    a|(\n        1,\n    );\n}\n");
        check("a.go", "package a\n\nfunc f() {\n\ta|()\n\tb()\n}\n", "package a\n\nfunc f() {\n\tb()\n\ta|()\n}\n");
        check("a.java", "class A {\n  void f() {\n    |a();\n    b();\n  }\n}\n", "class A {\n  void f() {\n    b();\n    |a();\n  }\n}\n");
        // Blank lines one at a time.
        check("a.rs", "fn f() {\n    a|();\n\n    b();\n}\n", "fn f() {\n\n    a|();\n    b();\n}\n");
        // The function's end is the end.
        stays("a.rs", "fn f() {\n    a|();\n}\n\nfn g() {\n    b();\n}\n", true);
        // A semicolon alone, after a statement that isn't its own.
        check("a.rs", "fn f() {\n    a();\n    ;|\n    b();\n}\n", "fn f() {\n    a();\n    b();\n    ;|\n}\n");
        // The line that is selected is the last one then, without a line break.
        assert_eq!(moved("a.py", "|a()\n|b()", true), "b()\n|a()|");
    }

    #[test]
    fn statements_go_in_and_out_of_blocks() {
        check(
            "a.rs",
            "fn f() {\n    a|(\"\n\");\n    if x {\n        b();\n    } else {\n        c();\n    }\n}\n",
            "fn f() {\n    if x {\n        a|(\"\n\");\n        b();\n    } else {\n        c();\n    }\n}\n",
        );
        check(
            "a.go",
            "package a\n\nfunc f() {\n\tif x {\n\t\ta|()\n\t} else {\n\t}\n}\n",
            "package a\n\nfunc f() {\n\tif x {\n\t} else {\n\t\ta|()\n\t}\n}\n",
        );
        check(
            "a.js",
            "switch (x) {\n  case 1:\n    a|();\n  default:\n    b();\n}\n",
            "switch (x) {\n  case 1:\n  default:\n    a|();\n    b();\n}\n",
        );
        // A branch gets its braces.
        assert_eq!(moved("a.js", "a|();\nif (b)\n  c();\nd();\n", true), "if (b) {\n  a|();\n  c();\n}\nd();\n");
        assert_eq!(moved("a.js", "if (b)\n  c();\na|();\nd();\n", false), "if (b) {\n  c();\n  a|();\n}\nd();\n");
        // A function in the way is passed.
        check("a.js", "a|();\nfunction f() {\n  b();\n}\n", "function f() {\n  b();\n}\na|();\n");
        // The whole statement from the line of its `else`.
        check(
            "a.rs",
            "fn f() {\n    if x {\n    } |else {\n    }\n    b();\n}\n",
            "fn f() {\n    b();\n    if x {\n    } |else {\n    }\n}\n",
        );
    }

    #[test]
    fn a_blocks_end_moves() {
        check(
            "a.rs",
            "fn f() {\n    if x {\n        a();\n    }|\n    b(\n    );\n}\n",
            "fn f() {\n    if x {\n        a();\n        b(\n        );\n    }|\n}\n",
        );
    }

    #[test]
    fn declarations_keep_their_distance() {
        check(
            "a.rs",
            "/// A\n#[a]\nfn a|() {\n}\n\nstruct B {\n    b: u8,\n}\n",
            "struct B {\n    b: u8,\n}\n\n/// A\n#[a]\nfn a|() {\n}\n",
        );
        // Into and out of an `impl`.
        check(
            "a.rs",
            "fn a() {\n    1\n}|\n\nimpl B {\n    fn b() {}\n}\n",
            "impl B {\n    fn a() {\n        1\n    }|\n    fn b() {}\n}\n",
        );
        stays("a.rs", "impl B {\n    fn b(&self) {|}\n}\n\nfn a() {}\n", true);
        check("a.go", "package a\n\n// B\ntype B| int\n\nfunc c() {\n}\n", "package a\n\nfunc c() {\n}\n\n// B\ntype B| int\n");
    }

    #[test]
    fn commas_stay_between() {
        check("a.rs", "enum A {\n    B|,\n    #[d]\n    C\n}\n", "enum A {\n    #[d]\n    C,\n    B|\n}\n");
        check(
            "a.rs",
            "fn f() {\n    match x {\n        A |=> 1,\n        B => {}\n    }\n}\n",
            "fn f() {\n    match x {\n        B => {}\n        A |=> 1,\n    }\n}\n",
        );
        check("a.json", "{\n  \"a\": 1|,\n  \"b\": 2\n}\n", "{\n  \"b\": 2,\n  \"a\": 1|\n}\n");
        check("a.json", "{\n  \"a\": 1|,\n  \"b\": {\n    \"c\": 2\n  }\n}\n", "{\n  \"b\": {\n    \"a\": 1|,\n    \"c\": 2\n  }\n}\n");
        // From the brace before it.
        check(
            "a.java",
            "class A {\n  void f() {\n    try {\n      a();\n    } catch| (B b) {\n      b();\n    } catch (C c) {\n      c();\n    }\n  }\n}\n",
            "class A {\n  void f() {\n    try {\n      a();\n    } catch (C c) {\n      c();\n    } catch| (B b) {\n      b();\n    }\n  }\n}\n",
        );
        check("a.java", "enum A {\n  B|,\n  C;\n  int x;\n}\n", "enum A {\n  C,\n  B|;\n  int x;\n}\n");
        stays("a.js", "f(a,\n  b|\n);\n", false);
    }

    #[test]
    fn keys_and_items_of_yaml_pass_each_other() {
        check("a.yaml", "a|:\n  b: 1\nc:\n  d: 2\n", "c:\n  d: 2\na|:\n  b: 1\n");
        check("a.yaml", "a:\n  b|:\n    c: 1\n  d:\n    e: 2\nf: 1\n", "a:\n  d:\n    e: 2\n  b|:\n    c: 1\nf: 1\n");
        check("a.yaml", "|- a:\n    b\n  c:\n    d\n- e\n- f\n", "- e\n|- a:\n    b\n  c:\n    d\n- f\n");
        // What several lines are in.
        check("a.yaml", "a:\n  - b: 1\n    |c: 2\n  - d: 3|\n    e: 4\n  - f\n", "a:\n  - f\n  - b: 1\n    |c: 2\n  - d: 3|\n    e: 4\n");
        // A list may stand as deep as its key.
        assert_eq!(moved("a.yaml", "a:\n- b\n- c\nd|: 1\n", false), "d|: 1\na:\n- b\n- c\n");
        assert_eq!(moved("a.yaml", "a:\n- b|\n- c\nd: 1\n", true), "a:\n- c\n- b|\nd: 1\n");
        // Comments that stand deeper are in the key; others go by themselves.
        assert_eq!(moved("a.yaml", "a:\n  b: 1\n  # c\nd|: 2\n", false), "d|: 2\na:\n  b: 1\n  # c\n");
        assert_eq!(moved("a.yaml", "a:\n  b: 1\n\n# c\nd|: 2\n", false), "a:\n  b: 1\n\nd|: 2\n# c\n");
        assert_eq!(moved("a.yaml", "a: 1\n# b|\nc:\n  d: 1\n", true), "a: 1\nc:\n  d: 1\n# b|\n");
        // The lines of a text move alone.
        check("a.yaml", "a: >\n  b|\n  c\n  d\n", "a: >\n  c\n  b|\n  d\n");
    }

    #[test]
    fn python_follows_the_indentation() {
        check("a.py", "a|()\nif x:\n    b()\nelse:\n    c()\n", "if x:\n    a|()\n    b()\nelse:\n    c()\n");
        assert_eq!(moved("a.py", "if x:\n    a|()\nelse:\n    c()\n", true), "if x:\n    pass\nelse:\n    a|()\n    c()\n");
        assert_eq!(moved("a.py", "if x:\n    b()\n    a|()\nc()\n", true), "if x:\n    b()\na|()\nc()\n");
        check("a.py", "class A|:\n    pass\n\n\nclass B:\n    pass\n", "class B:\n    pass\n\n\nclass A|:\n    pass\n");
    }

    #[test]
    fn other_lines_move_by_themselves() {
        check("a.txt", "a|\nb\n", "b\na|\n");
        check("a.rs", "fn f() {\n|\n    a(\n        1,\n    );\n}\n", "fn f() {\n    a(\n|\n        1,\n    );\n}\n");
    }
}
