// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - java/java-impl/src/com/intellij/codeInsight/template/JavaCodeContextType.java
// - python/python-code-insight/src/com/jetbrains/python/codeInsight/liveTemplates/PythonTemplateContextType.java
// - xml/xml-common/src/com/intellij/codeInsight/template/HtmlTextContextType.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/impl/TemplateManagerImpl.java

//! Where live templates apply. IntelliJ's languages have its contexts; the others have the same ones as Java where they make sense.

use std::ops::Range;
use std::sync::OnceLock;

use jolt_syntax::{CodePlace, PlaceKind};

use crate::Document;
use crate::statement_moving::PARSE_BUDGET;

/// `TemplateContextType`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContextType {
    pub id: &'static str,
    pub name: &'static str,
    pub base: Option<&'static str>,
}

const fn context(id: &'static str, name: &'static str) -> ContextType {
    part(id, name, EVERYWHERE)
}

const fn part(id: &'static str, name: &'static str, base: &'static str) -> ContextType {
    ContextType { id, name, base: Some(base) }
}

/// A language with the parts that Java has.
macro_rules! language {
    ($id:literal, $name:literal) => {
        [
            context($id, $name),
            part(concat!($id, "_STATEMENT"), "Statement", $id),
            part(concat!($id, "_EXPRESSION"), "Expression", $id),
            part(concat!($id, "_DECLARATION"), "Declaration", $id),
            part(concat!($id, "_COMMENT"), "Comment", $id),
            part(concat!($id, "_STRING"), "String", $id),
        ]
    };
}

const OTHERS: [[ContextType; 6]; 7] = [
    language!("C_CPP", "C/C++"),
    language!("C_SHARP", "C#"),
    language!("GO", "Go"),
    language!("JAVASCRIPT", "JavaScript and TypeScript"),
    language!("PHP", "PHP"),
    language!("RUBY", "Ruby"),
    language!("RUST", "Rust"),
];

const OWN: [ContextType; 25] = [
    context("JAVA_CODE", "Java"),
    // In the order that the Java plugin has them in.
    part("JAVA_STATEMENT", "Statement", "JAVA_CODE"),
    part("JAVA_EXPRESSION", "Expression", "JAVA_CODE"),
    part("JAVA_ELSE_PLACE", "'else' position", "JAVA_CODE"),
    part("JAVA_DECLARATION", "Declaration", "JAVA_CODE"),
    part(CLASS_MEMBER, "Declaration inside a normal class without instance 'main' method", "JAVA_CODE"),
    // It should be there only from Java 25 on, but what a project is for isn't known.
    part("JAVA_LANG_IO_STATEMENT", "Statement with available java.lang.IO", "JAVA_CODE"),
    part("JAVA_COMMENT", "Comment", "JAVA_CODE"),
    part("JAVA_STRING", "String", "JAVA_CODE"),
    context("Python", "Python"),
    part("Python_Class", "Class", "Python"),
    part("Python_Top_Level", "Top-level", "Python"),
    context("HTML", "HTML"),
    part("HTML_TEXT", "HTML Text", "HTML"),
    context("XML", "XML"),
    part("XML_TEXT", "XML text", "XML"),
    part("XML_TAG", "XML tag", "XML"),
    part("XSL_TEXT", "XSL Text", "XML"),
    context("SHELL_SCRIPT", "Shell script"),
    context("JSON", "JSON"),
    context("MARKDOWN", "Markdown"),
    context("CSS", "CSS"),
    context("YAML", "YAML"),
    context("TOML", "TOML"),
    ContextType { id: EVERYWHERE, name: "Everywhere", base: None },
];
const CLASS_MEMBER: &str = "JAVA_NORMAL_CLASS_DECLARATION_WITHOUT_INSTANCE_MAIN";
pub const EVERYWHERE: &str = "OTHER";

/// All contexts, each before its parts.
pub fn context_types() -> &'static [ContextType] {
    static ALL: OnceLock<Vec<ContextType>> = OnceLock::new();
    ALL.get_or_init(|| OWN.iter().chain(OTHERS.iter().flatten()).copied().collect())
}

