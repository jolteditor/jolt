// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/unwrap/UnwrapHandler.java
// - platform/lang-impl/src/com/intellij/codeInsight/unwrap/RangeSplitter.java

//! Unwrap/Remove: what the syntax tree says can go around the caret, as changes of the text.

use std::ops::Range;

use jolt_syntax::Part;

use crate::Document;
use crate::statement_moving::blanks;

/// Ranges and places are of characters.
#[derive(Debug, Clone, PartialEq)]
pub struct Unwrapping {
    pub name: String,
    /// What goes, and what stays of the same.
    pub removed: Vec<Range<usize>>,
    pub kept: Vec<Range<usize>>,
    pub range: Range<usize>,
    pub text: String,
    /// Where the caret goes, and what stayed, in the text after.
    pub caret: usize,
    pub shown: Vec<Range<usize>>,
}

/// `RangeSplitter.split`.
fn split(whole: Range<usize>, dividers: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut found = vec![whole];
    for divider in dividers {
        let apart = |range: Range<usize>| {
            if divider.start < range.start || range.end < divider.end {
                return vec![range];
            }
            [range.start..divider.start, divider.end..range.end].into_iter().filter(|range| !range.is_empty()).collect()
        };
        found = found.into_iter().flat_map(apart).collect();
    }
    found
}

/// A text that gets built, with where the characters of the old one go.
#[derive(Default)]
pub(crate) struct Built {
    pub text: String,
    pub length: usize,
    /// Pieces of the old text and where each is now.
    pieces: Vec<(Range<usize>, usize)>,
}

impl Built {
    pub(crate) fn push(&mut self, text: &str) {
        self.text.push_str(text);
        self.length += text.chars().count();
    }

    fn keep(&mut self, doc: &Document, range: Range<usize>) {
        self.pieces.push((range.clone(), self.length));
        self.push(&doc.text(range.start, range.end));
    }

    /// The lines of a part, with the indentation `from` of its first line replaced by `to`.
    pub(crate) fn part(&mut self, doc: &Document, range: Range<usize>, from: &str, to: &str) {
        let first = doc.position_of(range.start).0;
        for line in first..=doc.position_of(range.end).0 {
            let start = doc.char_index(line, 0);
            let end = range.end.min(start + doc.line_len(line));
            if line == first {
                self.keep(doc, range.start..end);
                continue;
            }
            self.push("\n");
            let text = doc.line(line);
            let own = blanks(&text);
            let is_in_literal = doc.literals(start..start + 1).iter().any(|(literal, _)| literal.start < start && start < literal.end);
            let is_comment = is_in_literal && text.trim_start().starts_with('*');
            match own.strip_prefix(from) {
                Some(rest) if !is_in_literal || is_comment => {
                    if start + own.chars().count() < end {
                        self.push(to);
                        self.push(rest);
                    }
                    self.keep(doc, (start + own.chars().count()).min(end)..end);
                }
                _ => self.keep(doc, start..end),
            }
        }
    }
}

/// The indentation of the line with `at`.
pub(crate) fn indent_at(doc: &Document, at: usize) -> String {
    blanks(&doc.line(doc.position_of(at).0)).to_owned()
}

