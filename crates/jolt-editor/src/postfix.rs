// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/templates/PostfixLiveTemplate.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/templates/editable/EditablePostfixTemplate.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/settings/PostfixTemplatesSettings.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/settings/PostfixTemplateStorage.java
// - platform/lang-impl/src/com/intellij/codeInsight/template/postfix/completion/PostfixTemplateLookupActionProvider.java
// - java/java-impl/src/com/intellij/codeInsight/template/postfix/util/JavaPostfixTemplatesUtils.java

//! Postfix templates: a key after an expression that puts code around it, as `value.if` does. Those of Java and Python are
//! IntelliJ's; the others are Jolt's own.

mod descriptions;
mod own;
mod templates;

use std::collections::BTreeSet;
use std::ops::Range;
use std::rc::Rc;

use gpui::{App, Global};
use jolt_syntax::{Candidate, Creates};
use jolt_ui::lookup_popup::LookupAction;
use jolt_ui::popup_menu::ActionTexts;

pub use descriptions::{Description, Example, description};
pub use own::{Body, Condition, OwnTemplate, new_id};
use templates::Scope::{Expression, Extracted, Statement, Value, Whole};
use templates::{Fit, LISTS, ends_with, group_of, is_array, is_number, is_primitive};
pub use templates::{Form, GROUPS, bundled};

use crate::Document;
use crate::live_templates::{ExpandKey, LiveTemplate, TemplateVariable, of_value, variable_names};
use crate::statement_moving::PARSE_BUDGET;
use crate::surrounding::with_free_name;

/// `PostfixTemplatesSettings`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PostfixSettings {
    pub enabled: bool,
    /// `templatesCompletionEnabled`.
    pub in_completion: bool,
    /// `isShowAsSeparateGroup`: under a header at the end of the suggestions.
    pub as_group: bool,
    pub expands_with: ExpandKey,
    /// The templates that are off, by their group and their ID.
    pub disabled: BTreeSet<(String, String)>,
    /// `PostfixTemplateStorage`: the user's, and changes of those that come with Jolt.
    pub own: Vec<OwnTemplate>,
}

impl Default for PostfixSettings {
    fn default() -> Self {
        let (disabled, own) = (BTreeSet::new(), Vec::new());
        Self { enabled: true, in_completion: true, as_group: true, expands_with: ExpandKey::Tab, disabled, own }
    }
}

impl Global for PostfixSettings {}

impl PostfixSettings {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_default()
    }

    pub fn is_on(&self, group: &str, id: &str) -> bool {
        self.disabled.is_empty() || !self.disabled.contains(&(group.to_owned(), id.to_owned()))
    }

    /// All templates of a group, those that are off too: the user's come last.
    pub fn forms(&self, group: &str) -> Vec<Rc<Form>> {
        let bundled = bundled(group);
        let own = || self.own.iter().filter(|own| own.group == group);
        let changed = |form: &Rc<Form>| {
            let changed = own().find(|own| own.id == form.id);
            changed.and_then(|changed| Form::of(changed, Some(form))).map_or_else(|| form.clone(), Rc::new)
        };
        let added = own().filter(|own| bundled.iter().all(|form| form.id != own.id));
        bundled.iter().map(changed).chain(added.filter_map(|own| Form::of(own, None)).map(Rc::new)).collect()
    }

    /// `PostfixTemplateLookupActionProvider.fillActions`: to edit it in the settings, and to turn it off.
    pub fn actions(form: &Form, cx: &App) -> [LookupAction; 2] {
        let action = |key: &str, of: &[&str], icon: &str| LookupAction {
            text: ActionTexts::message("messages.CodeInsightBundle", key, of, cx).unwrap_or_default(),
            icon: jolt_icons::action_icon(icon).unwrap_or_default().into(),
        };
        [
            action("action.text.edit.postfix.templates.settings", &[], "AllIcons.Actions.Edit"),
            action("action.text.disable.live.template", &[&form.key], "AllIcons.Actions.Cancel"),
        ]
    }

    /// The group whose templates a document has.
    pub(crate) fn group(doc: &Document) -> &'static str {
        doc.syntax().and_then(|syntax| group_of(syntax.language().name)).unwrap_or_default()
    }

    /// `PostfixTemplatesSettings.disableTemplate`.
    pub(crate) fn turn_off(doc: &Document, form: &Form, cx: &mut App) {
        let mut settings = Self::get(cx);
        settings.disabled.insert((Self::group(doc).to_owned(), form.id.to_string()));
        cx.set_global(settings);
    }
}