/// Whether a context is Java's or one of a language with the same ones.
pub(super) fn has_parts_of_java(id: &str) -> bool {
    id.starts_with("JAVA_") || OTHERS.iter().flatten().any(|context| context.id == id)
}

/// The language that a template with this context is shown in (`TemplateContextType.createHighlighter`).
pub fn language_of(id: &str) -> Option<&'static str> {
    let languages = [
        ("JAVASCRIPT", "typescript"),
        ("JAVA_", "java"),
        ("Python", "python"),
        ("HTML", "html"),
        ("XML", "xml"),
        ("XSL", "xml"),
        ("SHELL_SCRIPT", "bash"),
        ("JSON", "json"),
        ("MARKDOWN", "markdown"),
        ("CSS", "css"),
        ("YAML", "yaml"),
        ("TOML", "toml"),
        ("C_CPP", "cpp"),
        ("C_SHARP", "c_sharp"),
        ("GO", "go"),
        ("PHP", "php"),
        ("RUBY", "ruby"),
        ("RUST", "rust"),
    ];
    languages.iter().find(|(start, _)| id.starts_with(start)).map(|(_, language)| *language)
}

pub(super) fn base_of(id: &str) -> Option<&'static str> {
    context_types().iter().find(|context| context.id == id)?.base
}

/// The most special contexts of a place (`getDirectlyApplicableContextTypes`). What is around a selection isn't looked at as
/// strictly in Python.
fn contexts(language: &str, place: &CodePlace, surrounds: bool) -> Vec<&'static str> {
    let mut found = with_everywhere(language, place, surrounds);
    // `removeBases`.
    if found.len() > 1 {
        found.retain(|id| *id != EVERYWHERE);
    }
    found
}

fn with_everywhere(language: &str, place: &CodePlace, surrounds: bool) -> Vec<&'static str> {
    use PlaceKind::*;
    let mut found = vec![EVERYWHERE];
    let id = match language {
        "java" => "JAVA",
        "python" => {
            let applies = !matches!(place.kind, Member | Comment | String) && !place.in_parameters;
            if surrounds || applies {
                found.extend(place.in_class.then_some("Python_Class"));
                found.extend((place.is_top_level && place.kind == Statement).then_some("Python_Top_Level"));
                found.extend((found.len() == 1).then_some("Python"));
            }
            return found;
        }
        "html" => {
            found.push(if place.kind == Text { "HTML_TEXT" } else { "HTML" });
            return found;
        }
        "xml" => {
            found.push(if place.kind == Text { "XML_TEXT" } else { "XML" });
            return found;
        }
        "bash" => {
            found.extend((place.kind != Comment).then_some("SHELL_SCRIPT"));
            return found;
        }
        "json" => "JSON",
        "markdown" => "MARKDOWN",
        "css" => "CSS",
        "yaml" => "YAML",
        "toml" => "TOML",
        "rust" => "RUST",
        "go" => "GO",
        "javascript" | "typescript" | "tsx" => "JAVASCRIPT",
        "c" | "cpp" => "C_CPP",
        "c_sharp" => "C_SHARP",
        "php" => "PHP",
        "ruby" => "RUBY",
        _ => return found,
    };
    let named = |part: &str| context_types().iter().map(|context| context.id).find(|other| *other == format!("{id}_{part}"));
    let is_java = id == "JAVA";
    // A statement can be an expression.
    match place.kind {
        Statement => found.extend(["STATEMENT", "EXPRESSION"].into_iter().filter_map(named)),
        Expression => found.extend(named("EXPRESSION")),
        Declaration => found.extend(named("DECLARATION")),
        Comment => found.extend(named("COMMENT")),
        String => found.extend(named("STRING")),
        Other if place.in_parameters => found.extend(named("DECLARATION")),
        _ => {}
    }
    found.extend((is_java && place.kind == Statement).then_some("JAVA_LANG_IO_STATEMENT"));
    found.extend((is_java && place.kind == Statement && place.after_if).then_some("JAVA_ELSE_PLACE"));
    found.extend((is_java && place.kind == Declaration && place.in_class).then_some(CLASS_MEMBER));
    if found.len() == 1 {
        let whole = if is_java { "JAVA_CODE" } else { id };
        found.extend(context_types().iter().map(|context| context.id).find(|other| *other == whole));
    }
    found
}

