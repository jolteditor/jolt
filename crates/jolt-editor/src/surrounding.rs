// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - java/java-impl/src/com/intellij/codeInsight/generation/surroundWith/JavaStatementsModCommandSurrounder.java, and the surrounders
//   beside it
// - json/backend/src/com/intellij/json/surroundWith/JsonSurrounderBase.java, and the surrounders beside it
// - platform/lang-impl/src/com/intellij/codeInsight/generation/surroundWith/SurroundWithHandler.java
// - platform/lang-impl/src/com/intellij/lang/customFolding/NetBeansCustomFoldingProvider.java
// - platform/lang-impl/src/com/intellij/lang/customFolding/VisualStudioCustomFoldingProvider.java
// - platform/lang-impl/src/com/intellij/lang/folding/CustomFoldingSurroundDescriptor.java
// - python/python-code-insight/src/com/jetbrains/python/refactoring/surround/surrounders/statements/PyStatementSurrounder.java, and the
//   surrounders beside it
// - python/python-code-insight/src/com/jetbrains/python/refactoring/surround/surrounders/expressions/PyExpressionSurrounder.java, and
//   the surrounders beside it

//! Surround With: what can go around the selected statements or expression, as changes of the text.

use std::ops::Range;

use jolt_syntax::{Expression, Place, Sort, Statements, Values};

use crate::Document;
use crate::unwrapping::{Built, indent_at};

/// Ranges are of characters.
#[derive(Debug, Clone, PartialEq)]
pub struct Surrounding {
    pub name: &'static str,
    pub range: Range<usize>,
    pub text: String,
    /// What to fill in, in the text after.
    pub places: Vec<Range<usize>>,
    /// Where the caret goes once they are, if not just to the first.
    pub end: Option<usize>,
}

/// A piece of code around another. In its text `$` is the code, `§` the statement with it, and `«»` are around what to fill in,
/// the caret ending at `¦`. A tab is a level of indentation.
struct Form {
    name: &'static str,
    text: &'static str,
    /// Whether declarations before it get a value (`generateInitializers`).
    initializes: bool,
}

const fn form(name: &'static str, text: &'static str) -> Form {
    Form { name, text, initializes: false }
}

const fn initializing(name: &'static str, text: &'static str) -> Form {
    Form { name, text, initializes: true }
}

// The names are `CodeInsightBundle`'s and `JavaBundle`'s `surround.with...`.
const IF: Form = initializing("if", "if («») {\n\t$\n}");
const IF_ELSE: Form = form("if / else", "if («») {\n\t$\n} else {\n}");
const WHILE: Form = initializing("while", "while («true») {\n\t$\n}");
const DO_WHILE: Form = form("do / while", "do {\n\t$\n} while («true»);");
const FOR: Form = initializing("for", "for («») {\n\t$\n}");
const TRY_FINALLY: Form = form("try / finally", "try {\n\t$\n} finally {\n\t«»\n}");
/// `JavaWithBlockSurrounder`'s.
const BLOCK: Form = form("{ }", "{\n\t$\n}«»");

