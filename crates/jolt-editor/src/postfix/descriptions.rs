// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/settings/PostfixTemplateMetaData.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/settings/PostfixTemplateWrapperMetaData.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/settings/EditablePostfixTemplateMetaData.java
// - platform/lang-impl/src/com/intellij/codeInsight/intention/impl/config/ActionUsagePanel.java

//! What the settings show of a template: what it does, and code before and after it. That of Java's and Python's is IntelliJ's;
//! the other languages' is what their templates make of a sample.

use std::ops::Range;
use std::sync::OnceLock;

use jolt_util::machine_path::MachinePath;

use super::templates::{Scope, Takes};
use super::{Candidate, Form, PostfixSettings, Site};
use crate::Document;
use crate::live_templates::{self, Spot, around};
use crate::settings::SmartKeysSettings;

/// Code with places that blink.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Example {
    pub text: String,
    /// As characters.
    pub spots: Vec<Range<usize>>,
    /// A file name of its language.
    pub name: String,
}

/// `BeforeAfterMetaData`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Description {
    /// As HTML.
    pub text: String,
    pub before: Example,
    pub after: Example,
}

impl Example {
    /// `setupSpots`: the text without its `<spot>` tags, and where those were.
    pub fn parse(text: &str, name: &str) -> Self {
        let mut example = Self { name: name.to_owned(), ..Self::default() };
        let mut rest = text;
        while let Some((before, after)) = rest.split_once("<spot>")
            && let Some((spot, after)) = after.split_once("</spot>")
        {
            example.text += before;
            let start = example.text.chars().count();
            example.text += spot;
            example.spots.push(start..start + spot.chars().count());
            rest = after;
        }
        example.text += rest;
        example
    }
}

/// `PostfixTemplateMetaData.createMetaData`: that of a template of a group of languages.
pub fn description(group: &str, form: &Form) -> Description {
    if form.is_own() {
        // `EditablePostfixTemplateMetaData`.
        return Description {
            text: "User-defined postfix template".to_owned(),
            before: Example::parse(&format!("<spot>$EXPR$</spot>{}", form.key_with_dot()), "before.txt"),
            after: Example::parse(&form.text.replace("$END$", "<spot></spot>"), "after.txt"),
        };
    }
    match group {
        "java" => collected(form, "java", include_str!("../../postfix-templates/Java.xml")),
        "python" => collected(form, "py", include_str!("../../postfix-templates/Python.xml")),
        _ => made(group, form),
    }
    .unwrap_or_default()
}

/// One of those that `scripts/postfix-templates.py` collects.
fn collected(form: &Form, extension: &str, xml: &str) -> Option<Description> {
    let document = roxmltree::Document::parse(xml).ok()?;
    let has_id = |node: &roxmltree::Node| node.attribute("ids").is_some_and(|ids| ids.split('|').any(|id| id == form.id));
    let template = document.root_element().children().find(has_id)?;
    let text = |name: &str| template.children().find(|child| child.has_tag_name(name)).and_then(|child| child.text()).unwrap_or_default();
    let key = form.key_with_dot();
    let example = |name: &str| Example::parse(&text(name).replace("$key", &key), &format!("{name}.{extension}"));
    Some(Description { text: text("description").to_owned(), before: example("before"), after: example("after") })
}

/// The function that a sample is in, with its parameter's name and type, and the name of a file that it could be in.
fn sample(group: &str) -> (&'static str, &'static str) {
    match group {
        "javascript" => ("function example(NAME: TYPE) {\n    CODE\n}", "ts"),
        "c_sharp" => ("class Example\n{\n    void Run(TYPE NAME)\n    {\n        CODE\n    }\n}", "cs"),
        "c" => ("void example(TYPE NAME) {\n    CODE\n}", "c"),
        "cpp" => ("void example(TYPE NAME) {\n    CODE\n}", "cpp"),
        "go" => ("func example(NAME TYPE) {\n\tCODE\n}", "go"),
        _ => ("fn example(NAME: TYPE) {\n    CODE\n}", "rs"),
    }
}

/// A parameter that a template is for, by the groups C, C++, C#, Go, JavaScript and Rust.
fn parameter(group: &str, takes: &Takes) -> (&'static str, &'static str) {
    let (name, types) = match takes {
        Takes::Boolean => ("ready", ["bool", "bool", "bool", "bool", "boolean", "bool"]),
        Takes::Iterable => ("items", ["int*", "std::vector<int>", "List<int>", "[]int", "number[]", "Vec<i32>"]),
        Takes::Indexed => ("items", ["int", "int", "int[]", "[]int", "number[]", "usize"]),
        Takes::Text => ("name", ["char*", "std::string", "string", "string", "string", "String"]),
        Takes::Throwable => ("error", ["int", "std::exception", "Exception", "error", "Error", "Error"]),
        Takes::Object => ("user", ["User*", "User*", "User", "*User", "User", "User"]),
        _ => ("value", ["int", "int", "int", "int", "number", "i32"]),
    };
    let index = ["c", "cpp", "c_sharp", "go", "javascript", "rust"].iter().position(|other| *other == group).unwrap_or(5);
    // What is counted instead.
    let name = if name == "items" && !types[index].contains(['[', '<', '*']) { "count" } else { name };
    (name, types[index])
}

