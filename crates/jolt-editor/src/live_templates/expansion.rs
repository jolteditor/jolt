// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/analysis-impl/src/com/intellij/codeInsight/template/impl/TemplateState.java
// - java/java-impl/src/com/intellij/codeInsight/template/impl/ShortenFQNamesProcessor.java

//! The text of a live template where it goes: its variables say what their expressions give, and its lines are indented.

use std::ops::Range;
use std::rc::Rc;

use super::macros::{At, Expression, Surroundings};
use super::{ARGUMENT, END, LiveTemplate, Piece, SELECTION, SELECTION_END, SELECTION_START, pieces};
use crate::Document;
use crate::auto_indent;
use crate::settings::SmartKeysSettings;
use crate::statement_moving::PARSE_BUDGET;

/// What a variable says by itself.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fill {
    pub expression: Expression,
    pub default: Expression,
    pub always_stops: bool,
}

impl Fill {
    /// `recalcSegment`: the expression's value, or the default for none.
    pub fn value(&self, at: &At) -> Option<String> {
        self.expression.value(at).filter(|value| !value.is_empty()).or_else(|| self.default.value(at))
    }

    /// Whether another variable's text is part of its value.
    pub fn follows(&self) -> bool {
        !self.expression.is_constant() || !self.default.is_constant()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Spot {
    Variable(usize),
    /// Where the caret goes in the end.
    End,
    SelectionStart,
    SelectionEnd,
}

/// What the variables of a template say, by their names.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Rules {
    pub names: Vec<String>,
    pub fills: Vec<Fill>,
    pub surroundings: Surroundings,
}

#[derive(Clone, Debug)]
pub(crate) struct Expanded {
    pub text: String,
    /// The places of the text in its order, in characters.
    pub spots: Vec<(Spot, Range<usize>)>,
    pub rules: Rc<Rules>,
    /// Changes before it that come with it, such as an import.
    pub edits: Vec<(Range<usize>, String)>,
}

/// The text while it is put together, with its places in bytes.
struct Draft {
    text: String,
    spots: Vec<(Spot, Range<usize>)>,
}

impl Draft {
    /// The text of a spot is another.
    fn set(&mut self, index: usize, value: &str) {
        let old = self.spots[index].1.clone();
        self.text.replace_range(old.clone(), value);
        self.spots[index].1.end = old.start + value.len();
        let moved = |at: usize| at + value.len() - old.len();
        for (_, spot) in &mut self.spots[index + 1..] {
            *spot = moved(spot.start)..moved(spot.end);
        }
    }

    /// The blanks that a line starts with, up to the first place in it. Lines count from 0.
    fn blanks(&self, line: usize) -> Range<usize> {
        let start = std::iter::once(0).chain(self.text.match_indices('\n').map(|(at, _)| at + 1)).nth(line).unwrap_or(self.text.len());
        let end = start + blanks(&self.text[start..]).len();
        let place = self.spots.iter().map(|(_, spot)| spot.start).filter(|spot| *spot >= start).min();
        start..place.map_or(end, |place| place.min(end))
    }

    fn indent(&mut self, line: usize, blanks: &str) {
        let old = self.blanks(line);
        self.text.replace_range(old.clone(), blanks);
        let moved = |at: usize| if at >= old.end { at + blanks.len() - old.len() } else { at.min(old.start) };
        for (_, spot) in &mut self.spots {
            // A place that ends with the line before stays there.
            let end = if spot.start < old.start && spot.end == old.end { spot.end.min(old.start) } else { moved(spot.end) };
            *spot = moved(spot.start)..end;
        }
    }

    fn value(&self, variable: usize) -> Option<String> {
        self.spots.iter().find(|(spot, _)| *spot == Spot::Variable(variable)).map(|(_, range)| self.text[range.clone()].to_owned())
    }

    fn set_all(&mut self, variable: usize, value: &str) {
        for index in 0..self.spots.len() {
            if self.spots[index].0 == Spot::Variable(variable) {
                self.set(index, value);
            }
        }
    }