const JAVA: [Form; 11] = [
    IF,
    IF_ELSE,
    WHILE,
    DO_WHILE,
    FOR,
    initializing("try / catch", "try {\n\t$\n} catch (Exception e) {\n\t«throw new RuntimeException(e);»\n}"),
    TRY_FINALLY,
    initializing("try / catch / finally", "try {\n\t$\n} catch (Exception e) {\n\t«throw new RuntimeException(e);»\n} finally {\n}"),
    form("synchronized", "synchronized («») {\n\t$\n}"),
    form("Runnable", "Runnable «runnable» = new Runnable() {\n\tpublic void run() {\n\t\t$\n\t}\n};¦"),
    BLOCK,
];
const C_SHARP: [Form; 10] = [
    IF,
    IF_ELSE,
    WHILE,
    DO_WHILE,
    FOR,
    initializing("try / catch", "try {\n\t$\n} catch (Exception e) {\n\t«throw;»\n}"),
    TRY_FINALLY,
    initializing("try / catch / finally", "try {\n\t$\n} catch (Exception e) {\n\t«throw;»\n} finally {\n}"),
    form("lock", "lock («») {\n\t$\n}"),
    BLOCK,
];
const SCRIPT: [Form; 9] = [
    IF,
    IF_ELSE,
    WHILE,
    DO_WHILE,
    FOR,
    form("try / catch", "try {\n\t$\n} catch (e) {\n\t«»\n}"),
    TRY_FINALLY,
    form("try / catch / finally", "try {\n\t$\n} catch (e) {\n\t«»\n} finally {\n}"),
    BLOCK,
];
const PHP: [Form; 9] = [
    IF,
    IF_ELSE,
    WHILE,
    DO_WHILE,
    FOR,
    form("try / catch", "try {\n\t$\n} catch (\\Exception $e) {\n\t«»\n}"),
    TRY_FINALLY,
    form("try / catch / finally", "try {\n\t$\n} catch (\\Exception $e) {\n\t«»\n} finally {\n}"),
    BLOCK,
];
const C: [Form; 6] = [IF, IF_ELSE, WHILE, DO_WHILE, FOR, BLOCK];
const CPP: [Form; 7] =
    [IF, IF_ELSE, WHILE, DO_WHILE, FOR, form("try / catch", "try {\n\t$\n} catch (const «std::exception»& e) {\n\t\n}"), BLOCK];
const RUST: [Form; 7] = [
    form("if", "if «» {\n\t$\n}"),
    form("if / else", "if «» {\n\t$\n} else {\n}"),
    form("while", "while «true» {\n\t$\n}"),
    form("loop", "loop {\n\t$\n}«»"),
    form("for", "for «_» in «» {\n\t$\n}¦"),
    form("unsafe", "unsafe {\n\t$\n}«»"),
    BLOCK,
];
const GO: [Form; 6] = [
    form("if", "if «» {\n\t$\n}"),
    form("if / else", "if «» {\n\t$\n} else {\n}"),
    form("for", "for «» {\n\t$\n}"),
    form("func() {...}()", "func() {\n\t$\n}()«»"),
    form("go func() {...}()", "go func() {\n\t$\n}()«»"),
    BLOCK,
];
const PYTHON: [Form; 5] = [
    form("if", "if «True»:\n\t$"),
    form("while", "while «True»:\n\t$"),
    form("return", "return $«»"),
    form("try / except", "try:\n\t$\nexcept:\n\t«pass»"),
    form("try / finally", "try:\n\t$\nfinally:\n\t«pass»"),
];

fn around_statements(language: &str) -> &'static [Form] {
    match language {
        "java" => &JAVA,
        "c_sharp" => &C_SHARP,
        "javascript" | "typescript" | "tsx" => &SCRIPT,
        "php" => &PHP,
        "c" => &C,
        "cpp" => &CPP,
        "rust" => &RUST,
        "go" => &GO,
        "python" => &PYTHON,
        _ => &[],
    }
}

/// Which expressions one can go around.
#[derive(Clone, Copy, PartialEq)]
enum For {
    /// All that have a value.
    Values,
    Conditions,
    /// Conditions that are statements, which it takes the place of.
    ConditionStatements,
    /// What can be missing, in a statement.
    Objects,
    /// `!(expr instanceof Type)`: all but conditions and numbers.
    Instances,
    /// Any statement, whatever its type.
    Statements,
}

type Around = (For, Form);

const PARENTHESES: Around = (For::Values, form("(expr)", "($)«»"));
const CAST: Around = (For::Values, form("((Type)expr)", "((«») $)¦"));
const NOT: Around = (For::Conditions, form("!(expr)", "!($)«»"));
const IF_IT: Around = (For::ConditionStatements, form("if (expr) {...}", "if ($) {\n\t«»\n}"));
const IF_IT_ELSE: Around = (For::ConditionStatements, form("if (expr) {...} else {...}", "if ($) {\n\t«»\n} else {\n}"));

