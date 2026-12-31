// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - java/java-impl/src/com/intellij/codeInsight/completion/commands/impl/JavaExtractConstantFieldParameterVariableMethodCompletionCommand.kt,
//   and the other commands beside it
// - platform/lang-impl/src/com/intellij/codeInsight/completion/command/CommandCompletionLookupElement.kt
// - platform/lang-impl/src/com/intellij/codeInsight/completion/command/CommandCompletionProvider.kt
// - platform/lang-impl/src/com/intellij/codeInsight/completion/command/commands/PsiElementCommentCompletionCommand.kt, and the other
//   commands beside it
// - platform/structure-view-impl/backend/src/completion/commands/ViewStructureCompletionCommandProvider.kt

//! Command completion: actions that are offered after a dot behind the code they are for, or two.

use std::ops::Range;

use jolt_syntax::Subject;

use crate::surrounding::{Surrounding, statement_surroundings};
use crate::{Document, comments};

/// How far before the caret the dots can be (`maxPathFind`).
const FARTHEST: usize = 30;
/// The longest name of one.
const LONGEST_NAME: usize = 50;
/// `STANDARD_MEAN_PRIORITY`, which is taken from a command's priority, and `DEFAULT_PRIORITY`, which one without has.
const MEAN: i32 = 100;
const WITHOUT_PRIORITY: i32 = -150;

/// What is typed to get commands (`InvocationCommandType`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    /// With the dots, up to the caret.
    pub range: Range<usize>,
    /// How many dots there are: with two, only commands are wanted. With none, it is all that is in its line.
    pub dots: usize,
}

impl Invocation {
    /// `findActualIndex` and `findCommandCompletionType` for the text before the caret.
    pub fn find(doc: &Document, caret: usize) -> Option<Self> {
        let (line, _) = doc.position_of(caret);
        let from = doc.char_index(line, 0).saturating_sub(1).min(caret.saturating_sub(FARTHEST + 3));
        let text: Vec<char> = doc.text(from, caret).chars().collect();
        let (length, dots) = Self::before(&text)?;
        Some(Self { range: caret - length..caret, dots })
    }

    fn before(text: &[char]) -> Option<(usize, usize)> {
        let at = |back: usize| text.len().checked_sub(back).and_then(|at| text.get(at)).copied();
        let mut length = match (at(2), at(1)) {
            (Some('.'), Some('.')) => 2,
            (_, Some('.')) => 1,
            _ => 0,
        };
        if length == 0 {
            for back in 2..=FARTHEST {
                match at(back) {
                    Some('.') => {
                        length = if at(back + 1) == Some('.') { back + 1 } else { back };
                        break;
                    }
                    Some(c) if c.is_alphanumeric() || c == ' ' => {}
                    _ => break,
                }
            }
        }
        if length > 0 {
            let is_double = length >= 2 && at(length - 1) == Some('.');
            // Three are something else.
            return (at(length + 1) != Some('.') || !is_double).then_some((length, if is_double { 2 } else { 1 }));
        }
        let typed = text.iter().rev().take_while(|c| c.is_alphabetic() || matches!(c, ' ' | '\t' | '\'')).count();
        if typed == 0 || at(typed + 1) != Some('\n') {
            return None;
        }
        let blank = text[text.len() - typed..].iter().take_while(|c| c.is_whitespace()).count();
        (blank < typed).then_some((typed - blank, 0))
    }

    /// The characters of the name typed so far.
    pub fn typed(&self) -> Range<usize> {
        self.range.start + self.dots..self.range.end
    }
}

/// What a command does, once what was typed for it is gone. Places are of the text without that.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    /// An editor or workbench action at a place, or with something selected.
    Perform(&'static str, Range<usize>),
    /// Formats a part of the text.
    Format(Range<usize>),
    CommentBlock(Range<usize>),
    CommentLines(Range<usize>),
    Surround(Surrounding),
    Delete(Range<usize>),
    /// One of the actions that a provider found, by its index.
    Found(usize),
}

/// `CompletionCommand`.
#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    pub name: String,
    /// Other names, which it is also found by.
    pub synonyms: Vec<&'static str>,
    /// Where it is among the others: the highest is first.
    pub priority: i32,
    /// The severity of what it fixes says its icon.
    pub icon: &'static str,
    /// The action whose shortcut shows.
    pub shortcut: Option<&'static str>,
    /// What it is about (`highlightInfo`).
    pub target: Option<Range<usize>>,
    pub act: Act,
}