/// What a template of Jolt's own makes of a sample.
fn made(group: &str, form: &Form) -> Option<Description> {
    let (around, extension) = sample(group);
    let is_type = form.takes == Takes::Type;
    let declares = form.text.contains("$NAME$ = $") || form.text.contains("$NAME$ := $");
    let (name, sort) = match &*form.key {
        // C++'s knows too little of its types.
        "for" => parameter(group, &Takes::Iterable),
        _ if declares => parameter(group, &Takes::Object),
        _ => parameter(group, &form.takes),
    };
    let code = match form.scope {
        _ if is_type => "User".to_owned(),
        Scope::Whole => format!("save({name})"),
        // Its new name should be another.
        _ if declares => format!("{name}.name"),
        _ => name.to_owned(),
    };
    let around =
        if is_type { around.replace("TYPE NAME", "").replace("NAME: TYPE", "").replace("NAME TYPE", "") } else { around.to_owned() };
    let before = around.replace("NAME", name).replace("TYPE", sort).replace("CODE", &format!("<spot>{code}</spot>{}", form.key_with_dot()));
    let before = Example::parse(&before, &format!("before.{extension}"));
    let mut doc = Document::from_text(&before.text);
    doc.set_language(MachinePath::new(&before.name));
    doc.parse(None);
    let start = before.spots.first()?.end;
    let site = Site::new(&doc, start..start + 1 + form.key.chars().count())?;
    let settings = PostfixSettings::default();
    let found = site.templates(true, &settings).into_iter().find(|found| found.form.id == form.id)?;
    let form = Form { text: form.text.replace("$CALL$", "call").into(), ..form.clone() };
    let end = applied(&mut doc, &site, &form, found.candidates.first())?;
    let after = Example { text: doc.text(0, doc.len_chars()), spots: vec![end..end], name: format!("after.{extension}") };
    Some(Description { text: what_it_does(&form.key).to_owned(), before, after })
}

/// Expands a template in a document, giving where the caret ends.
pub(super) fn applied(doc: &mut Document, site: &Site, form: &Form, candidate: Option<&Candidate>) -> Option<usize> {
    let (template, range) = site.expansion(form, candidate)?;
    let around = around(doc, range.clone());
    let expanded = live_templates::expand(&template, doc, range.clone(), None, around, SmartKeysSettings::default());
    let end = expanded.spots.iter().find(|(spot, _)| *spot == Spot::End).map(|(_, place)| place.start)?;
    doc.replace(range.start, range.end, &expanded.text);
    let mut end = range.start + end;
    let mut edits = expanded.edits;
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    for (range, text) in edits {
        doc.replace(range.start, range.end, &text);
        if range.end <= end {
            end = end + text.chars().count() - range.len();
        }
    }
    Some(end)
}

/// The templates of Jolt's own languages, by their keys.
fn what_it_does(key: &str) -> &'static str {
    static TEXTS: OnceLock<Vec<(&str, &str)>> = OnceLock::new();
    let lines = || include_str!("../../postfix-templates/own.txt").lines().filter_map(|line| line.split_once(": ")).collect();
    let texts = TEXTS.get_or_init(lines);
    texts.iter().find(|(keys, _)| keys.split(' ').any(|other| other == key)).map_or("", |(_, text)| text)
}

#[cfg(test)]
mod tests {
    use super::super::{GROUPS, bundled};
    use super::*;

    #[test]
    fn every_template_has_a_description() {
        for (group, _) in GROUPS {
            for form in bundled(group).iter() {
                let shown = description(group, form);
                assert!(!shown.text.is_empty() && !shown.before.text.is_empty() && !shown.after.text.is_empty(), "{group}: {}", form.id);
                assert!(shown.before.text.contains(&form.key_with_dot()[..1]) && !shown.before.spots.is_empty(), "{group}: {}", form.id);
                if std::env::var("SHOW").is_ok_and(|shown| shown == group) {
                    println!("{} | {} | {}", form.id, shown.before.text.replace('\n', "⏎"), shown.after.text.replace('\n', "⏎"));
                }
            }
        }
    }
}
