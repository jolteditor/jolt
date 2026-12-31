// Copyright 2000-2023 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/lang-impl/src/com/intellij/codeInsight/generation/AutoIndentLinesHandler.java in intellij-community.

//! Auto-Indent Lines: gives lines the indentation that belongs to what they are in. How far that is comes from the syntax tree
//! ([`jolt_syntax::LineIndent`]) instead of a formatter.

use std::collections::HashMap;
use std::ops::Range;

use jolt_syntax::{Depth, LineIndent};

use crate::Document;
use crate::settings::SmartKeysSettings;
use crate::smart_keys::{Code, IndentStyle, text_indents};

fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t')
}

/// The blanks a line starts with.
pub(crate) fn blanks(doc: &Document, line: usize) -> String {
    doc.line(line).chars().take_while(|c| is_blank(*c)).collect()
}

/// Whether lines of a document can be indented by what they are in.
pub(crate) fn is_supported(doc: &Document) -> bool {
    doc.syntax().is_some_and(|syntax| !matches!(syntax.language().name, "yaml" | "markdown_inline"))
}

/// A replacement of the lines' blanks, where they change. Comments in the first column can be kept there.
pub(crate) fn indented(
    doc: &Document,
    (lines, keeps_comments): (Range<usize>, bool),
    settings: SmartKeysSettings,
) -> Vec<(Range<usize>, String)> {
    let style = IndentStyle::of(doc, doc.syntax().map(|syntax| syntax.language().typing()));
    indented_as(doc, (lines, keeps_comments), settings, style)
}

/// The blanks an indentation is written as in a document whose lines have `blanks`; none where the code around it is broken.
pub(crate) fn written(doc: &Document, indent: LineIndent, style: &IndentStyle, blanks: impl Fn(usize) -> String) -> Option<String> {
    let rope = doc.rope();
    match indent {
        LineIndent::None => Some(String::new()),
        LineIndent::Unknown => None,
        LineIndent::From { place, depth, spaces } => {
            let columns = match depth {
                Depth::Levels(levels) => levels * style.level,
                Depth::Continued => style.continuation,
            };
            Some(style.deeper(&blanks(rope.byte_to_line(place)), columns + spaces))
        }
        LineIndent::Below(place) => {
            let line = rope.byte_to_line(place);
            let old = self::blanks(doc, line).chars().count();
            let column = rope.byte_to_char(place) - rope.line_to_char(line);
            let before: String = rope.line(line).chars().skip(old).take(column - old).map(|c| if c == '\t' { c } else { ' ' }).collect();
            Some(blanks(line) + &before)
        }
    }
}

/// The same in a style.
pub(crate) fn indented_as(
    doc: &Document,
    (lines, keeps_comments): (Range<usize>, bool),
    settings: SmartKeysSettings,
    style: IndentStyle,
) -> Vec<(Range<usize>, String)> {
    let Some(syntax) = doc.syntax() else { return Vec::new() };
    if syntax.language().name == "markdown" {
        return text_indents(doc, lines);
    }
    let rope = doc.rope();
    let mut changed: HashMap<usize, String> = HashMap::new();
    let mut edits = Vec::new();
    for line in lines.clone() {
        let own = blanks(doc, line);
        let start = doc.char_index(line, 0);
        let text = start + own.chars().count();
        if own.chars().count() == doc.line_len(line) {
            continue;
        }
        let indent = syntax.line_indent(rope, rope.char_to_byte(text), keeps_comments).map(|indent| {
            written(doc, indent, &style, |line| changed.get(&line).cloned().unwrap_or_else(|| blanks(doc, line)))
                .unwrap_or_else(|| Code::new(doc, start..start, settings).indent_of_pasted(start, &own))
        });
        let Some(indent) = indent.filter(|indent| *indent != own) else { continue };
        edits.push((start..text, indent.clone()));
        changed.insert(line, indent);
    }
    edits
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Indents the lines whose indentation is gone.
    #[track_caller]
    fn check(name: &str, text: &str) {
        let bare: String = text.split_inclusive('\n').map(|line| line.trim_start_matches(is_blank)).collect();
        let mut doc = Document::from_text(&bare);
        doc.set_language(jolt_util::machine_path::MachinePath::new(name));
        doc.parse(None);
        let continuation = 4 * doc.syntax().unwrap().language().typing().continuation;
        let style = IndentStyle { level: 4, tabs: text.contains("\n\t"), tab: 4, continuation };
        for (range, indent) in indented_as(&doc, (0..doc.line_count(), false), SmartKeysSettings::default(), style).into_iter().rev() {
            doc.replace(range.start, range.end, &indent);
        }
        assert_eq!(doc.rope().to_string(), text);
    }

    #[test]
    fn blocks_and_what_goes_on() {
        check(
            "a.rs",
            "\
impl A {
    /// Text.
    fn f<T>(
        &self,
        a: u8,
    ) -> u8
    where
        T: B,
    {
        let x = a
            .b(|c| {
                c.d()
            })
            .e();
        match x {
            // Text.
            1 => {}
            2 | 3 if y
                && z =>
            {
                foo(1, Foo {
                    a,
                });
            }
            _ => bar(async {
                1
            })
            .baz(),
        }
    }
}
",
        );
        check(
            "a.go",
            "func f() {\nl:\n\tfor {\n\t\tswitch a {\n\t\tcase 1:\n\t\t\tb()\n\t\tdefault:\n\t\t\tc(\n\t\t\t\td,\n\t\t\t)\n\t\t}\n\t}\n}\n",
        );
        check(
            "A.java",
            "\
class A {
    /**
     * Text.
     */
    @Override
    public void f(int a,
                  int b) {
        if (a)
            b();
        else {
            c(1,
                    2);
        }
        switch (a) {
            case 1:
                run(() -> {
                    d();
                });
                break;
        }
    }
}
",
        );
        check(
            "a.tsx",
            "\
const a = (
    <A
        b={1}
    >
        {c.map(d => (
            <E />
        ))}
    </A>
);
",
        );
        check("a.css", "a,\nb {\n    c: d;\n}\n");
        check("a.sh", "f() {\n    if a; then\n        b\n    else\n        c\n    fi\n}\n");
    }

    #[test]
    fn the_indentation_of_python_stays() {
        let mut doc = Document::from_text("def f():\n    a()\n  b(\nc\n)\n");
        doc.set_language(jolt_util::machine_path::MachinePath::new("a.py"));
        doc.parse(None);
        let edits =
            indented_as(&doc, (0..5, false), SmartKeysSettings::default(), IndentStyle { level: 4, tabs: false, tab: 4, continuation: 4 });
        assert!(edits.iter().all(|(range, _)| doc.position_of(range.start).0 >= 3), "{edits:?}");
    }
}