/// `AllIcons.Actions.IntentionBulbGrey`.
pub const GRAY_BULB: &str = "expui/codeInsight/intentionBulbGrey.svg";

/// What can be done in the file, which its language and its servers say.
#[derive(Debug, Clone, Default)]
pub struct Abilities {
    pub formats: bool,
    pub renames: bool,
    pub organizes_imports: bool,
    pub navigates: bool,
    pub has_types: bool,
    pub documents: bool,
    pub shows_parameters: bool,
    pub has_structure: bool,
    pub has_templates: bool,
}

/// The name of an action as a command's (`ActionCompletionCommand.presentableName`).
pub fn name_of_action(text: &str) -> String {
    let text = text.trim_end_matches('\u{2026}').trim_end_matches("...").to_lowercase();
    let mut chars = text.chars();
    chars.next().map_or(String::new(), |first| first.to_uppercase().chain(chars).collect())
}

/// `createLookupElements`: the name in the list.
pub fn shown_name(name: &str) -> String {
    let name = name.trim_end_matches("...").trim_end_matches('\u{2026}').trim();
    match name.char_indices().nth(LONGEST_NAME) {
        Some((end, _)) => format!("{}\u{2026}", &name[..end]),
        None => name.to_owned(),
    }
}

impl Command {
    pub fn new(name: impl Into<String>, priority: Option<i32>, act: Act) -> Self {
        let priority = priority.map_or(WITHOUT_PRIORITY, |priority| priority - MEAN);
        Self { name: name.into(), synonyms: Vec::new(), priority, icon: GRAY_BULB, shortcut: None, target: None, act }
    }