const JAVA_AROUND: [Around; 7] = [
    PARENTHESES,
    CAST,
    NOT,
    (For::Instances, form("!(expr instanceof Type)", "!($ instanceof «»)¦")),
    IF_IT,
    IF_IT_ELSE,
    (For::Objects, form("if (expr != null) {...}", "if ($ != null) {\n\t§«»\n}")),
];
const C_SHARP_AROUND: [Around; 7] = [
    PARENTHESES,
    CAST,
    NOT,
    (For::Instances, form("!(expr is Type)", "!($ is «»)¦")),
    IF_IT,
    IF_IT_ELSE,
    (For::Objects, form("if (expr != null) {...}", "if ($ != null) {\n\t§«»\n}")),
];
const SCRIPT_AROUND: [Around; 5] =
    [PARENTHESES, NOT, IF_IT, IF_IT_ELSE, (For::Objects, form("if (expr != null) {...}", "if ($ != null) {\n\t§«»\n}"))];
const TYPED_SCRIPT_AROUND: [Around; 6] = [
    PARENTHESES,
    (For::Values, form("(expr as Type)", "($ as «»)¦")),
    NOT,
    IF_IT,
    IF_IT_ELSE,
    (For::Objects, form("if (expr != null) {...}", "if ($ != null) {\n\t§«»\n}")),
];
const C_AROUND: [Around; 6] =
    [PARENTHESES, CAST, NOT, IF_IT, IF_IT_ELSE, (For::Objects, form("if (expr != NULL) {...}", "if ($ != NULL) {\n\t§«»\n}"))];
const CPP_AROUND: [Around; 6] =
    [PARENTHESES, CAST, NOT, IF_IT, IF_IT_ELSE, (For::Objects, form("if (expr != nullptr) {...}", "if ($ != nullptr) {\n\t§«»\n}"))];
const RUST_AROUND: [Around; 9] = [
    PARENTHESES,
    (For::Values, form("(expr as Type)", "($ as «»)¦")),
    NOT,
    (For::Values, form("Some(expr)", "Some($)«»")),
    (For::Values, form("Ok(expr)", "Ok($)«»")),
    (For::ConditionStatements, form("if expr {...}", "if $ {\n\t«»\n}")),
    (For::ConditionStatements, form("if expr {...} else {...}", "if $ {\n\t«»\n} else {\n}")),
    (For::ConditionStatements, form("while expr {...}", "while $ {\n\t«»\n}")),
    (For::Statements, form("match expr {...}", "match $ {\n\t«»\n}")),
];
const GO_AROUND: [Around; 5] = [
    PARENTHESES,
    NOT,
    (For::ConditionStatements, form("if expr {...}", "if $ {\n\t«»\n}")),
    (For::ConditionStatements, form("if expr {...} else {...}", "if $ {\n\t«»\n} else {\n}")),
    (For::Objects, form("if expr != nil {...}", "if $ != nil {\n\t§«»\n}")),
];
const PYTHON_AROUND: [Around; 6] = [
    PARENTHESES,
    (For::Statements, form("if expr", "if $:\n\t«»")),
    (For::Statements, form("while expr", "while $:\n\t«»")),
    (For::Statements, form("if expr is None", "if $ is None:\n\t«»")),
    (For::Statements, form("if expr is not None", "if $ is not None:\n\t«»")),
    (For::Statements, form("len(expr)", "len($)«»")),
];

fn around_expression(language: &str) -> &'static [Around] {
    match language {
        "java" => &JAVA_AROUND,
        "c_sharp" => &C_SHARP_AROUND,
        "javascript" => &SCRIPT_AROUND,
        "typescript" | "tsx" => &TYPED_SCRIPT_AROUND,
        "php" => &C_SHARP_AROUND,
        "c" => &C_AROUND,
        "cpp" => &CPP_AROUND,
        "rust" => &RUST_AROUND,
        "go" => &GO_AROUND,
        "python" => &PYTHON_AROUND,
        _ => &[],
    }
}