/// The contexts of a template that would replace the text of a range, as what its place is without it
/// (`insertDummyIdentifierWithCache`).
pub(crate) fn applicable(doc: &Document, range: Range<usize>) -> Vec<&'static str> {
    let Some(language) = doc.syntax().map(|syntax| syntax.language().name) else { return vec![EVERYWHERE] };
    let place = |as_statement| {
        let mut probed = doc.clone();
        let probe = probed.syntax()?.probe(as_statement);
        probed.replace(range.start, range.end, &probe);
        probed.parse(Some(PARSE_BUDGET));
        probed.syntax()?.place(probed.rope(), probed.rope().char_to_byte(range.start))
    };
    let place = place(true).filter(|place| matches!(place.kind, PlaceKind::Statement | PlaceKind::Declaration)).or_else(|| place(false));
    place.map_or(vec![EVERYWHERE], |place| contexts(language, &place, false))
}

/// The contexts of a template around text that starts at a place.
pub(crate) fn applicable_around(doc: &Document, start: usize) -> Vec<&'static str> {
    let Some(syntax) = doc.syntax() else { return vec![EVERYWHERE] };
    let byte = doc.rope().char_to_byte(start);
    // `XmlElementContextType`.
    if syntax.language().name == "xml" && syntax.starts_element(byte) {
        return vec!["XML_TAG"];
    }
    let place = syntax.place(doc.rope(), byte);
    place.map_or(vec![EVERYWHERE], |place| contexts(syntax.language().name, &place, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(name: &str, text: &str) -> Vec<&'static str> {
        let at = text.chars().position(|c| c == '|').unwrap();
        let mut doc = Document::from_text(&text.replace('|', "ab"));
        doc.set_language(jolt_util::machine_path::MachinePath::new(name));
        doc.parse(None);
        applicable(&doc, at..at + 2)
    }

    #[test]
    fn places_have_contexts() {
        assert_eq!(at("A.java", "class A { void f() { | } }"), ["JAVA_STATEMENT", "JAVA_EXPRESSION", "JAVA_LANG_IO_STATEMENT"]);
        assert_eq!(at("A.java", "class A { void f() { g(|); } }"), ["JAVA_EXPRESSION"]);
        assert_eq!(at("A.java", "class A { | }"), ["JAVA_DECLARATION", CLASS_MEMBER]);
        assert_eq!(at("A.java", "class A { void f() { a.| } }"), ["JAVA_CODE"]);
        assert_eq!(at("a.py", "class A:\n    def f(self):\n        |\n"), ["Python_Class"]);
        assert_eq!(at("a.py", "|\n"), ["Python_Top_Level"]);
        assert_eq!(at("a.py", "def f():\n    |\n"), ["Python"]);
        assert_eq!(at("a.py", "x = '|'\n"), ["OTHER"]);
        assert_eq!(at("a.rs", "fn f() {\n    |\n}\n"), ["RUST_STATEMENT", "RUST_EXPRESSION"]);
        assert_eq!(at("a.rs", "|\n"), ["RUST_DECLARATION"]);
        assert_eq!(at("a.html", "<body>\n|\n</body>"), ["HTML_TEXT"]);
        assert_eq!(at("a.xml", "<a>\n|\n</a>"), ["XML_TEXT"]);
        assert_eq!(at("a.xml", "<a |></a>"), ["XML"]);
        assert_eq!(at("a.sh", "|\n"), ["SHELL_SCRIPT"]);
        assert_eq!(at("a.txt", "|\n"), ["OTHER"]);
    }
}