    fn also(mut self, synonyms: &[&'static str]) -> Self {
        self.synonyms = synonyms.to_vec();
        self
    }

    fn with_shortcut(mut self, action: &'static str) -> Self {
        self.shortcut = Some(action);
        self
    }

    pub fn about(mut self, target: Range<usize>) -> Self {
        self.target = Some(target);
        self
    }

    /// Each name with all of them: one entry of the list is for each (`createLookupElements`).
    pub fn tags(&self) -> Vec<String> {
        let name = shown_name(&self.name);
        let others = self.synonyms.iter().filter(|synonym| **synonym != name).map(|synonym| (*synonym).to_owned());
        std::iter::once(name.clone()).chain(others).collect()
    }
}

/// The texts that stand for the name `index` of a command (`getAllLookupStrings`).
pub fn texts_of(tags: &[String], index: usize) -> Vec<String> {
    let mut texts = forms(&tags[index]);
    texts.push(tags[0].clone());
    texts
}

/// `LimitedToleranceMatcher`: whether the `index`th of a command's names is the one to list it by for what is typed.
/// `fragments` tells what of a text matches it.
pub fn is_listed(typed: &str, tags: &[String], index: usize, fragments: &impl Fn(&str) -> Option<Vec<Range<usize>>>) -> bool {
    let matches = |tag: &String| forms(tag).iter().any(|form| is_match(typed, form, fragments));
    if !texts_of(tags, index).iter().any(|text| fragments(text).is_some()) || !matches(&tags[index]) {
        return false;
    }
    if let Some(whole) = tags.iter().position(|tag| tag.to_lowercase() == typed.to_lowercase()) {
        return whole == index;
    }
    !tags[..index].iter().any(matches)
}

/// `generateSynonyms`: a name, and it without signs and without spaces.
fn forms(tag: &str) -> Vec<String> {
    let is_sign = |c: char| matches!(c, '\'' | '"' | '_' | '-');
    let mut forms = vec![tag.to_owned()];
    for form in [tag.trim().replace(is_sign, ""), tag.trim().replace(|c| is_sign(c) || c == ' ', "")] {
        if !forms.contains(&form) {
            forms.push(form);
        }
    }
    forms
}

/// `matched`: what is typed is near the start of the text or of a longer word in it, or matches it from the start of one.
fn is_match(typed: &str, form: &str, fragments: &impl Fn(&str) -> Option<Vec<Range<usize>>>) -> bool {
    let words = form.split(' ').filter(|word| form.contains(' ') && word.chars().count() >= 4);
    std::iter::once(form).chain(words).any(|text| {
        let (lower, wanted) = (text.to_lowercase(), typed.to_lowercase());
        if lower.find(&wanted).is_some_and(|at| lower[..at].chars().count() < 3) {
            return true;
        }
        let chars: Vec<char> = text.chars().collect();
        fragments(text).into_iter().flatten().any(|range| {
            range.len() == typed.chars().count()
                && range.start + 1 < chars.len()
                && (range.start <= 1 || !chars[range.start].is_lowercase() || !chars[range.start - 1].is_alphabetic())
        })
    })
}

/// The languages where two dots can be code of their own, so that they don't ask for commands only
/// (`supportFiltersWithDoublePrefix`).
pub fn has_ranges(language: &str) -> bool {
    matches!(language, "rust" | "c_sharp" | "ruby")
}

/// Whether what is typed can be for commands where it is, and not code (`CommandCompletionFactory.isApplicable`).
fn is_applicable(doc: &Document, at: usize, dots: usize, subject: &Subject) -> bool {
    let Some(syntax) = doc.syntax() else { return false };
    let language = syntax.language().name;
    // Its texts end with dots.
    if matches!(language, "markdown") || subject.in_string || subject.comment.is_some() && dots < 2 {
        return false;
    }
    if dots == 0 {
        return true;
    }
    let (line, column) = doc.position_of(at);
    let before = doc.line_slice(line, 0, column);
    let Some(last) = before.trim_end().chars().next_back() else {
        // `..Default::default()` and `...rest`, but in a list of statements or declarations.
        return subject.in_list;
    };
    // What a list, a pattern or a path can go on with.
    let is_open = matches!(last, '(' | '[' | ',' | '=' | ':' | '&' | '|' | '<' | '+' | '-' | '*' | '/' | '!' | '?' | '.');
    let is_list = is_open || last == '{' && !subject.in_list || last == '>' && !matches!(language, "html" | "xml");
    let is_range = dots == 2 && has_ranges(language) && !subject.ends_statement && !matches!(last, '}' | ';') && !subject.is_declared;
    // `from .. import`, and a path in a shell.
    let is_path = language == "python" && before.trim_start().starts_with("from ") || language == "bash" && before.ends_with(' ');
    !(is_list && subject.comment.is_none()) && !is_range && !is_path
}

/// The commands for what is before `at`, in a text without what was typed for them. `texts` tells an action's name.
pub fn commands(
    doc: &Document,
    at: usize,
    dots: usize,
    can: &Abilities,
    texts: &dyn Fn(&str) -> String,
) -> Option<(Subject, Vec<Command>)> {
    let syntax = doc.syntax()?;
    let rope = doc.rope();
    let subject = syntax.subject(rope, rope.char_to_byte(at))?;
    if !is_applicable(doc, at, dots, &subject) {
        return None;
    }
    let chars = |range: &Range<usize>| rope.byte_to_char(range.start)..rope.byte_to_char(range.end);
    let typing = syntax.language().typing();
    let (line, column) = doc.position_of(at);
    let is_blank = doc.line_slice(line, 0, column).trim().is_empty();
    let action = |id: &'static str, priority: Option<i32>, place: Range<usize>| {
        Command::new(name_of_action(&texts(id)), priority, Act::Perform(id, place)).with_shortcut(id)
    };
    let mut found = Vec::new();

    if can.formats {
        let target = chars(&subject.around);
        found.push(
            Command::new(name_of_action(&texts("ReformatCode")), None, Act::Format(target.clone()))
                .also(&["Format"])
                .with_shortcut("ReformatCode")
                .about(target),
        );
    }
    let is_import = |line: usize| {
        let text = doc.line(line);
        ["import ", "use ", "from ", "using ", "#include"].iter().any(|word| text.trim_start().starts_with(word))
    };
    if can.organizes_imports && (is_blank && subject.in_list || is_import(line)) {
        found.push(action("OptimizeImports", Some(-100), at..at).also(&["Optimize imports"]));
    }
    if can.has_structure {
        // `CodeInsightBundle`'s texts from here on, where they aren't an action's.
        let synonyms = ["File Structure", "Go to members", "Show structure"];
        found.push(
            Command::new("Go to members", Some(-150), Act::Perform("FileStructurePopup", at..at))
                .also(&synonyms)
                .with_shortcut("FileStructurePopup"),
        );
    }
    if can.has_templates && (is_blank && subject.in_list || subject.comment.is_some()) {
        let synonyms = ["Show live templates", "Insert live template", "Live template"];
        found.push(
            Command::new("Show live templates", Some(-150), Act::Perform("InsertLiveTemplate", at..at))
                .also(&synonyms)
                .with_shortcut("InsertLiveTemplate"),
        );
    }
    if dots == 0 {
        return Some((subject, found));
    }