/// `CustomFoldingProvider`s: the names and the comments' texts, with `?` for the description.
const REGIONS: [(&str, &str, &str); 2] =
    [("<editor-fold...> Comments", "<editor-fold desc=\"?\">", "</editor-fold>"), ("region...endregion Comments", "region ?", "endregion")];

/// Code with a `catch` whose exception isn't called as something that is there (`suggestUniqueVariableName`).
pub(crate) fn with_free_name(text: &str, doc: &Document, at: usize) -> String {
    let catches = "catch (Exception e)";
    let Some(syntax) = doc.syntax().filter(|_| text.contains(catches)) else { return text.to_owned() };
    let declared = syntax.declared(doc.rope(), doc.rope().char_to_byte(at));
    let is_free = |name: &String| declared.iter().all(|variable| variable.name != *name);
    let names = ["e", "ex"].into_iter().map(str::to_owned).chain((1..).map(|number| format!("e{number}")));
    let name = names.into_iter().find(is_free).unwrap_or_default();
    text.replace(catches, &format!("catch (Exception {name})")).replace("RuntimeException(e)", &format!("RuntimeException({name})"))
}

struct Maker<'a> {
    doc: &'a Document,
    /// Where statements and values start, each going on a line of its own.
    starts: Vec<usize>,
    level: String,
}

/// Code that goes in a form.
struct Code {
    before: &'static str,
    /// Pieces of the text, each with lines that follow it.
    pieces: Vec<(Range<usize>, Vec<String>)>,
    after: &'static str,
}

impl Code {
    fn of(range: Range<usize>) -> Self {
        Self { before: "", pieces: vec![(range, Vec::new())], after: "" }
    }
}

