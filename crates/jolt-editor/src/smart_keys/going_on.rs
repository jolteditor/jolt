//! How far a line goes in that goes on with what the lines before it started. IntelliJ asks the language's formatter
//! (`FormatterBasedLineIndentProvider`) where `JavaLikeLangLineIndentProvider` has no answer; here the words and brackets of the
//! unfinished statement tell, and for a line broken in two the syntax tree does.

use std::ops::Range;

use jolt_syntax::Literal;

use super::{Code, opener};
use crate::auto_indent;
use crate::statement_moving::PARSE_BUDGET;

/// What the lines in a pair of braces, or outside of all, are.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Holds {
    Statements,
    /// Declarations, without statements.
    Members,
    /// What is told apart by commas or line breaks.
    Values,
}

/// A part of a declaration outside its brackets.
#[derive(PartialEq, Eq)]
enum Token {
    Word(String),
    Sign(char),
    /// What is between a pair of brackets, and the opening one.
    Group(char),
}

const TYPE_WORDS: &[&str] = &["class", "interface", "enum", "record", "struct", "trait", "namespace", "union"];
/// Words of declarations that can still be of anything.
const MODIFIERS: &[&str] = &[
    "public",
    "private",
    "protected",
    "static",
    "final",
    "abstract",
    "default",
    "synchronized",
    "native",
    "strictfp",
    "transient",
    "volatile",
    "sealed",
    "internal",
    "virtual",
    "override",
    "readonly",
    "const",
    "extern",
    "inline",
    "partial",
    "async",
    "unsafe",
    "constexpr",
    "explicit",
    "friend",
    "mutable",
    "typename",
];