    if let Some(whole) = subject.whole.as_ref().map(chars) {
        let is_line_comment = subject.comment == Some(true);
        if typing.block_comment.is_some() && !is_line_comment {
            let name = if subject.comment.is_some() { "Uncomment" } else { "Comment with block comment" };
            let command = Command::new(name, None, Act::CommentBlock(whole.clone())).also(&["Comment/uncomment by block comment"]);
            found.push(command.with_shortcut("CommentByBlockComment").about(whole.clone()));
        }
        if typing.line_comment.is_some() && is_line_comment {
            let command = Command::new("Uncomment line", None, Act::Perform("CommentByLineComment", at..at)).also(&["Toggle comment"]);
            found.push(command.with_shortcut("CommentByLineComment").about(whole.clone()));
        }
        let ((first, column), (last, _)) = (doc.position_of(whole.start), doc.position_of(whole.end));
        let starts_line = doc.line_slice(first, 0, column).trim().is_empty();
        // Without comments of the other kind, one line will do.
        let has_lines = first < last || typing.block_comment.is_none();
        if typing.line_comment.is_some() && subject.comment.is_none() && (subject.follows_comment || starts_line && has_lines) {
            let command = Command::new("Comment with line comment", None, Act::CommentLines(whole.clone()));
            found.push(command.with_shortcut("CommentByLineComment").about(whole));
        }
    }
    if subject.comment.is_some() {
        return Some((subject, found));
    }

    let name = subject.name.as_ref().map(chars);
    let owner = subject.owner.as_ref().map(chars);
    if can.renames
        && let Some(name) = name.clone().or(owner)
    {
        found.push(action("RenameElement", None, name.start..name.start).also(&["Rename", "Change name"]).about(name));
    }
    if let Some(name) = name {
        let end = name.end..name.end;
        if can.navigates && !subject.is_declared {
            let command = Command::new("Go to declaration", Some(-100), Act::Perform("GotoDeclaration", end.clone()));
            found.push(command.also(&["Find declaration"]).with_shortcut("GotoDeclaration").about(name.clone()));
        }
        if can.navigates && subject.is_declared {
            found.push(action("ShowUsages", Some(-100), end.clone()).also(&["Show usages", "Find usages", "Usage"]).about(name.clone()));
        }
        if can.documents && subject.is_declared {
            found.push(action("QuickJavaDoc", Some(-100), end.clone()).also(&["documentation", "quick documentation"]).about(name.clone()));
        }
        if can.has_types && subject.is_declared && doc.text(name.start, name.end).starts_with(char::is_uppercase) {
            found.push(action("TypeHierarchy", Some(-100), end.clone()).about(name.clone()));
        }
        if subject.is_declared && !subject.is_local {
            let command = Command::new("Copy reference", Some(-150), Act::Perform("CopyReference", end));
            found.push(command.also(&["Copy FQN"]).with_shortcut("CopyReference").about(name));
        }
    }
    if can.shows_parameters && subject.in_arguments {
        found.push(action("ParameterInfo", Some(-100), at..at).also(&["Parameter info", "Show parameters"]));
    }
    if let Some(removable) = subject.removable.as_ref().map(chars) {
        let command = Command::new("Delete element", Some(-100), Act::Delete(removable.clone()));
        found.push(command.also(&["delete", "remove"]).about(removable));
    }
    if subject.ends_statement {
        found.extend(surround_commands(doc, at));
    }
    Some((subject, found))
}

/// `AbstractSurroundWithCompletionCommandProvider`: what can go around the statement that ends at `at`.
fn surround_commands(doc: &Document, at: usize) -> Vec<Command> {
    let (line, _) = doc.position_of(at);
    let text = doc.line(line);
    let indent = text.chars().take_while(|c| c.is_whitespace()).count();
    let start = doc.char_index(line, indent);
    let end = doc.char_index(line, text.trim_end().chars().count());
    // As without a selection: the statements of the line.
    let found = statement_surroundings(doc, start.min(end)..end);
    let found = found.into_iter().filter(|found| found.range.end >= at).map(|with| {
        let (name, target) = (format!("Surround with '{}'", with.name), with.range.clone());
        Command::new(name, None, Act::Surround(with)).also(&["surround with"]).with_shortcut("SurroundWith").about(target)
    });
    found.collect()
}