/// Whether what is after a dot can be a postfix template in the language of a document.
pub(crate) fn is_supported(doc: &Document) -> bool {
    doc.syntax().is_some_and(|syntax| group_of(syntax.language().name).is_some())
}

/// The variables of the templates' own: their expressions, their defaults, and whether they always stop.
const VARIABLES: [(&str, &str, &str, bool); 17] = [
    ("TYPE", "", "", true),
    ("ITEM_TYPE", "iterableComponentType(EXPR)", "", false),
    ("NAME", "suggestVariableName()", "\"value\"", true),
    ("INDEX", "suggestIndexName()", "\"i\"", true),
    ("I", "\"i\"", "\"i\"", true),
    ("VAR", "collectionElementName(EXPR)", "\"e\"", true),
    ("EACH", "VAR", "VAR", true),
    ("KEY", "VAR", "VAR", true),
    ("VALUE", "VAR", "VAR", true),
    ("CALL", "", "", true),
    ("EMPTY", "", "", true),
    ("BLANK", "\"_\"", "\"_\"", true),
    ("PATTERN", "\"Some(value)\"", "\"Some(value)\"", true),
    ("EXPR_COPY", "escapeString(EXPR)", "", false),
    ("OWN_TYPE", "", "", false),
    ("INDEX_TYPE", "", "", false),
    ("SIGN", "", "", false),
];

/// A template that can be expanded at a place, with what it can change there, the narrowest first.
#[derive(Clone, Debug)]
pub(crate) struct Postfix {
    pub form: Rc<Form>,
    pub candidates: Vec<Candidate>,
    /// Whether its types are known to be right.
    pub is_certain: bool,
}

/// The code before a key, as it is without that.
pub(crate) struct Site {
    doc: Document,
    /// The key with its dot, as characters.
    key: Range<usize>,
    /// Whether a semicolon is added for it to be a statement.
    is_ended: bool,
    /// The statement before the key, if that isn't an expression only.
    statement: Option<Range<usize>>,
    candidates: Vec<Candidate>,
}

/// `isTerminalSymbol`: what a key is after.
fn is_terminal(c: char) -> bool {
    c == '.' || c == '!'
}

/// The key before the caret, with the dot before it (`computeTemplateKeyWithoutContextChecking`).
pub(crate) fn key_before(text: &[char]) -> Option<(usize, String)> {
    let word = text.iter().rev().take_while(|c| c.is_alphanumeric() || **c == '_' || **c == '$').count();
    let at = (text.len() - word).checked_sub(1)?;
    if !is_terminal(text[at]) {
        return None;
    }
    // `!` is a key itself, which a dot can be before.
    let key: String = if text[at] == '.' { text[at + 1..].iter().collect() } else { text[at..].iter().collect() };
    let start = if text[at] == '!' && at > 0 && text[at - 1] == '.' { at - 1 } else { at };
    // `a..b` and `a?.b` are something else.
    let before = start.checked_sub(1).map(|before| text[before])?;
    (!is_terminal(before) && !before.is_whitespace()).then(|| (text.len() - start, key))
}