impl Maker<'_> {
    fn chars(&self, range: &Range<usize>) -> Range<usize> {
        let rope = self.doc.rope();
        rope.byte_to_char(range.start)..rope.byte_to_char(range.end)
    }

    fn write(&self, built: &mut Built, code: &Code, indent: &str) {
        built.push(code.before);
        let mut is_first = true;
        let mut next_line = |built: &mut Built| {
            if !std::mem::take(&mut is_first) {
                built.push("\n");
                built.push(indent);
            }
        };
        for (index, (range, after)) in code.pieces.iter().enumerate() {
            let inside = self.starts.iter().copied().filter(|start| range.start < *start && *start < range.end);
            let starts: Vec<_> = std::iter::once(range.start).chain(inside).chain([range.end]).collect();
            for (part, next) in starts.iter().zip(&starts[1..]).filter(|(part, next)| part < next) {
                let text = self.doc.text(*part, *next);
                let code = text.trim_end();
                // A comment beside a declaration that went stays in its line.
                let (line, column) = self.doc.position_of(*part);
                let is_beside =
                    ["//", "/*", "#"].iter().any(|sign| code.starts_with(sign)) && !self.doc.line_slice(line, 0, column).trim().is_empty();
                if index > 0 && part == &range.start && is_beside {
                    built.push(" ");
                } else {
                    next_line(built);
                }
                built.part(self.doc, *part..part + code.chars().count(), &indent_at(self.doc, *part), indent);
                // The empty lines after it stay.
                let breaks = text[code.len()..].matches('\n').count();
                built.push(&"\n".repeat(breaks.saturating_sub(1)));
            }
            for line in after {
                next_line(built);
                built.push(line);
            }
        }
        built.push(code.after);
    }

    /// Puts code in a form, in place of `range`; `first` are lines before it.
    fn make(&self, form: &Form, range: Range<usize>, first: &[String], code: &Code, statement: &Code, in_braces: bool) -> Surrounding {
        let indent = indent_at(self.doc, range.start);
        let mut built = Built::default();
        let (mut places, mut end) = (Vec::new(), None);
        for line in first {
            built.push(line);
            built.push("\n");
            built.push(&indent);
        }
        let text = with_free_name(form.text, self.doc, range.start);
        let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        if in_braces {
            lines.iter_mut().for_each(|line| line.insert(0, '\t'));
            lines.insert(0, "{".into());
            lines.push("}".into());
        }
        for (index, line) in lines.iter().enumerate() {
            let text = line.trim_start_matches('\t');
            let inner = format!("{indent}{}", self.level.repeat(line.len() - text.len()));
            if index > 0 {
                built.push("\n");
                built.push(&inner);
            }
            for (at, sign) in text.char_indices() {
                let here = range.start + built.length;
                match sign {
                    // PHP's variables start with one, too.
                    '$' if !text[at + 1..].starts_with(char::is_alphabetic) => self.write(&mut built, code, &inner),
                    '§' => self.write(&mut built, statement, &inner),
                    '«' => places.push(here..here),
                    '»' => places.last_mut().expect("it has started").end = here,
                    '¦' => end = Some(here),
                    _ => built.push(sign.encode_utf8(&mut [0; 4])),
                }
            }
        }
        Surrounding { name: form.name, range, text: built.text, places, end }
    }

    /// The statements without the declarations that go before them (`moveDeclarationsOut`).
    fn without_declarations(&self, statements: &Statements, range: &Range<usize>) -> Code {
        let mut code = Code { pieces: Vec::new(), ..Code::of(0..0) };
        let mut from = range.start;
        for declared in &statements.declared {
            let at = self.chars(&declared.range);
            let before = self.doc.text(from, at.start);
            code.pieces.push((from..from + before.trim_end().chars().count(), declared.assignments.clone()));
            let after = self.doc.text(at.end, range.end);
            from = at.end + after.chars().take_while(|char| char.is_whitespace()).count();
        }
        code.pieces.push((from..range.end, Vec::new()));
        code
    }

    fn around_statements(&self, statements: &Statements, language: &str, found: &mut Vec<Surrounding>) {
        let range = self.chars(&statements.range);
        for form in around_statements(language) {
            let mut code = self.without_declarations(statements, &range);
            if code.pieces.iter().all(|(range, after)| range.is_empty() && after.is_empty()) {
                continue;
            }
            let declared = statements.declared.iter();
            let first: Vec<_> =
                declared.map(|declared| if form.initializes { &declared.initialized } else { &declared.bare }).cloned().collect();
            if form.name == "return" {
                let Some(only) = &statements.returnable else { continue };
                code = Code::of(self.chars(only));
            }
            let is_block = form.name == BLOCK.name;
            if let Place::Arm { inner, value } = &statements.place {
                if let Some(inner) = inner {
                    code = Code::of(self.chars(inner));
                } else if value.as_ref().is_some_and(|value| value.start == statements.range.start)
                    && !matches!(form.name, "while" | "for" | "synchronized" | "Runnable")
                {
                    code.before = "yield ";
                }
            }
            // A case's value can be any of Rust's.
            let in_braces = matches!(statements.place, Place::Arm { .. }) && !is_block && language != "rust";
            let mut place = range.clone();
            let (line, column) = self.doc.position_of(range.start);
            let starts_line = self.doc.line_slice(line, 0, column).trim().is_empty();
            if statements.place != Place::List && is_block && starts_line && line > 0 {
                // It goes in the line of what it is in.
                place.start = self.doc.char_index(line - 1, self.doc.line_len(line - 1));
            }
            let mut made = self.make(form, place.clone(), &first, &code, &code, in_braces);
            if place.start < range.start {
                made.text.insert(0, ' ');
                made.places.iter_mut().for_each(|place| *place = place.start + 1..place.end + 1);
            }
            found.push(made);
        }
    }

    fn around_expression(&self, expression: &Expression, language: &str, found: &mut Vec<Surrounding>) {
        let sort = expression.sort;
        for (what, form) in around_expression(language) {
            let applies = match what {
                For::Values => sort != Sort::Nothing,
                For::Conditions => matches!(sort, Sort::Boolean | Sort::Unknown),
                For::ConditionStatements => matches!(sort, Sort::Boolean | Sort::Unknown) && expression.statement.is_some(),
                For::Statements => expression.statement.is_some(),
                For::Objects => matches!(sort, Sort::Object | Sort::Unknown) && expression.around.is_some(),
                For::Instances => matches!(sort, Sort::Object | Sort::Unknown),
            };
            if !applies {
                continue;
            }
            let own = self.chars(&expression.range);
            let mut code = Code::of(own.clone());
            if expression.is_loose && (form.text.contains(" $)¦") || form.text.starts_with("($ as")) {
                (code.before, code.after) = ("(", ")");
            }
            let around = expression.around.as_ref().map_or_else(|| own.clone(), |around| self.chars(around));
            let range = match what {
                For::ConditionStatements | For::Statements => expression.statement.as_ref().map_or(own, |statement| self.chars(statement)),
                For::Objects => around.clone(),
                _ => own,
            };
            found.push(self.make(form, range, &[], &code, &Code::of(around), false));
        }
    }

    fn around_values(&self, values: &Values, found: &mut Vec<Surrounding>) {
        let range = self.chars(&values.range);
        let code = Code::of(range.clone());
        let is_one = values.starts.len() == 1;
        let mut add = |form: Form| found.push(self.make(&form, range.clone(), &[], &code, &code, false));
        // `JsonBundle`'s.
        if values.are_properties {
            return add(form("Object Literal", "\"«property»\": {\n\t$\n}"));
        }
        if is_one {
            add(form("Object Literal", "{\n\t\"«property»\": $\n}"));
        }
        add(form("Array Literal", "[\n\t$\n]"));
        let text = self.doc.text(range.start, range.end);
        let escaped: String = text
            .chars()
            .flat_map(|char| match char {
                '"' | '\\' => vec!['\\', char],
                '\n' => vec!['\\', 'n'],
                '\r' => vec!['\\', 'r'],
                '\t' => vec!['\\', 't'],
                char => vec![char],
            })
            .collect();
        found.push(Surrounding { name: "Quotes", range: range.clone(), text: format!("\"{escaped}\""), places: Vec::new(), end: None });
    }

    /// `CustomFoldingRegionSurrounder.doSurround`.
    fn around_lines(&self, lines: &Range<usize>, found: &mut Vec<Surrounding>) {
        const DESCRIPTION: &str = "Description";
        let typing = self.doc.syntax().expect("it has been read").language().typing();
        let Some((prefix, suffix)) = typing.line_comment.map(|sign| (sign, "")).or(typing.block_comment) else { return };
        let range = self.chars(lines);
        let indent = indent_at(self.doc, range.start);
        for (name, start, end) in REGIONS {
            let count = |text: &str| text.chars().count();
            let at = range.start + count(prefix) + count(start.split('?').next().unwrap_or_default());
            let start = start.replace('?', DESCRIPTION);
            let text = self.doc.text(range.start, range.end);
            let text = format!("{prefix}{start}{suffix}\n{indent}{text}\n{indent}{prefix}{end}{suffix}");
            found.push(Surrounding { name, range: range.clone(), text, places: vec![at..at + count(DESCRIPTION)], end: None });
        }
    }
}