/// The lines that a deleted range leaves empty go with it.
pub fn range_to_delete(doc: &Document, range: &Range<usize>) -> Range<usize> {
    let ((first, column), (last, end)) = (doc.position_of(range.start), doc.position_of(range.end));
    let is_alone = doc.line_slice(first, 0, column).trim().is_empty() && doc.line_slice(last, end, doc.line_len(last)).trim().is_empty();
    if !is_alone {
        return range.clone();
    }
    if last + 1 < doc.line_count() {
        doc.char_index(first, 0)..doc.char_index(last + 1, 0)
    } else if first > 0 {
        doc.char_index(first - 1, doc.line_len(first - 1))..doc.len_chars()
    } else {
        0..doc.len_chars()
    }
}

/// The text after a command, if it is known without asking anyone, for its preview.
pub fn after(doc: &Document, act: &Act) -> Option<String> {
    let mut after = doc.clone();
    let commented = |doc: &Document, range: &Range<usize>, lines: bool| {
        let selections = std::slice::from_ref(range);
        if lines { comments::toggle_lines(doc, selections, false) } else { comments::toggle_blocks(doc, selections) }
    };
    let edits = match act {
        Act::CommentBlock(range) => commented(doc, range, false)?.edits,
        Act::CommentLines(range) => commented(doc, range, true)?.edits,
        Act::Surround(with) => vec![(with.range.clone(), with.text.clone())],
        Act::Delete(range) => vec![(range_to_delete(doc, range), String::new())],
        _ => return None,
    };
    let mut edits = edits;
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
    edits.iter().for_each(|(range, text)| after.replace(range.start, range.end, text));
    Some(after.rope().to_string())
}

#[cfg(test)]
mod tests {
    use jolt_util::machine_path::MachinePath;

    use super::*;

    fn before(text: &str) -> Option<(usize, usize)> {
        Invocation::before(&text.chars().collect::<Vec<_>>())
    }

    #[test]
    fn dots_before_the_caret() {
        assert_eq!(before("total."), Some((1, 1)));
        assert_eq!(before("total.."), Some((2, 2)));
        assert_eq!(before("total..."), None);
        assert_eq!(before("total.re"), Some((3, 1)));
        assert_eq!(before("total..re co"), Some((7, 2)));
        assert_eq!(before("total...re"), None);
        assert_eq!(before("total"), None);
        assert_eq!(before("a.b()"), None);
        assert_eq!(before(&format!("a..{}", "b".repeat(28))), Some((30, 2)));
        assert_eq!(before(&format!("a..{}", "b".repeat(31))), None);
    }

    #[test]
    fn a_word_alone_in_its_line() {
        assert_eq!(before("{\n    ref"), Some((3, 0)));
        assert_eq!(before("{\n    ref co"), Some((6, 0)));
        assert_eq!(before("{\n    "), None);
        assert_eq!(before("ref"), None);
        assert_eq!(before("{\n    a = ref"), None);
    }

    fn document(name: &str, text: &str) -> (Document, usize) {
        let at = text.find('|').unwrap();
        let mut doc = Document::from_text(&text.replacen('|', "", 1));
        doc.set_language(MachinePath::new(std::path::Path::new(name)));
        doc.parse(None);
        (doc, at)
    }

    fn all() -> Abilities {
        Abilities {
            formats: true,
            renames: true,
            organizes_imports: true,
            navigates: true,
            has_types: true,
            documents: true,
            shows_parameters: true,
            has_structure: true,
            has_templates: true,
        }
    }

    fn found(name: &str, text: &str, dots: usize) -> Vec<Command> {
        let (doc, at) = document(name, text);
        let mut found = commands(&doc, at, dots, &all(), &|id| id.to_owned()).map_or(Vec::new(), |(_, found)| found);
        found.sort_by(|a, b| b.priority.cmp(&a.priority).then_with(|| jolt_ui::strings::natural_compare(&a.name, &b.name)));
        found
    }

    fn names(name: &str, text: &str) -> Vec<String> {
        found(name, text, 2).into_iter().map(|found| found.name).filter(|name| !name.starts_with("Surround with")).collect()
    }