    /// Looks at a variable of the text, none if it has no place in it.
    fn at<T>(&self, variable: usize, rules: &Rules, look: impl FnOnce(&Fill, &At) -> T) -> Option<T> {
        let value = |name: &str| {
            if name == SELECTION {
                return rules.surroundings.selection.clone();
            }
            self.value(rules.names.iter().position(|other| other == name)?)
        };
        let (_, place) = self.spots.iter().find(|(spot, _)| *spot == Spot::Variable(variable))?;
        let at = At { surroundings: &rules.surroundings, text: &self.text, place: place.clone(), value: &value };
        Some(look(rules.fills.get(variable)?, &at))
    }

    fn line_of(&self, at: usize) -> usize {
        self.text[..at].matches('\n').count()
    }
}

fn blanks(text: &str) -> &str {
    &text[..text.find(|c| !matches!(c, ' ' | '\t')).unwrap_or(text.len())]
}

/// `smartIndent`: the lines after the first are indented as the line that it goes to. Those of the selection have that already,
/// so they are indented as their place is.
fn indent_as_around(draft: &mut Draft, doc: &Document, at: usize, selection: Option<&Range<usize>>) {
    let line = (0..=doc.position_of(at).0).rev().find(|line| doc.line_len(*line) > 0);
    let around = line.map(|line| blanks(&doc.line(line)).to_owned()).unwrap_or_default();
    let selected = selection.map(|range| {
        let start = draft.text[..range.start].rfind('\n').map_or(0, |at| at + 1);
        let own = range.start - draft.text[start..range.start].trim_end_matches(' ').len() - start;
        (draft.line_of(range.start) + 1..draft.line_of(range.end) + 1, " ".repeat(own))
    });
    for index in 1..=draft.text.matches('\n').count() {
        let own = draft.text[draft.blanks(index)].to_owned();
        let more = selected.as_ref().filter(|(lines, _)| lines.contains(&index)).map_or(&around, |(_, own)| own);
        draft.indent(index, &format!("{more}{own}"));
    }
}

/// `reformat`, as far as indentation goes: a document in which every place says something tells how deep each line is.
fn indent_by_syntax(draft: &mut Draft, doc: &Document, range: &Range<usize>, settings: SmartKeysSettings) {
    let mut whole = Draft { text: draft.text.clone(), spots: draft.spots.clone() };
    let statement = doc.syntax().map(|syntax| syntax.probe(true)).unwrap_or_default();
    for index in (0..whole.spots.len()).rev() {
        let (spot, place) = whole.spots[index].clone();
        let line = place.start - whole.text[..place.start].rfind('\n').map_or(0, |at| at + 1);
        let before = &whole.text[place.start - line..place.start];
        let after = whole.text[place.end..].split('\n').next().unwrap_or_default();
        match spot {
            Spot::Variable(_) if place.is_empty() => whole.set(index, "a"),
            Spot::End if (before.to_owned() + after).trim().is_empty() => whole.set(index, &statement),
            _ => {}
        }
    }
    let mut filled = doc.clone();
    filled.replace(range.start, range.end, &whole.text);
    filled.parse(Some(PARSE_BUDGET));
    let first = filled.position_of(range.start).0;
    let last = first + whole.text.matches('\n').count();
    for (edit, blanks) in auto_indent::indented(&filled, (first + 1..last + 1, false), settings) {
        draft.indent(filled.position_of(edit.start).0 - first, &blanks);
    }
    // `KEEP_INDENTS_ON_EMPTY_LINES` is off.
    for line in 1..=draft.text.matches('\n').count() {
        let own = draft.blanks(line);
        let is_empty = draft.text[own.end..].is_empty() || draft.text[own.end..].starts_with('\n');
        if is_empty && draft.spots.iter().all(|(_, spot)| spot.start != own.end) {
            draft.indent(line, "");
        }
    }
}

/// The classes that a Java file imports by name, with the lines they are in.
fn java_imports(text: &str) -> Vec<(usize, &str)> {
    let imports = text.split('\n').enumerate();
    imports
        .filter_map(|(line, text)| Some((line, text.trim().strip_prefix("import ")?.split(';').next()?.trim())))
        .filter(|(_, name)| !name.starts_with("static "))
        .collect()
}

/// The text of a range with the full names of the classes that Java code has there, as far as the file imports them
/// (`SaveAsTemplateAction.suggestTemplateText`).
pub(crate) fn with_full_names(doc: &Document, range: Range<usize>) -> String {
    let mut text = doc.text(range.start, range.end);
    let Some(syntax) = doc.syntax().filter(|syntax| syntax.language().name == "java") else { return text };
    let whole = doc.rope().to_string();
    let imports = java_imports(&whole);
    let first = doc.char_to_byte(range.start);
    for name in syntax.java_class_names(first..doc.char_to_byte(range.end)).into_iter().rev() {
        let full = imports.iter().map(|(_, full)| *full).find(|full| full.rsplit('.').next() == Some(&whole[name.clone()]));
        if let Some(full) = full {
            text.replace_range(name.start - first..name.end - first, full);
        }
    }
    text
}

/// The next name of a class with its package from a byte on: where it starts, how long the package with its dot is, and
/// where the class's own name ends. What isn't of the JDK needs a package of more than one part to not be taken for a field.
fn full_name(text: &str, from: usize) -> Option<(usize, usize, usize)> {
    let is_part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
    let mut at = from;
    loop {
        let start = at + text[at..].find(is_part)?;
        let length = text[start..].find(|c| !is_part(c) && c != '.').unwrap_or(text.len() - start);
        at = start + length;
        if text[..start].ends_with('.') {
            continue;
        }
        let parts: Vec<&str> = text[start..at].split('.').collect();
        let Some(class) = parts.iter().position(|part| part.starts_with(char::is_uppercase)) else { continue };
        let packages = &parts[..class];
        let of_jdk = packages.first() == Some(&"java");
        let is_constant = !parts[class].contains(char::is_lowercase);
        if of_jdk || packages.len() > 1 && !is_constant && packages[0] != "this" {
            let package = packages.iter().map(|part| part.len() + 1).sum::<usize>();
            return Some((start, package, start + package + parts[class].len()));
        }
    }
}

/// Classes are written without their packages, and imported (`ShortenFQNamesProcessor`).
fn shorten(draft: &mut Draft, doc: &Document) -> Vec<(Range<usize>, String)> {
    let mut names: Vec<String> = Vec::new();
    let mut from = 0;
    let text = doc.rope().to_string();
    let imports = java_imports(&text);
    while let Some((start, package, end)) = full_name(&draft.text, from) {
        from = end;
        let name = &draft.text[start..end];
        let simple = &name[package..];
        let is_other = |(_, other): &(usize, &str)| other.rsplit('.').next() == Some(simple) && *other != name;
        if imports.iter().any(is_other) {
            continue;
        }
        let of_package = format!("{}.*", &name[..package - 1]);
        let is_known = &name[..package - 1] == "java.lang" || imports.iter().any(|(_, other)| *other == name || *other == of_package);
        if !is_known && !names.contains(&name.to_owned()) {
            names.push(name.to_owned());
        }
        let cut = start..start + package;
        from -= package;
        draft.text.replace_range(cut.clone(), "");
        let moved = |at: usize| if at >= cut.end { at - package } else { at.min(cut.start) };
        draft.spots.iter_mut().for_each(|(_, spot)| *spot = moved(spot.start)..moved(spot.end));
    }
    names.sort();
    let statement = |name: &String| format!("import {name};\n");
    let line_start = |line: usize| doc.char_index(line, 0);
    let Some((last, _)) = imports.last() else {
        if names.is_empty() {
            return Vec::new();
        }
        let all: String = names.iter().map(statement).collect();
        let package = text.split('\n').position(|line| line.trim_start().starts_with("package "));
        let (line, all) = package.map_or_else(|| (0, format!("{all}\n")), |line| (line + 1, format!("\n{all}")));
        return vec![(line_start(line)..line_start(line), all)];
    };
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    for name in &names {
        let next = imports.iter().find(|(_, other)| *other > name.as_str());
        let at = line_start(next.map_or(last + 1, |(line, _)| *line));
        match edits.iter_mut().find(|(range, _)| range.start == at) {
            Some((_, before)) => *before += &statement(name),
            None => edits.push((at..at, statement(name))),
        }
    }
    edits.sort_by_key(|(range, _)| range.start);
    edits
}

/// `processAllExpressions`: the template in place of a range of a document. `doc` is the document as it is; what is around the
/// template comes with `surroundings`.
pub(crate) fn expand(
    template: &LiveTemplate,
    doc: &Document,
    range: Range<usize>,
    argument: Option<&str>,
    surroundings: Surroundings,
    settings: SmartKeysSettings,
) -> Expanded {
    let fills: Vec<Fill> = template
        .variables
        .iter()
        .map(|variable| Fill {
            expression: Expression::parse(&variable.expression),
            default: Expression::parse(&variable.default),
            always_stops: variable.always_stops,
        })
        .collect();
    let mut draft = Draft { text: String::new(), spots: Vec::new() };
    let mut selection = None;
    let selected = surroundings.selection.as_deref().unwrap_or_default();
    for piece in pieces(&template.text) {
        let at = draft.text.len();
        let spot = match piece {
            Piece::Text(text) => {
                draft.text += text;
                continue;
            }
            Piece::Variable(SELECTION) => {
                draft.text += selected;
                selection.get_or_insert(at..draft.text.len());
                continue;
            }
            Piece::Variable(ARGUMENT) if argument.is_some() => {
                draft.text += argument.unwrap_or_default();
                continue;
            }
            Piece::Variable(END) => Spot::End,
            Piece::Variable(SELECTION_START) => Spot::SelectionStart,
            Piece::Variable(SELECTION_END) => Spot::SelectionEnd,
            Piece::Variable(name) => match template.variables.iter().position(|variable| variable.name == name) {
                Some(index) => Spot::Variable(index),
                None => continue,
            },
        };
        draft.spots.push((spot, at..at));
    }
    // `getFinalSegmentNumber`: without a place to end at it is the selection's, and around a selection the caret stays.
    if !draft.spots.iter().any(|(spot, _)| *spot == Spot::End) && (selection.is_none() || surroundings.selection.is_none()) {
        let at = selection.as_ref().map_or(draft.text.len(), |selection: &Range<usize>| selection.start);
        let index = draft.spots.iter().position(|(_, spot)| spot.start > at).unwrap_or(draft.spots.len());
        draft.spots.insert(index, (Spot::End, at..at));
    }
    indent_as_around(&mut draft, doc, range.start, selection.as_ref());
    let names = template.variables.iter().map(|variable| variable.name.clone()).collect();
    let rules = Rules { names, fills, surroundings };
    // "all variables should be recalced twice on start"
    for index in (0..rules.fills.len()).chain(0..rules.fills.len()) {
        if let Some(value) = draft.at(index, &rules, Fill::value) {
            draft.set_all(index, &value.unwrap_or_default());
        }
    }
    let language = doc.syntax().map(|syntax| syntax.language().name);
    let edits = if template.shortens_names && language == Some("java") { shorten(&mut draft, doc) } else { Vec::new() };
    if template.reformats && !matches!(language, Some("python" | "bash")) && auto_indent::is_supported(doc) {
        indent_by_syntax(&mut draft, doc, &range, settings);
    }
    let chars = |byte: usize| draft.text[..byte].chars().count();
    let spots = draft.spots.iter().map(|(spot, range)| (*spot, chars(range.start)..chars(range.end))).collect();
    Expanded { spots, rules: Rc::new(rules), edits, text: draft.text }
}

/// A template's text in a document as it is now, with its spots in characters.
pub(crate) struct Current<'a> {
    pub text: String,
    pub spots: Vec<(Spot, Range<usize>)>,
    pub rules: &'a Rules,
}