/// What can be done at `caret`, from the innermost out; a selection from `anchor` to it counts.
pub fn unwrappings(doc: &Document, caret: usize, anchor: Option<usize>) -> Vec<Unwrapping> {
    doc.parse(Some(crate::statement_moving::PARSE_BUDGET));
    let Some(syntax) = doc.syntax() else { return Vec::new() };
    let rope = doc.rope();
    let chars = |range: &Range<usize>| rope.byte_to_char(range.start)..rope.byte_to_char(range.end);
    let found = syntax.unwrappings(rope, rope.char_to_byte(caret), anchor.map(|anchor| rope.char_to_byte(anchor)));
    let resolved = found.into_iter().map(|found| {
        let kept: Vec<_> = found.parts.iter().map(|part| chars(&part.range)).collect();
        let removed = split(chars(&found.whole), &kept);
        let mut range = chars(&found.from);
        let indent = indent_at(doc, range.start);
        let mut built = Built::default();
        let level = doc.indent_style();
        let inner =
            if found.in_braces { format!("{indent}{}", if level.1 { "\t".into() } else { " ".repeat(level.0) }) } else { indent.clone() };
        if found.in_braces {
            built.push("{");
        }
        let mut shown = Vec::new();
        for (index, (Part { end, .. }, kept)) in found.parts.iter().zip(&kept).enumerate() {
            if index > 0 || found.in_braces {
                built.push("\n");
                built.push(&inner);
            }
            let start = built.length;
            let own = indent_at(doc, kept.start);
            let mut from = kept.start;
            for (cut, instead) in &found.cuts {
                let mut cut = chars(cut);
                if cut.start < kept.start || kept.end < cut.end {
                    continue;
                }
                let (line, column) = doc.position_of(cut.start);
                let is_alone = |line: String| line.trim().chars().count() == cut.len();
                if line > 0 && instead.is_empty() && kept.start + column < cut.start && is_alone(doc.line(line).to_string()) {
                    cut.start -= column + 1;
                }
                built.part(doc, from..cut.start, &own, &inner);
                built.push(instead);
                from = cut.end;
            }
            built.part(doc, from..kept.end, &own, &inner);
            shown.push(start..built.length);
            built.push(end);
        }
        if found.in_braces {
            built.push("\n");
            built.push(&indent);
            built.push("}");
        }
        let mut caret_stays = true;
        if built.text.is_empty() {
            // Its lines go if nothing else is on them.
            let (first, last) = (doc.position_of(range.start), doc.position_of(range.end));
            let is_alone = doc.text(range.start - first.1, range.start).trim().is_empty()
                && doc.text(range.end, range.end + doc.line_len(last.0) - last.1).trim().is_empty();
            if is_alone && last.0 + 1 < doc.line_count() {
                caret_stays = false;
                range = range.start - first.1..doc.char_index(last.0 + 1, 0);
            }
        }
        let within = built.pieces.iter().find(|(piece, _)| piece.start <= caret && caret <= piece.end);
        let caret = match within {
            Some((piece, now)) => range.start + now + caret - piece.start,
            None if caret < range.start => caret,
            None if caret > range.end => caret + built.length - range.len(),
            None if built.length > 0 || caret_stays => range.start + built.length,
            // What is after it.
            None => {
                let rest = doc.text(range.end, doc.len_chars().min(range.end + 1000));
                range.start + built.length + rest.chars().take_while(|char| char.is_whitespace()).count() % (rest.chars().count() + 1)
            }
        };
        let shown = shown.into_iter().map(|shown| range.start + shown.start..range.start + shown.end).collect();
        Unwrapping { name: found.name, removed, kept, range, text: built.text, caret, shown }
    });
    resolved.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the options at `|` are called, and the text and caret after each of `after`.
    #[track_caller]
    fn check(file: &str, before: &str, names: &[&str], after: &[(usize, &str)]) {
        let caret = before.split('|').next().unwrap_or_default().chars().count();
        let mut doc = Document::from_text(&before.replacen('|', "", 1));
        doc.set_language(jolt_util::machine_path::MachinePath::new(file));
        doc.parse(None);
        let found = unwrappings(&doc, caret, None);
        assert_eq!(found.iter().map(|option| option.name.as_str()).collect::<Vec<_>>(), names);
        for (option, text) in after {
            let option = &found[*option];
            let mut changed = doc.clone();
            changed.replace(option.range.start, option.range.end, &option.text);
            changed.replace(option.caret, option.caret, "|");
            assert_eq!(&changed.rope().to_string(), text);
        }
    }

    #[test]
    fn java() {
        check(
            "A.java",
            "class A {\n    void f() {\n        if (a) {\n            b();\n        } else {\n            foo(x ? 1 : y|);\n            c();\n        }\n    }\n}\n",
            &["Unwrap 'x ? 1 : y'", "Unwrap 'else...'", "Remove 'else...'"],
            &[
                (
                    0,
                    "class A {\n    void f() {\n        if (a) {\n            b();\n        } else {\n            x ? 1 : y|;\n            c();\n        }\n    }\n}\n",
                ),
                (1, "class A {\n    void f() {\n        foo(x ? 1 : y|);\n        c();\n    }\n}\n"),
                (2, "class A {\n    void f() {\n        if (a) {\n            b();\n        }|\n    }\n}\n"),
            ],
        );
        check(
            "A.java",
            "class A {\n    void f() {\n        switch (a) {\n            case 1:\n                b|();\n            case 2: {\n                if (c) break;\n                break;\n            }\n        }\n    }\n}\n",
            &["Unwrap 'switch' statement"],
            &[(0, "class A {\n    void f() {\n        b|();\n        if (c) {}\n    }\n}\n")],
        );
        check(
            "A.java",
            "class A {\n    void f() {\n        try (R r = g()) {\n            b();\n        } catch (E e) {\n            c|();\n        }\n    }\n}\n",
            &["Remove 'catch...'", "Unwrap 'try...'"],
            &[(1, "class A {\n    void f() {\n        R r = g();\n        b();|\n    }\n}\n")],
        );
    }

    #[test]
    fn rust() {
        let loops = "fn f() {\n    if a {\n        b|();\n        c()\n    } else {\n        d();\n    }\n    e();\n}\n";
        check("a.rs", loops, &["Unwrap 'if...'"], &[(0, "fn f() {\n    b|();\n    c();\n    e();\n}\n")]);
        let value = "fn f() {\n    let x = if a { Some(b|) } else { c };\n}\n";
        let after = [(0, "fn f() {\n    let x = if a { b| } else { c };\n}\n"), (1, "fn f() {\n    let x = Some(b|);\n}\n")];
        check("a.rs", value, &["Unwrap 'b'", "Unwrap 'if...'"], &after);
        let arm = "fn f() {\n    match x {\n        Some(y) => {\n            g|();\n        }\n        None => return,\n    }\n}\n";
        check("a.rs", arm, &["Unwrap 'match...'"], &[(0, "fn f() {\n    g|();\n}\n")]);
    }

    #[test]
    fn other_languages() {
        let go = "func f() {\n\tif err := b(); err != nil {\n\t\treturn| err\n\t}\n}\n";
        check("a.go", go, &["Unwrap 'if...'"], &[(0, "func f() {\n\terr := b()\n\treturn| err\n}\n")]);
        let python = "if a:\n    b()\nelif c:\n    # d\n    e|()\nelse:\n    g()\n";
        let after = [(0, "# d\ne|()\n"), (1, "if a:\n    b()|\nelse:\n    g()\n")];
        check("a.py", python, &["Unwrap elif\u{2026}", "Remove elif\u{2026}"], &after);
        let html = "<div>\n    <p>\n        a <b>c|</b>\n    </p>\n</div>\n";
        let names = ["Remove enclosing tag: b", "Remove enclosing tag: p", "Remove enclosing tag: div"];
        let after = [(0, "<div>\n    <p>\n        a c|\n    </p>\n</div>\n"), (1, "<div>\n    a <b>c|</b>\n</div>\n")];
        check("a.html", html, &names, &after);
        let script = "if (a)\n    for (let i = 0; i < 1; i++) {\n        b|();\n        c();\n    }\n";
        let after = [
            (0, "if (a)\n    {\n        let i = 0;\n        b|();\n        c();\n    }\n"),
            (1, "for (let i = 0; i < 1; i++) {\n    b|();\n    c();\n}\n"),
        ];
        check("a.js", script, &["Unwrap 'for...'", "Unwrap 'if...'"], &after);
        check("a.json", "{\"a\": |1}", &[], &[]);
    }

    #[test]
    fn a_range_without_others() {
        assert_eq!(split(0..10, &[2..4, 6..10]), [0..2, 4..6]);
        assert_eq!(split(0..10, &[]), [0..10]);
    }
}