impl Code<'_> {
    pub(super) fn language(&self) -> &'static str {
        self.document.syntax().map_or("", |syntax| syntax.language().name)
    }

    /// Whether statements go on until a semicolon.
    fn ends_with_semicolons(&self) -> bool {
        matches!(self.language(), "java" | "c" | "cpp" | "c_sharp" | "php" | "rust")
    }

    pub(super) fn is_array_brace(&self, open: usize) -> bool {
        if self.language() != "java" || self.at(open) != Some('{') {
            return false;
        }
        match self.last_code_before(open) {
            Some(before) => match self.at(before) {
                Some('=' | ']') => true,
                Some('{' | ',') => {
                    let around = self.open_around(open).map(|index| self.brackets[index].0);
                    around.is_some_and(|around| self.is_array_brace(around))
                }
                _ => false,
            },
            None => false,
        }
    }

    /// Whether what ends at `previous` needs something after it: a sign between two values, an assignment.
    fn ends_openly(&self, previous: usize) -> bool {
        let (language, before) = (self.language(), self.before(previous));
        let Some(sign) = self.at(previous).filter(|_| !self.literals.iter().any(|(literal, _)| literal.contains(&previous))) else {
            return false;
        };
        match (language, sign) {
            ("bash", _) => matches!(sign, '\\' | '|') || sign == '&' && before == Some('&'),
            ("css", _) => sign == ':',
            ("python", _) => sign == '\\',
            ("html" | "xml" | "json" | "toml" | "yaml" | "markdown" | "markdown_inline" | "", _) => false,
            // Names end with them.
            ("rust" | "ruby", '?') | ("ruby", '!') => false,
            (_, '+' | '-') => before != Some(sign),
            (_, '>') => matches!(before, Some('=' | '-')),
            (_, sign) => matches!(sign, '=' | '*' | '/' | '%' | '&' | '|' | '^' | '.' | '!' | '~' | '<' | '?' | ':' | '\\'),
        }
    }

    fn holds(&self, open: Option<usize>) -> Holds {
        let language = self.language();
        let Some(open) = open else { return if language == "php" { Holds::Statements } else { Holds::Members } };
        let owner = self.document.syntax().and_then(|syntax| syntax.owner_of(self.document.rope().char_to_byte(open)));
        match owner {
            Some(owner) if language == "rust" => match owner {
                "block" => Holds::Statements,
                _ => Holds::Values,
            },
            Some("class_body" | "interface_body" | "annotation_type_body" | "enum_body_declarations") => Holds::Members,
            Some("field_declaration_list" | "declaration_list") => Holds::Members,
            Some("enum_body" | "enumerator_list" | "accessor_list" | "switch_expression" | "match_block") => Holds::Values,
            Some(owner) if owner.contains("initializer") || owner.contains("enum_") || owner.contains("pattern") => Holds::Values,
            Some(_) => Holds::Statements,
            // The code is broken.
            None => {
                let start = self.statement_start(open, true);
                let is_type = |token: &Token| matches!(token, Token::Word(word) if TYPE_WORDS.contains(&word.as_str()));
                let before = self.last_code_before(open).and_then(|before| self.at(before));
                match before {
                    Some('=' | ']' | ',' | '{') => Holds::Values,
                    Some(')') | None => Holds::Statements,
                    _ if self.tokens(start..open).iter().any(is_type) => Holds::Members,
                    _ => Holds::Statements,
                }
            }
        }
    }

    /// The words, signs and brackets of a text. `<>` counts as brackets where it is closed.
    fn tokens(&self, range: Range<usize>) -> Vec<Token> {
        let mut tokens = Vec::new();
        let mut angles = Vec::new();
        let mut at = range.start;
        while at < range.end {
            if let Some((literal, kind)) = self.literals.iter().find(|(literal, _)| literal.contains(&at)) {
                if *kind == Literal::String {
                    tokens.push(Token::Group('"'));
                }
                at = literal.end;
                continue;
            }
            let Some(character) = self.at(at) else { break };
            if character.is_alphanumeric() || matches!(character, '_' | '$') {
                let word: String =
                    (at..range.end).map_while(|at| self.at(at).filter(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))).collect();
                at += word.chars().count();
                tokens.push(Token::Word(word));
                continue;
            }
            at += 1;
            if character.is_whitespace() {
                continue;
            }
            if let Some(index) = self.bracket_at(at - 1).filter(|_| opener(character).is_none())
                && let Some(end) = super::closing_index(&self.brackets, index).filter(|end| self.brackets[*end].0 < range.end)
            {
                at = self.brackets[end].0 + 1;
                tokens.push(Token::Group(character));
                continue;
            }
            match character {
                '<' => angles.push(tokens.len()),
                '>' => {
                    if let Some(open) = angles.pop() {
                        tokens.truncate(open);
                        tokens.push(Token::Group('<'));
                        continue;
                    }
                }
                _ => {}
            }
            tokens.push(Token::Sign(character));
        }
        tokens
    }

    /// The indentation of a line after a statement or declaration that isn't finished at `previous`; none where it may be, or
    /// where the line's own is as good.
    pub(super) fn after_unfinished(&self, previous: usize) -> Option<String> {
        let language = self.language();
        let open = self.open_around(previous + 1).map(|index| self.brackets[index].0);
        if self.first_sign(previous) == Some('#') && matches!(language, "c" | "cpp" | "c_sharp") {
            // A macro that goes on.
            return (self.at(previous) == Some('\\')).then(|| self.deeper(&self.line_indent(previous)));
        }
        if !self.ends_with_semicolons() {
            return self.ends_openly(previous).then(|| match self.at(previous) {
                Some('\\') => self.continued(&self.line_indent(self.command_start(previous))),
                _ => self.continued(&self.statement_indent(previous)),
            });
        }
        if open.is_some_and(|open| self.at(open) != Some('{')) || self.at(previous) == Some('\\') {
            return None;
        }
        let start = self.statement_start(previous + 1, true);
        let indent = self.line_indent(start);
        let holds = self.holds(open);
        if language == "rust" {
            let is_binding = holds == Holds::Statements && self.first_word(start) == "let";
            let is_open = self.ends_openly(previous) || self.word_before(previous + 1) == "where";
            return (is_binding || is_open).then(|| self.continued(&indent));
        }
        match holds {
            Holds::Values => self.ends_openly(previous).then(|| self.continued(&indent)),
            Holds::Statements => Some(match self.tokens(start..previous + 1).as_slice() {
                // A call, which may as well be a macro, and a label.
                [Token::Word(_), Token::Group('(')] | [Token::Word(_), Token::Sign(':')] => indent,
                [Token::Word(word), ..] if word == "case" => self.deeper(&indent),
                _ => self.continued(&indent),
            }),
            Holds::Members => Some(self.after_declaration(&self.tokens(start..previous + 1), indent)),
        }
    }

    /// The same after a part of a declaration.
    fn after_declaration(&self, mut tokens: &[Token], indent: String) -> String {
        let is_java = self.language() == "java";
        loop {
            // Annotations, attributes and modifiers.
            tokens = match tokens {
                [Token::Sign('@'), Token::Word(word), ..] if word == "interface" => &tokens[1..],
                [Token::Sign('@'), Token::Word(_), Token::Group('('), rest @ ..] => rest,
                [Token::Sign('@'), Token::Word(_), rest @ ..] => rest,
                [Token::Sign('.'), Token::Word(_), Token::Group('('), rest @ ..] => rest,
                [Token::Sign('.'), Token::Word(_), rest @ ..] => rest,
                [Token::Sign('#'), Token::Group('['), rest @ ..] | [Token::Group('['), rest @ ..] => rest,
                [Token::Word(word), Token::Group('<'), rest @ ..] if word == "template" => rest,
                [Token::Word(word), rest @ ..] if MODIFIERS.contains(&word.as_str()) => rest,
                _ => break,
            };
        }
        let is = |token: &Token, words: &[&str]| matches!(token, Token::Word(word) if words.contains(&word.as_str()));
        let (Some(first), Some(last)) = (tokens.first(), tokens.last()) else { return indent };
        let has_more = matches!(last, Token::Sign(_)) || is(last, &["extends", "implements", "permits", "throws", "where"]);
        let words = tokens.iter().filter(|token| matches!(token, Token::Word(_))).count();
        // What can stand alone in front of a declaration's name, or is a whole head.
        if !has_more && (words <= 1 && tokens.len() <= 2 && !tokens.contains(&Token::Group('(')) || is(first, TYPE_WORDS))
            || is(first, &["package"])
        {
            return indent;
        }
        if !has_more && tokens.contains(&Token::Group('(')) && !tokens.contains(&Token::Sign('=')) {
            // `METHOD_BRACE_STYLE` could move the brace here.
            return if is_java { self.deeper(&indent) } else { indent };
        }
        self.continued(&indent)
    }

    /// Whether a brace at `caret` starts a block of statements in Java, which may be there already: it isn't closed before Enter
    /// (`JavaTypedHandlerBase.beforeCharTyped`).
    pub(super) fn wraps_statements(&self, caret: usize) -> bool {
        let open = self.open_around(caret).map(|index| self.brackets[index].0);
        if self.language() != "java" || self.is_in_literal(caret) || open.is_none_or(|open| self.holds(Some(open)) != Holds::Statements) {
            return false;
        }
        open.is_some_and(|open| self.at(open) == Some('{'))
            && self.last_code_before(caret).is_some_and(|previous| {
                matches!(self.at(previous), Some(';' | '{' | '}')) || self.awaits_statement(previous) || self.ends_case(previous)
            })
    }

    /// The indentation of an opening bracket that starts the line at `start`: a brace belongs to the statement before it.
    pub(super) fn indent_of_opening(&self, start: usize, bracket: char) -> Option<String> {
        if self.typing?.colon_blocks {
            return None;
        }
        let Some(previous) = self.last_code_before(start) else { return Some(String::new()) };
        if let Some(indent) = self.in_markup(previous + 1) {
            return Some(indent);
        }
        let is_apart = || {
            let open = self.open_around(previous + 1).map(|index| self.brackets[index].0);
            self.at(previous) == Some(',') && open.is_some_and(|open| self.at(open) != Some('{') || self.is_array_brace(open))
        };
        let stands_alone = matches!(self.at(previous)?, ';' | '{' | '}' | '=' | ']' | '(' | '[') || self.ends_case(previous) || is_apart();
        if bracket != '{' || stands_alone {
            return self.indent_after(Some(previous), None, start..start).or_else(|| Some(self.line_indent(previous)));
        }
        Some(self.line_indent(self.statement_start(previous + 1, true)))
    }

    /// Whether what is in the bracket at `open` is on its line up to `last`.
    pub(super) fn has_items_beside(&self, open: usize, last: usize) -> bool {
        self.whole_line_start(open) == self.whole_line_start(last) && self.skip_blanks(open + 1) <= last
    }

    /// Whether what is in the bracket at `open` are declarations with heads that commas don't end.
    pub(super) fn is_among_members(&self, open: Option<usize>) -> bool {
        self.ends_with_semicolons() && self.holds(open) == Holds::Members
    }

    /// Whether the brace at `open` is around an expression in JSX.
    pub(super) fn is_in_tags(&self, open: usize) -> bool {
        let byte = self.document.rope().char_to_byte(open);
        self.document.syntax().and_then(|syntax| syntax.owner_of(byte)).is_some_and(|owner| owner.starts_with("jsx_"))
    }

    fn first_sign(&self, offset: usize) -> Option<char> {
        self.at(self.skip_blanks(self.line_start(offset)))
    }

    /// The start of the lines joined by backslashes up to `offset`.
    fn command_start(&self, offset: usize) -> usize {
        let mut start = self.line_start(offset);
        while start >= 2 && self.at(start - 2) == Some('\\') {
            start = self.line_start(start - 2);
        }
        start
    }

    /// Below the first of the parameters or parts in the brackets opened at `open`, which are all below each other
    /// (`ALIGN_MULTILINE_PARAMETERS`, `ALIGN_MULTILINE_FOR`, `ALIGN_MULTILINE_RESOURCES`).
    pub(super) fn below_first(&self, open: usize) -> Option<String> {
        let language = self.language();
        let is_script = matches!(language, "javascript" | "typescript" | "tsx");
        if self.at(open) != Some('(') || !(is_script || matches!(language, "java" | "php" | "c_sharp")) {
            return None;
        }
        let end = self.skip_blanks_back(open);
        let word = self.word_before(end);
        let is_aligned = match word.as_str() {
            // Not where it goes over values.
            "for" => {
                let end = self.bracket_at(open).and_then(|index| super::closing_index(&self.brackets, index));
                let end = end.map_or_else(|| self.line_end_offset(open), |end| self.brackets[end].0);
                (is_script || language == "java") && (open..end).any(|at| self.at(at) == Some(';'))
            }
            "try" => language == "java",
            _ => {
                let start = self.statement_start(open, true);
                let tokens = self.tokens(start..open);
                let around = self.open_around(open).map(|index| self.brackets[index].0);
                let is_named = matches!(tokens.as_slice(), [.., before, Token::Word(_)] if *before != Token::Sign('@') && *before != Token::Sign('.'))
                    || tokens.len() == 1;
                let is_function = tokens.iter().any(|token| *token == Token::Word("function".into()));
                let in_members = match language {
                    "java" | "c_sharp" => self.holds(around) == Holds::Members,
                    _ => around.is_some_and(|around| {
                        let byte = self.document.rope().char_to_byte(around);
                        self.document
                            .syntax()
                            .and_then(|syntax| syntax.owner_of(byte))
                            .is_some_and(|owner| matches!(owner, "class_body" | "declaration_list"))
                    }),
                };
                is_function || in_members && is_named && !tokens.contains(&Token::Sign('='))
            }
        };
        let first = self.skip_blanks(open + 1);
        is_aligned.then(|| self.below(first))
    }

    /// The blanks up to a place in its line.
    fn below(&self, place: usize) -> String {
        let blanks = self.line_indent(place);
        let start = self.line_start(place) + blanks.chars().count();
        blanks + &(start..place).map(|at| if self.at(at) == Some('\t') { '\t' } else { ' ' }).collect::<String>()
    }

    /// The indentation of a blank line at a place between tags or in one.
    pub(super) fn in_markup(&self, place: usize) -> Option<String> {
        let rope = self.document.rope();
        let indent = self.document.syntax()?.line_indent_in_markup(rope, rope.char_to_byte(place))?;
        let style = super::IndentStyle::of(self.style_of, self.typing);
        auto_indent::written(self.document, indent, &style, |line| auto_indent::blanks(self.document, line))
    }

    pub(super) fn element_split_at(&self, place: usize) -> Option<usize> {
        let rope = self.document.rope();
        self.document.syntax()?.element_split_at(rope.char_to_byte(place)).map(|element| rope.byte_to_char(element))
    }

    /// Whether a place is in the text of a page, not in a script or style.
    pub(super) fn is_in_text(&self, place: usize) -> bool {
        matches!(self.language(), "html" | "xml")
            && self.document.syntax().is_some_and(|syntax| !syntax.is_in_script(self.document.rope().char_to_byte(place)))
    }

    /// The indentation of what follows `range` once a line break is there instead, by the syntax tree of the text after that.
    pub(super) fn after_break(&self, range: Range<usize>) -> Option<String> {
        if !auto_indent::is_supported(self.document) || self.typing.is_some_and(|typing| typing.colon_blocks) {
            return None;
        }
        let mut after = self.document.clone();
        after.replace(range.start, range.end, "\n");
        if !after.parse(Some(PARSE_BUDGET)) {
            return None;
        }
        let place = after.rope().char_to_byte(range.start + 1);
        let indent = after.syntax()?.line_indent(after.rope(), place, false)?;
        auto_indent::written(&after, indent, &super::IndentStyle::of(self.style_of, self.typing), |line| auto_indent::blanks(&after, line))
    }
}