impl Site {
    /// What is before a key, which goes from its dot.
    pub fn new(doc: &Document, key: Range<usize>) -> Option<Self> {
        let language = doc.syntax()?.language().name;
        group_of(language)?;
        let (line, column) = doc.position_of(key.end);
        let text = doc.line(line);
        let after = text.chars().skip(column).collect::<String>();
        let after = after.trim_start();
        // `semicolonNeeded`: nothing is after it that goes on with the statement.
        let is_open = after.is_empty() || after.starts_with('}') || after.starts_with("//") || after.starts_with("/*");
        let ends = !matches!(language, "python" | "go");
        // Rust's last expression is a statement without one.
        let is_last = || {
            let following = (line + 1..doc.line_count()).map(|line| doc.line(line)).find(|line| !line.trim().is_empty());
            language == "rust" && (after.starts_with('}') || following.is_some_and(|line| line.trim_start().starts_with('}')))
        };
        let is_ended = is_open && ends && !is_last();
        let mut without = doc.clone();
        without.replace(key.start, key.end, if is_ended { ";" } else { "" });
        without.parse(Some(PARSE_BUDGET));
        let end = without.rope().char_to_byte(key.start);
        let syntax = without.syntax()?;
        let candidates = syntax.expressions_before(without.rope(), end);
        let statement = syntax.statement_before(without.rope(), end);
        let to_chars = |bytes: Range<usize>| without.rope().byte_to_char(bytes.start)..without.rope().byte_to_char(bytes.end);
        let candidates = candidates.into_iter().map(|candidate| Candidate {
            range: to_chars(candidate.range),
            statement: candidate.statement.map(to_chars),
            before: candidate.before.map(|before| without.rope().byte_to_char(before)),
            ..candidate
        });
        let (candidates, statement) = (candidates.collect(), statement.map(to_chars));
        Some(Self { doc: without, key, is_ended, statement, candidates })
    }