    // What IntelliJ lists there, but for what only a server can tell or Jolt lacks.
    #[test]
    fn commands_of_java() {
        let within =
            |code: &str| names("A.java", &format!("class A {{\n    int size;\n    void f(int total) {{\n        {code}\n    }}\n}}\n"));
        let use_of =
            ["Comment with block comment", "Reformatcode", "Renameelement", "Delete element", "Go to declaration", "Go to members"];
        assert_eq!(within("total|"), use_of);
        assert_eq!(within("return 1;|"), ["Comment with block comment", "Reformatcode", "Delete element", "Go to members"]);
        assert_eq!(within("f(1|);"), ["Comment with block comment", "Reformatcode", "Parameterinfo", "Go to members"]);
        assert_eq!(within("if (a) {\n            b();\n        }|")[..2], ["Comment with block comment", "Comment with line comment"]);
        assert_eq!(within("|"), ["Reformatcode", "Optimizeimports", "Go to members", "Show live templates"]);
        assert_eq!(within("// note|"), ["Reformatcode", "Uncomment line", "Go to members", "Show live templates"]);
        assert_eq!(names("A.java", "class A| {\n}\n")[1..5], ["Reformatcode", "Renameelement", "Quickjavadoc", "Showusages"]);
        assert_eq!(
            names("A.java", "class A {\n    void f() {\n    }|\n}\n"),
            ["Comment with block comment", "Comment with line comment", "Reformatcode", "Renameelement", "Delete element", "Go to members"]
        );
    }

    #[test]
    fn statements_can_be_surrounded() {
        let with = |code: &str| {
            let found = found("A.java", &format!("class A {{\n    void f(int total) {{\n        {code}\n    }}\n}}\n"), 1).into_iter();
            found.filter(|found| found.name.starts_with("Surround with")).map(|found| found.name).collect::<Vec<_>>()
        };
        assert_eq!(with("f(1)|;").len(), 11);
        assert_eq!(with("f(1);|")[0], "Surround with 'do / while'");
        assert!(with("f(1|);").is_empty());
    }

    #[test]
    fn dots_that_are_code() {
        let has = |name: &str, text: &str, dots: usize| !found(name, text, dots).is_empty();
        assert!(!has("a.rs", "fn f() {\n    for i in 0| {}\n}\n", 2));
        assert!(!has("a.rs", "fn f() {\n    let b = &a[1|];\n}\n", 2));
        assert!(!has("a.rs", "fn f() {\n    let A { b, | } = c;\n}\n", 2));
        assert!(has("a.rs", "fn f() {\n    b(a)|\n}\n", 2));
        assert!(has("a.rs", "fn f() {\n    b(a|)\n}\n", 1));
        assert!(!has("a.js", "f([|]);\n", 1));
        assert!(has("a.js", "f([a|]);\n", 2));
        assert!(!has("a.py", "from | import b\n", 2));
        assert!(!has("a.js", "a = \"b|\";\n", 2));
        assert!(!has("a.js", "// b|\n", 1));
        assert!(has("a.js", "// b|\n", 2));
        assert!(!has("a.md", "Text|\n", 2));
    }

    #[test]
    fn entries_for_what_is_typed() {
        let fragments = |typed: &'static str| {
            let matcher = jolt_ui::name_matcher::MatcherBuilder::new(&format!("*{typed}")).build();
            move |text: &str| matcher.matching_fragments(text)
        };
        let listed = |typed: &'static str, tags: &[&str]| -> Vec<usize> {
            let tags: Vec<String> = tags.iter().map(|tag| (*tag).to_owned()).collect();
            (0..tags.len()).filter(|index| is_listed(typed, &tags, *index, &fragments(typed))).collect()
        };
        let delete = ["Delete element", "delete", "remove"];
        assert_eq!(listed("", &delete), [0]);
        assert_eq!(listed("del", &delete), [0]);
        assert_eq!(listed("re", &delete), [2]);
        assert_eq!(listed("delete", &delete), [1]);
        assert_eq!(listed("cr", &["Copy reference", "Copy FQN"]), [] as [usize; 0]);
        assert_eq!(listed("ref", &["Copy reference", "Copy FQN"]), [0]);
        assert_eq!(listed("dowh", &["Surround with 'do / while'", "surround with"]), [] as [usize; 0]);
    }

    #[test]
    fn what_a_command_leaves() {
        let left = |text: &str| {
            let (doc, at) = document("A.java", text);
            let (_, found) = commands(&doc, at, 1, &all(), &|id| id.to_owned()).unwrap();
            let delete = found.iter().find(|found| found.name == "Delete element").unwrap();
            after(&doc, &delete.act).unwrap()
        };
        assert_eq!(left("class A {\n    int a;|\n    int b;\n}\n"), "class A {\n    int b;\n}\n");
        assert_eq!(left("class A {\n    void f() { a(); b();| }\n}\n"), "class A {\n    void f() { a();  }\n}\n");
        assert_eq!(left("class A {\n}\nclass B {\n}|"), "class A {\n}");
    }
}