/// What can go around the statements of a line.
pub(crate) fn statement_surroundings(doc: &Document, line: Range<usize>) -> Vec<Surrounding> {
    find(doc, line, false, true)
}

/// What can go around `range`, which the user selected or is the text of the caret's line.
pub fn surroundings(doc: &Document, range: Range<usize>, is_selected: bool) -> Vec<Surrounding> {
    find(doc, range, is_selected, false)
}

fn find(doc: &Document, range: Range<usize>, is_selected: bool, only_statements: bool) -> Vec<Surrounding> {
    doc.parse(Some(crate::statement_moving::PARSE_BUDGET));
    let Some(syntax) = doc.syntax() else { return Vec::new() };
    let rope = doc.rope();
    let language = syntax.language().name;
    let what = syntax.surroundable(rope, rope.char_to_byte(range.start)..rope.char_to_byte(range.end), is_selected);
    let (columns, tabs) = doc.indent_style();
    let starts = what.statements.iter().flat_map(|found| &found.starts).chain(what.values.iter().flat_map(|found| &found.starts));
    let starts = starts.map(|start| rope.byte_to_char(*start)).collect();
    let maker = Maker { doc, starts, level: if tabs { "\t".to_owned() } else { " ".repeat(columns) } };
    let mut found = Vec::new();
    let statements = |found: &mut Vec<Surrounding>| {
        if let Some(statements) = &what.statements {
            maker.around_statements(statements, language, found);
        }
    };
    if only_statements {
        statements(&mut found);
        return found;
    }
    // The order of the languages' `surroundDescriptor`s.
    if language == "python" {
        statements(&mut found);
    }
    if let Some(expression) = &what.expression {
        maker.around_expression(expression, language, &mut found);
    }
    if language != "python" {
        statements(&mut found);
    }
    if let Some(values) = &what.values {
        maker.around_values(values, &mut found);
    }
    if let Some(lines) = &what.lines {
        maker.around_lines(lines, &mut found);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names of what can go around the text between two `|` or the line of one, and the text with one of them, places to
    /// fill in between `‹` and `›`.
    fn around(file: &str, text: &str, name: &str) -> (Vec<&'static str>, String) {
        let parts: Vec<&str> = text.split('|').collect();
        let count = |text: &str| text.chars().count();
        let mut doc = Document::from_text(&parts.concat());
        doc.set_language(jolt_util::machine_path::MachinePath::new(file));
        doc.parse(None);
        let is_selected = parts.len() == 3;
        let mut range = count(parts[0])..count(parts[0]) + if is_selected { count(parts[1]) } else { 0 };
        if !is_selected {
            let line = doc.position_of(range.start).0;
            range = doc.char_index(line, 0)..doc.char_index(line, doc.line_len(line));
        }
        let found = surroundings(&doc, range, is_selected);
        let with = found.iter().find(|with| with.name == name).unwrap();
        doc.replace(with.range.start, with.range.end, &with.text);
        for place in with.places.iter().rev() {
            doc.replace(place.end, place.end, "›");
            doc.replace(place.start, place.start, "‹");
        }
        (found.iter().map(|with| with.name).collect(), doc.rope().to_string())
    }

    #[track_caller]
    fn check(file: &str, text: &str, name: &str, expected: &str) {
        assert_eq!(around(file, text, name).1, expected);
    }

    #[test]
    fn statements() {
        check("a.rs", "fn f() {\n    a|();\n}\n", "if", "fn f() {\n    if ‹› {\n        a();\n    }\n}\n");
        // A comment and an empty line stay as they are, a string's lines too.
        check(
            "a.rs",
            "fn f() {\n    |a(); // b\n\n    c(\"d\n    e\");|\n}\n",
            "loop",
            "fn f() {\n    loop {\n        a(); // b\n\n        c(\"d\n    e\");\n    }‹›\n}\n",
        );
        check("a.go", "package a\n\nfunc f() {\n\ta|()\n}\n", "for", "package a\n\nfunc f() {\n\tfor ‹› {\n\t\ta()\n\t}\n}\n");
        check(
            "a.py",
            "def f():\n    # a\n    b|()\n",
            "try / except",
            "def f():\n    # a\n    try:\n        b()\n    except:\n        ‹pass›\n",
        );
        check("a.py", "def f():\n    b|()\n", "return", "def f():\n    return b()‹›\n");
        // The whole statement that a line starts.
        check("a.js", "if| (a) {\n  b();\n}\n", "while", "while (‹true›) {\n  if (a) {\n    b();\n  }\n}\n");
    }

    #[test]
    fn declarations_go_before_if_they_are_used_after() {
        let c = "void f() {\n    |int *a = b(), c;\n    d(a);|\n    e(a);\n}\n";
        check(
            "a.cpp",
            c,
            "if",
            "void f() {\n    int *a = nullptr, c;\n    if (‹›) {\n        a = b();\n        d(a);\n    }\n    e(a);\n}\n",
        );
        check("a.cpp", c, "{ }", "void f() {\n    int *a, c;\n    {\n        a = b();\n        d(a);\n    }‹›\n    e(a);\n}\n");
        check("a.ts", "|const a = b(); // c|\nd(a);\n", "if", "let a;\nif (‹›) {\n    a = b(); // c\n}\nd(a);\n");
        check("a.ts", "|const a = b();|\nd();\n", "if", "if (‹›) {\n    const a = b();\n}\nd();\n");
    }

    #[test]
    fn cases_after_an_arrow() {
        let text = "class A {\n    int f(int a) {\n        return switch (a) {\n            case 1 -> |b();|\n        };\n    }\n}\n";
        let (_, found) = around("A.java", text, "if");
        assert!(
            found.contains("case 1 -> {\n                if (‹›) {\n                    yield b();\n                }\n            }\n"),
            "{found}"
        );
        check(
            "a.rs",
            "fn f() {\n    match a {\n        1 => |b()|,\n    }\n}\n",
            "if",
            "fn f() {\n    match a {\n        1 => if ‹› {\n            b()\n        },\n    }\n}\n",
        );
    }

    #[test]
    fn expressions() {
        let text = |code: &str| ["class A {\n    void f(String s, boolean b, int i) {\n        ", code, "\n    }\n}\n"].concat();
        let names = |code: &str| {
            let names = around("A.java", &text(code), "(expr)").0;
            names.into_iter().filter(|name| !name.contains("Comments")).collect::<Vec<_>>().join(", ")
        };
        assert_eq!(names("g(|b|);"), "(expr), ((Type)expr), !(expr)");
        assert_eq!(names("g(|i|);"), "(expr), ((Type)expr)");
        assert_eq!(names("g(|s|);"), "(expr), ((Type)expr), !(expr instanceof Type), if (expr != null) {...}");
        assert_eq!(names("g(1 + |2 + i|);"), "(expr), ((Type)expr)");
        let made = |code: &str, name: &str| around("A.java", &text(code), name).1;
        assert_eq!(made("g(|i + 1|);", "((Type)expr)"), text("g(((‹›) (i + 1)));").replace(");\n", ");\n"));
        assert_eq!(made("g(|s|);", "if (expr != null) {...}"), text("if (s != null) {\n            g(s);‹›\n        }"));
        // A name of something is no expression.
        assert!(!around("A.java", &text("|g|(s);"), "region...endregion Comments").0.contains(&"(expr)"));
    }

    #[test]
    fn values_of_json() {
        let text = "{\n  \"a\": 1,\n  |\"b\": 2,\n  \"c\": 3|\n}\n";
        check("a.json", text, "Object Literal", "{\n  \"a\": 1,\n  \"‹property›\": {\n    \"b\": 2,\n    \"c\": 3\n  }\n}\n");
        check("a.json", "{\n  \"a\": |\"b\"|\n}\n", "Quotes", "{\n  \"a\": \"\\\"b\\\"\"\n}\n");
        check("a.json", "{\n  \"a\": |5|\n}\n", "Array Literal", "{\n  \"a\": [\n    5\n  ]\n}\n");
    }

    #[test]
    fn regions() {
        let text = "a:\n  b: 1\n";
        // The line before ends in a character of two bytes.
        let (_, after) = around("a.py", "a = é\nb|()\n", "region...endregion Comments");
        assert_eq!(after, "a = é\n# region ‹Description›\nb()\n# endregion\n");
        assert_eq!(around("a.css", "|a {\n}|\n", "region...endregion Comments").1, "/*region ‹Description›*/\na {\n}\n/*endregion*/\n");
        assert_eq!(around("a.yaml", &format!("|{text}|"), "<editor-fold...> Comments").1.lines().count(), 4);
    }
}