    fn language(&self) -> &'static str {
        self.doc.syntax().map_or("", |syntax| syntax.language().name)
    }

    /// Where something that ends at the key or after it does in the text with that.
    fn outer(&self, end: usize) -> usize {
        self.key.end + (end - self.key.start).saturating_sub(usize::from(self.is_ended))
    }

    /// The templates that apply. `is_tried` tells that one is asked for, not only looked for.
    pub fn templates(&self, is_tried: bool, settings: &PostfixSettings) -> Vec<Postfix> {
        let language = self.language();
        let group = group_of(language).unwrap_or_default();
        let forms = settings.forms(group).into_iter().filter(|form| settings.is_on(group, &form.id)).filter_map(|form| {
            if form.scope == Whole {
                let is_there = self.statement.is_some();
                return is_there.then(|| Postfix { form, candidates: Vec::new(), is_certain: true });
            }
            let fit = |candidate: &Candidate| form.takes.fit(candidate.sort.as_deref(), candidate.creates, language);
            let in_scope = |candidate: &&Candidate| match form.scope {
                Statement => candidate.statement.is_some(),
                Value => candidate.statement.is_some() || candidate.is_whole_value,
                Extracted => candidate.before.is_some(),
                _ => true,
            };
            // `collectExpressions` leaves out those in parentheses, and only some templates take the whole statement then.
            let is_editable = !matches!(&*form.id, "!" | "not" | "cast" | "par" | "new" | "stream" | "var");
            let is_left_out = |candidate: &Candidate| {
                let is_any = matches!(form.scope, Expression | Extracted);
                let is_kept = !is_editable && candidate.statement.is_some();
                is_any && (candidate.is_assignment || language == "java" && candidate.in_parentheses && !is_kept)
            };
            let is_negating = form.text.contains("$NOT$") && form.scope == Expression;
            let candidates =
                self.candidates.iter().filter(in_scope).filter(|candidate| fit(candidate) != Fit::No && !is_left_out(candidate));
            let candidates: Vec<_> = candidates.filter(|candidate| !is_negating || candidate.negated.is_some()).cloned().collect();
            let is_certain = candidates.iter().any(|candidate| fit(candidate) == Fit::Yes);
            (!candidates.is_empty()).then_some(Postfix { form, candidates, is_certain })
        });
        forms.filter(|found| is_tried || found.is_certain || !found.form.takes.is_rare()).collect()
    }

    pub fn text(&self, range: Range<usize>) -> String {
        self.doc.text(range.start, range.end)
    }

    /// A level of indentation.
    fn level(&self) -> String {
        match self.doc.indent_style() {
            (_, true) => "\t".to_owned(),
            (width, false) => " ".repeat(width),
        }
    }

    /// Text that goes a level deeper, but for its first line.
    fn deeper(&self, text: &str) -> String {
        let unit = self.level();
        let lines = text.split('\n').enumerate();
        let lines = lines.map(|(index, line)| if index == 0 || line.trim().is_empty() { line.to_owned() } else { format!("{unit}{line}") });
        lines.collect::<Vec<_>>().join("\n")
    }

    /// An import that the code needs, as an edit of the text with the key (`AddImportHelper.addOrUpdateFromImportStatement`).
    pub fn import(&self, form: &Form) -> Option<(Range<usize>, String)> {
        if self.language() != "python" || form.id != "cast" {
            return None;
        }
        let doc = &self.doc;
        let is_import = |line: &str| line.starts_with("import ") || line.starts_with("from ");
        let lines = || (0..doc.position_of(self.key.start).0).map(|line| (line, doc.line(line)));
        let names_it = |line: &str| line.starts_with("from typing import") && line.split([',', ' ', '(']).any(|name| name.trim() == "cast");
        if lines().any(|(_, line)| names_it(&line)) {
            return None;
        }
        // After the last of the first imports, or else before the code.
        let last = lines().take_while(|(_, line)| is_import(line) || line.trim().is_empty() || line.starts_with('#'));
        let (at, gap) = match last.filter(|(_, line)| is_import(line)).last() {
            Some((line, _)) => (line + 1, ""),
            None => (lines().take_while(|(_, line)| line.starts_with('#')).count(), "\n\n"),
        };
        let at = doc.char_index(at, 0);
        Some((at..at, format!("from typing import cast\n{gap}")))
    }

    /// The live template that a template is for one of its candidates, and what of the text with the key it replaces.
    pub fn expansion(&self, form: &Form, candidate: Option<&Candidate>) -> Option<(LiveTemplate, Range<usize>)> {
        let language = self.language();
        let mut template = LiveTemplate::new("", &form.key, &form.text, &form.example);
        template.text = form.text.replace("    ", &self.level());
        let mut values: Vec<(&str, String)> = Vec::new();
        let mut names: Vec<String> = Vec::new();
        let range = match candidate {
            None => {
                let statement = self.statement.clone()?;
                let ends = if self.is_ended { statement.end.min(self.key.start) } else { statement.end };
                let text = self.text(statement.start..ends);
                let ended = if self.is_ended && !text.ends_with([';', '}']) { ";" } else { "" };
                values.push(("STATEMENT", self.deeper(&text) + ended));
                template.text = with_free_name(&template.text, &self.doc, statement.start);
                statement.start..self.outer(statement.end)
            }
            Some(candidate) => {
                let text = self.text(candidate.range.clone());
                let (sort, value) = (candidate.sort.as_deref(), text.clone());
                let inner = text.strip_prefix('(').and_then(|text| text.strip_suffix(')')).filter(|_| candidate.in_parentheses);
                let bare = inner.map_or(text.clone(), |inner| inner.trim().to_owned());
                let not = candidate.negated.clone().unwrap_or_default();
                let not = match not.strip_prefix('(').and_then(|not| not.strip_suffix(')')) {
                    Some(inner) if candidate.in_parentheses && form.scope == Statement && language != "java" => inner.to_owned(),
                    _ => not,
                };
                let is_counted = sort.is_some_and(is_number);
                let bound = if is_counted { text.clone() } else { length_of(&text, sort, language) };
                let last = if is_counted { bound.clone() } else { format!("{bound} - 1") };
                let index_type = sort.filter(|_| is_counted).unwrap_or("int").to_owned();
                let own_type = match (language, sort) {
                    ("java", Some(sort)) if !matches!(sort, "Array" | "list") => sort.to_owned(),
                    _ => "var".to_owned(),
                };
                let optional = match sort {
                    Some("int") => "OptionalInt.of",
                    Some("long") => "OptionalLong.of",
                    Some("double") => "OptionalDouble.of",
                    Some(sort) if is_primitive(sort) => "Optional.of",
                    _ if text.starts_with('"') || text.starts_with("new ") => "Optional.of",
                    _ => "Optional.ofNullable",
                };
                let called = if candidate.creates == Some(Creates::Called) { "$END$" } else { "($END$)" };
                template.text = template.text.replace("$CALLED$", called).replace("$OPTIONAL$", optional);
                let is_part = form.scope == Extracted && candidate.statement.is_none();
                let start = candidate.before.filter(|_| is_part).unwrap_or(candidate.range.start);
                if is_part {
                    // The rest of the statement goes on with the name.
                    values.push(("BEFORE", self.text(start..candidate.range.start)));
                    template.text = template.text.replace("$REST$", "\n$BEFORE$$NAME$");
                } else {
                    template.text = template.text.replace("$REST$", "");
                }
                let tight = if candidate.is_loose { format!("({text})") } else { text.clone() };
                values.extend([("EXPR", text), ("TIGHT", tight), ("BARE", bare), ("NOT", not), ("BOUND", bound), ("LAST", last)]);
                values.extend([("OWN_TYPE", own_type), ("INDEX_TYPE", index_type)]);
                if form.text.contains("$NAME$ = $") || form.text.contains("$NAME$ := $") {
                    let syntax = self.doc.syntax()?;
                    let declared = syntax.declared(self.doc.rope(), self.doc.rope().char_to_byte(candidate.range.start));
                    let taken: Vec<_> = declared.into_iter().map(|variable| variable.name).collect();
                    names = of_value(&value, sort, &taken, matches!(language, "rust" | "python" | "c"));
                }
                values.push(("SIGN", if is_counted { ">" } else { ">=" }.to_owned()));
                let whole = candidate.statement.as_ref().filter(|_| matches!(form.scope, Statement | Extracted | Value));
                start..whole.map_or(self.key.end, |statement| self.outer(statement.end))
            }
        };
        if form.is_own() {
            values.retain(|(name, _)| *name == "EXPR");
        }
        let is_used = |name: &str| template.text.contains(&format!("${name}$"));
        let constants = values.iter().filter(|(name, _)| is_used(name)).map(|(name, value)| {
            let value = quoted(value);
            TemplateVariable { name: (*name).to_owned(), default: value.clone(), expression: value, always_stops: false }
        });
        let constants: Vec<_> = constants.collect();
        let own = VARIABLES.iter().filter(|(name, ..)| !form.is_own() && is_used(name) && values.iter().all(|(other, _)| other != name));
        let own = own.map(|(name, expression, default, always_stops)| {
            let default = match *name {
                "ITEM_TYPE" => "\"var\"",
                // `SuggestVariableNameMacro` has none for what isn't known.
                "NAME" if language == "java" => "",
                _ => default,
            };
            TemplateVariable {
                name: (*name).to_owned(),
                expression: (*expression).to_owned(),
                default: default.to_owned(),
                always_stops: *always_stops,
            }
        });
        let mut own: Vec<_> = own.collect();
        // Any other of the user's is to be filled in. IntelliJ leaves it empty.
        let unknown = variable_names(&template.text).into_iter();
        let unknown = unknown.filter(|name| constants.iter().chain(&own).all(|variable| variable.name != *name));
        let unknown = unknown.map(|name| TemplateVariable { name, expression: String::new(), default: String::new(), always_stops: true });
        let unknown: Vec<_> = unknown.collect();
        own.extend(unknown);
        if let (Some(variable), Some(first)) = (own.iter_mut().find(|variable| variable.name == "NAME"), names.first()) {
            variable.default = quoted(first);
            let all: Vec<_> = names.iter().map(|name| quoted(name)).collect();
            variable.expression = if all.len() > 1 { format!("enum({})", all.join(",")) } else { quoted(first) };
        }
        template.variables = constants.into_iter().chain(own).collect();
        // Nothing of these is at the end of a line that ended already.
        let ends_itself = matches!(language, "javascript" | "typescript" | "tsx") && !self.is_ended && range.end == self.key.end;
        if ends_itself && form.scope == Statement {
            template.text = template.text.replace(";$END$", "$END$");
        }
        Some((template, range))
    }
}