impl Expanded {
    /// Where the first variable to stop at ends in the text.
    pub fn first_stop(&self) -> Option<usize> {
        let now = Current { text: self.text.clone(), spots: self.spots.clone(), rules: &self.rules };
        let place = |variable| self.spots.iter().find(|(spot, _)| *spot == Spot::Variable(variable)).map(|(_, place)| place.end);
        (0..self.rules.fills.len()).filter(|variable| now.is_stop(*variable)).find_map(place)
    }
}

impl Current<'_> {
    fn draft(&self) -> Draft {
        let bytes: Vec<usize> = self.text.char_indices().map(|(at, _)| at).chain([self.text.len()]).collect();
        let byte = |char: usize| bytes[char.min(bytes.len() - 1)];
        let spots = self.spots.iter().map(|(spot, range)| (*spot, byte(range.start)..byte(range.end))).collect();
        Draft { text: self.text.clone(), spots }
    }

    /// `calcResults`: the spots that say something else now, after one of the variables has changed.
    pub fn recalculated(&self, changed: usize, follows: impl Fn(usize, &Fill) -> bool) -> Vec<(usize, String)> {
        let before = self.draft();
        let mut draft = self.draft();
        let value = draft.value(changed).unwrap_or_default();
        draft.set_all(changed, &value);
        for (index, fill) in self.rules.fills.iter().enumerate() {
            if index != changed
                && follows(index, fill)
                && let Some(Some(value)) = draft.at(index, self.rules, Fill::value)
            {
                draft.set_all(index, &value);
            }
        }
        let texts = before.spots.iter().zip(&draft.spots).map(|((_, old), (_, new))| (&before.text[old.clone()], &draft.text[new.clone()]));
        texts.enumerate().filter(|(_, (old, new))| old != new).map(|(index, (_, new))| (index, new.to_owned())).collect()
    }

    /// `checkIfTabStop`.
    pub fn is_stop(&self, variable: usize) -> bool {
        let is_stop =
            |fill: &Fill, at: &At| fill.always_stops || fill.expression.value(at).is_none() || fill.expression.choices(at).len() > 1;
        self.draft().at(variable, self.rules, is_stop).unwrap_or(false)
    }

    /// What else a variable can say, and whether it asks for suggestions.
    pub fn choices(&self, variable: usize) -> (Vec<String>, bool) {
        self.draft().at(variable, self.rules, |fill, at| (fill.expression.choices(at), fill.expression.completes())).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::super::LiveTemplates;
    use super::*;

    /// Expands the bundled template whose key ends at `|`. Shows `‹›` around the first place to stop at, `|` where it ends.
    fn expanded(name: &str, text: &str) -> String {
        let at = text.chars().position(|c| c == '|').unwrap();
        let mut doc = Document::from_text(&text.replace('|', ""));
        doc.set_language(jolt_util::machine_path::MachinePath::new(name));
        doc.parse(None);
        let before: Vec<char> = text.chars().take(at).collect();
        let templates = LiveTemplates::default();
        let applies = |template: &LiveTemplate, start: usize| {
            super::super::applicable(&doc, start..at).iter().any(|context| template.is_enabled(context))
        };
        let found = templates.typed(&before, super::super::ExpandKey::Tab, applies);
        let [typed] = &found[..] else { panic!("{} templates", found.len()) };
        let around = around(&doc, &typed.range);
        let expanded = expand(typed.template, &doc, typed.range.clone(), typed.argument.as_deref(), around, SmartKeysSettings::default());
        let stop = expanded.rules.fills.iter().position(|fill| fill.always_stops);
        let mut marked: Vec<char> = expanded.text.chars().collect();
        let mut marks = Vec::new();
        for (spot, range) in &expanded.spots {
            match spot {
                Spot::Variable(index) if Some(*index) == stop => {
                    marks.extend([(range.end, '›'), (range.start, '‹')]);
                    break;
                }
                Spot::End if stop.is_none() => marks.push((range.start, '|')),
                _ => {}
            }
        }
        marks.into_iter().for_each(|(at, mark)| marked.insert(at, mark));
        doc.replace(typed.range.start, typed.range.end, &marked.into_iter().collect::<String>());
        for (range, text) in expanded.edits.iter().rev() {
            doc.replace(range.start, range.end, text);
        }
        doc.rope().to_string()
    }

    fn around(doc: &Document, range: &Range<usize>) -> Surroundings {
        super::super::around(doc, range.clone())
    }

    #[test]
    fn java() {
        let class = |head: &str, body: &str| {
            format!("{head}class A {{\n    void f(String[] args, java.util.List<UserAccount> users) {{\n{body}\n    }}\n}}\n")
        };
        let cases = [
            ("", "        fori|", "", "        for (int ‹i› = 0; i < ; i++) {\n            \n        }"),
            ("", "        sout|", "", "        System.out.println(|);"),
            ("", "        iter|", "", "        for (String arg : ‹args›) {\n            \n        }"),
            (
                "",
                "        int i = 0;\n        itli|",
                "",
                "        int i = 0;\n        for (int ‹j› = 0; j < users.size(); j++) {\n            UserAccount user = users.get(j);\n            \n        }",
            ),
            (
                "",
                "        itco|",
                "import java.util.Iterator;\n\n",
                "        for (Iterator<UserAccount> ‹iterator› = users.iterator(); iterator.hasNext(); ) {\n            UserAccount userAccount = iterator.next();\n            \n        }",
            ),
            (
                "import java.io.File;\nimport java.util.List;\n\n",
                "        ittok|",
                "import java.io.File;\nimport java.util.List;\nimport java.util.StringTokenizer;\n\n",
                "        for (StringTokenizer ‹stringTokenizer› = new StringTokenizer(); stringTokenizer.hasMoreTokens(); ) {\n            String s = stringTokenizer.nextToken();\n            \n        }\n",
            ),
            (
                "",
                "        soutp|",
                "import java.util.Arrays;\n\n",
                "        System.out.println(\"args = \" + Arrays.toString(args) + \", users = \" + users);|",
            ),
            (
                "import java.util.Map;\n\n",
                "        Map<String, Integer> ages;\n        itm|",
                "import java.util.Map;\n\n",
                "        Map<String, Integer> ages;\n        for (Map.Entry<String, Integer> entry : ‹ages›.entrySet()) {\n            String key = entry.getKey();\n            Integer value = entry.getValue();\n            \n        }",
            ),
            ("", "        soutm|", "", "        System.out.println(\"A.f\");|"),
            ("", "        if (a) {\n        } else-if|", "", "        if (a) {\n        } else if (‹›) {\n            \n        } "),
        ];
        for (head, body, new_head, expected) in cases {
            assert_eq!(expanded("A.java", &class(head, body)), class(new_head, expected), "{body}");
        }
        assert_eq!(
            expanded("A.java", "class A {\n    psvm|\n}\n"),
            "class A {\n    public static void main(String[] args) {\n        |\n    }\n}\n"
        );
    }

    #[test]
    fn python() {
        let text = "class A:\n    def f(self, users: list[str]):\n        iter|\n";
        assert_eq!(expanded("a.py", text), "class A:\n    def f(self, users: list[str]):\n        for user in ‹users›:\n            \n");
        assert_eq!(expanded("a.py", "main|\n"), "if __name__ == '__main__':\n    |\n");
        let text = "class A:\n    def f(self):\n        super|\n";
        assert_eq!(expanded("a.py", text), "class A:\n    def f(self):\n        super().f(‹›)\n");
        let text = "class A:\n    prop|\n";
        assert_eq!(expanded("a.py", text), "class A:\n    @property\n    def ‹›(self):\n        return \n");
    }

    #[test]
    fn imports_go_where_they_belong() {
        let shortened = |text: &str, draft: &str| {
            let doc = Document::from_text(text);
            let mut draft = Draft { text: draft.into(), spots: Vec::new() };
            let edits = shorten(&mut draft, &doc);
            let mut doc = doc;
            edits.iter().rev().for_each(|(range, text)| doc.replace(range.start, range.end, text));
            format!("{}|{}", doc.rope(), draft.text)
        };
        assert_eq!(
            shortened("package a;\n\nclass A", "java.util.B java.lang.C java.io.D"),
            "package a;\n\nimport java.io.D;\nimport java.util.B;\n\nclass A|B C D"
        );
        assert_eq!(shortened("class A", "java.util.Map.Entry<>"), "import java.util.Map;\n\nclass A|Map.Entry<>");
        assert_eq!(shortened("import java.util.*;\nclass A", "java.util.B"), "import java.util.*;\nclass A|B");
        assert_eq!(shortened("import a.B;\nclass A", "java.util.B"), "import a.B;\nclass A|java.util.B");
        assert_eq!(shortened("class A", "a.b.Cd<a.b.Cd> x.Yz x.y.Z"), "import a.b.Cd;\n\nclass A|Cd<Cd> x.Yz x.y.Z");
    }

    #[test]
    fn full_names_come_from_the_imports() {
        let text = "import java.util.List;\nimport a.B;\n\nclass C {\n    List<B> f(B b) {\n        B.g(\"B\"); // B\n        return new B().B;\n    }\n}\n";
        let mut doc = Document::from_text(text);
        doc.set_language(jolt_util::machine_path::MachinePath::new("C.java"));
        doc.parse(None);
        let start = text.find("    List<").unwrap();
        let end = text.rfind("    }").unwrap();
        assert_eq!(
            with_full_names(&doc, start..end),
            "    java.util.List<a.B> f(a.B b) {\n        a.B.g(\"B\"); // B\n        return new a.B().B;\n"
        );
    }
}