/// How many elements something has.
fn length_of(text: &str, sort: Option<&str>, language: &str) -> String {
    let is_list = sort.is_some_and(|sort| !is_array(sort) && ends_with(sort, LISTS));
    match language {
        "go" => format!("len({text})"),
        "java" if is_list => format!("{text}.size()"),
        "c_sharp" if is_list => format!("{text}.Count"),
        "c_sharp" => format!("{text}.Length"),
        _ => format!("{text}.length"),
    }
}

/// A text as an expression of a template's variable.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(name: &str, text: &str) -> (Document, usize) {
        let mut doc = Document::from_text(&text.replace('¦', ""));
        doc.set_language(jolt_util::machine_path::MachinePath::new(name));
        doc.parse(None);
        (doc, text.chars().position(|c| c == '¦').unwrap())
    }

    /// What a key gives, for the candidate with this number; `¦` is where it ends.
    fn expanded(name: &str, text: &str, index: usize) -> Option<String> {
        let (mut doc, caret) = document(name, text);
        let before: Vec<char> = doc.text(0, caret).chars().collect();
        let (length, key) = key_before(&before)?;
        let site = Site::new(&doc, caret - length..caret)?;
        let found = site.templates(true, &PostfixSettings::default()).into_iter().find(|found| found.form.key == key)?;
        let end = descriptions::applied(&mut doc, &site, &found.form, found.candidates.get(index))?;
        doc.replace(end, end, "¦");
        Some(doc.text(0, doc.len_chars()))
    }

    /// The names of a type that is imported where it is used are written short.
    fn in_java(statement: &str, index: usize) -> String {
        const START: &str =
            "class A {\n    void f(boolean b, int n, long l, String s, String[] xs, List<String> list, Object o, Exception x) {\n        ";
        let text = format!("{START}{statement}\n    }}\n}}\n");
        let text = expanded("A.java", &text, index).unwrap_or_else(|| "nothing".into());
        let text = text.strip_prefix(START).map(|text| text.trim_end_matches("\n    }\n}\n").to_owned()).unwrap_or(text);
        text.replace("\n        ", "\n")
    }

    #[test]
    fn java() {
        let cases = [
            ("b.if¦", "if (b) {\n    ¦\n}"),
            ("(n > 0).if¦", "if (n > 0) {\n    ¦\n}"),
            ("b.if¦;", "if (b) {\n    ¦\n}"),
            ("b.if¦\n        b = true;", "if (b) {\n    ¦\n}\nb = true;"),
            ("n.if¦", "nothing"),
            ("f(.if¦", "nothing"),
            ("n == 1 && b.else¦", "if (n != 1 || !b) {\n    ¦\n}"),
            ("xs.fori¦", "for (int i = 0; i < xs.length; i++) {\n    ¦\n}"),
            ("l.fori¦", "for (long i = 0; i < l; i++) {\n    ¦\n}"),
            ("list.forr¦", "for (int i = list.size() - 1; i >= 0; i--) {\n    ¦\n}"),
            ("n.forr¦", "for (int i = n; i > 0; i--) {\n    ¦\n}"),
            ("xs.for¦", "for (String string : xs) {\n    ¦\n}"),
            ("list.iter¦", "for (String string : list) {\n    ¦\n}"),
            ("s.nn¦", "if (s != null) {\n    ¦\n}"),
            ("n.null¦", "nothing"),
            ("s.sout¦", "System.out.println(s);¦"),
            ("s.soutv¦", "System.out.println(\"s = \" + s);¦"),
            ("s.trim().var¦", "String trim = s.trim();¦"),
            ("s.return¦", "return s;¦"),
            ("o.instanceof¦", "o instanceof  ? (() o)¦ : null;"),
            ("o.cast¦", "(() o)¦"),
            ("x.throw¦", "throw x;¦"),
            ("s.throw¦", "nothing"),
            ("Foo.new¦", "new Foo(¦)"),
            ("Foo(1).new¦", "new Foo(1)¦"),
            ("String t = n + 1.switch¦", "String t = switch (n + 1) {\n    ¦\n}"),
            ("f(1).try¦", "try {\n    f(1);¦\n} catch (Exception e) {\n    throw new RuntimeException(e);\n}"),
            ("int k = f(1).try¦", "try {\n    int k = f(1);¦\n} catch (Exception e) {\n    throw new RuntimeException(e);\n}"),
            ("f(1);.try¦", "try {\n    f(1);¦\n} catch (Exception e) {\n    throw new RuntimeException(e);\n}"),
        ];
        for (typed, wanted) in cases {
            assert_eq!(in_java(typed, 0), wanted, "{typed}");
        }
        assert_eq!(in_java("String t = s.opt¦;", 0).split_once("class").unwrap().0, "import java.util.Optional;\n\n",);
        assert_eq!(in_java("f(s.trim().var¦);", 0), "String trim = s.trim();\nf(trim¦);");
        assert_eq!(in_java("b || n > 1.not¦", 0), "b || n <= 1¦");
        assert_eq!(in_java("b || n > 1.not¦", 1), "!b && n <= 1¦");
    }

    #[test]
    fn other_languages() {
        let cases = [
            ("a.py", "def f(xs):\n    xs.for¦\n", "def f(xs):\n    for x in xs:\n        ¦\n"),
            ("a.py", "def f(a, b):\n    a + b.return¦\n", "def f(a, b):\n    return a + b¦\n"),
            ("a.py", "f(1).main¦\n", "if __name__ == '__main__':\n    f(1)¦\n"),
            ("a.py", "x = xs.compl¦\n", "x = [x for x in xs]¦\n"),
            ("a.py", "x == 1.ifn¦\n", "if x == 1 is None:\n    ¦\n"),
            ("a.js", "function f(xs) {\n    xs.for¦\n}\n", "function f(xs) {\n    for (const x of xs) {\n        ¦\n    }\n}\n"),
            ("a.ts", "f(g(1).const¦);\n", "const g = g(1);\nf(g¦);\n"),
            (
                "a.cs",
                "class A { void F(int[] xs) {\n    xs.forr¦\n} }\n",
                "class A { void F(int[] xs) {\n    for (var i = xs.Length - 1; i >= 0; i--) {\n        ¦\n    }\n} }\n",
            ),
            ("a.cpp", "void f(int a) {\n    a.sizeof¦\n}\n", "nothing"),
            ("a.c", "void f(int a) {\n    a.while¦\n}\n", "void f(int a) {\n    while (a) {\n        ¦\n    }\n}\n"),
            (
                "a.go",
                "package a\n\nfunc f(xs []int) {\n\txs.for¦\n}\n",
                "package a\n\nfunc f(xs []int) {\n\tfor _, x := range xs {\n\t\t¦\n\t}\n}\n",
            ),
            (
                "a.go",
                "package a\n\nfunc f(err error) {\n\terr.err¦\n}\n",
                "package a\n\nfunc f(err error) {\n\tif err != nil {\n\t\treturn err¦\n\t}\n}\n",
            ),
            ("a.rs", "fn f(a: bool) {\n    a.if¦\n}\n", "fn f(a: bool) {\n    if a {\n        ¦\n    }\n}\n"),
            ("a.rs", "fn f(a: u8) {\n    g(h(a).let¦);\n}\n", "fn f(a: u8) {\n    let h = h(a);\n    g(h¦);\n}\n"),
            ("a.rs", "fn f(a: u8) {\n    0..a.if¦\n}\n", "nothing"),
            ("a.rs", "fn f(a: u8) {\n    0..a.for¦\n}\n", "fn f(a: u8) {\n    for value in 0..a {\n        ¦\n    }\n}\n"),
        ];
        for (name, text, wanted) in cases {
            assert_eq!(expanded(name, text, 0).as_deref().unwrap_or("nothing"), wanted, "{text}");
        }
    }

    /// The keys that are suggested after an expression.
    fn keys(statement: &str) -> String {
        let text = format!("class A {{\n    void f(boolean a, int n, String[] xs) {{\n        {statement}\n    }}\n}}\n");
        let (doc, caret) = document("A.java", &text);
        let site = Site::new(&doc, caret - 1..caret).unwrap();
        site.templates(false, &PostfixSettings::default()).iter().map(|found| found.form.key.to_string()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn suggested_as_in_intellij() {
        // As the reference build lists them, but for `field`, which isn't ported.
        assert_eq!(keys("a.¦"), "! arg assert cast castvar else if iop lambda not opt par return serr souf sout soutv try var while");
        assert_eq!(keys("n.¦"), "arg cast castvar fori forr iop lambda opt par return serr souf sout soutv switch try var");
        assert_eq!(
            keys("xs.¦"),
            "arg cast castvar for fori forr inst instanceof iop iter lambda nn notnull null opt par reqnonnull return serr souf sout soutv \
             stream synchronized toList toList try var"
        );
        assert_eq!(keys("int k = n.¦"), "arg cast opt par switch try var");
        assert_eq!(keys("f(a.¦);"), "! arg cast not opt par var");
        assert_eq!(keys("(a && n > 1).¦"), "! assert cast castvar else if iop lambda not par return serr souf sout soutv try var while");
    }

    fn with(own: OwnTemplate) -> PostfixSettings {
        PostfixSettings { own: vec![own], ..PostfixSettings::default() }
    }

    fn own(text: &str, conditions: Vec<Condition>, topmost: bool) -> PostfixSettings {
        let body = Body { text: text.to_owned(), conditions, topmost };
        with(OwnTemplate { group: "java".into(), id: new_id("mine", |_| false), key: "mine".into(), body: Some(body) })
    }

    /// The keys at `¦` that settings give, or what the first of them makes of the text.
    fn with_own(settings: &PostfixSettings, text: &str) -> Option<String> {
        let (mut doc, caret) = document("a.java", &format!("class A {{ void f(int n, boolean b, String s) {{ {text} }} }}"));
        let before: Vec<char> = doc.text(0, caret).chars().collect();
        let (length, key) = key_before(&before)?;
        let site = Site::new(&doc, caret - length..caret)?;
        let found = site.templates(true, settings).into_iter().find(|found| found.form.key == key)?;
        descriptions::applied(&mut doc, &site, &found.form, found.candidates.first())?;
        let text = doc.text(0, doc.len_chars());
        Some(text[text.find(") {").unwrap() + 4..text.len() - 4].to_owned())
    }

    #[test]
    fn own_templates_expand() {
        let text = |conditions, topmost| own("use($EXPR$, $MORE$)$END$", conditions, topmost);
        assert_eq!(with_own(&text(vec![], false), "int a = n + 1.mine¦;").as_deref(), Some("int a = n + use(1, );"));
        assert_eq!(with_own(&text(vec![Condition::Boolean], false), "g(b.mine¦);").as_deref(), Some("g(use(b, ));"));
        assert_eq!(with_own(&text(vec![Condition::Boolean], false), "g(n.mine¦);"), None);
        assert_eq!(
            with_own(&text(vec![Condition::Named("java.lang.String".into())], false), "g(s.mine¦);").as_deref(),
            Some("g(use(s, ));")
        );
        assert_eq!(with_own(&text(vec![], true), "g(b.mine¦);"), None);
        assert_eq!(with_own(&own("use($EXPR$);", vec![], true), "b.mine¦").as_deref(), Some("use(b);"));
    }

    #[test]
    fn bundled_templates_can_have_another_key_or_be_off() {
        let mut settings = with(OwnTemplate { group: "java".into(), id: "if".into(), key: "when".into(), body: None });
        assert_eq!(with_own(&settings, "b.if¦"), None);
        assert!(with_own(&settings, "b.when¦").unwrap().starts_with("if (b) {"));
        settings.disabled.insert(("java".into(), "if".into()));
        assert_eq!(with_own(&settings, "b.when¦"), None);
        assert_eq!(settings.forms("java").len(), bundled("java").len());
    }
}
