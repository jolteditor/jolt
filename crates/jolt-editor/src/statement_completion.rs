// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/editorActions/smartEnter/SmartEnterAction.java
// - platform/lang-impl/src/com/intellij/lang/SmartEnterProcessorWithFixers.java
// - java/java-frontback-impl/src/com/intellij/codeInsight/editorActions/smartEnter/JavaSmartEnterProcessor.java
//   and the fixers and enter processors in its folder
// - json/src/com/intellij/json/editor/smartEnter/JsonSmartEnterProcessor.java

//! Complete Current Statement: what is missing at the end of the statement at the caret is written, and the caret goes
//! where the next thing is to be typed.
//!
//! IntelliJ repairs its syntax tree of the language, one missing thing at a time. Here the statement is found by its words
//! and signs, so that the same rules do for all languages with braces. Python has its own (`python`).

use std::ops::Range;

use self::tokens::{Family, Kind, Token};
use crate::Document;
use crate::settings::SmartKeysSettings;
use crate::smart_keys::{Code, indent_style};

mod python;
mod statements;
#[cfg(test)]
mod tests;
mod tokens;

/// Lines looked at before and after the caret.
const REACH: (usize, usize) = (3000, 1000);

/// A replacement, and where the caret is in the text then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Completed {
    pub range: Range<usize>,
    pub text: String,
    pub caret: usize,
    /// Whether it ends with a new line, as Enter does (`PlainEnterProcessor`).
    pub enters: bool,
}

/// What a statement is, by its first word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    /// `if`, `for`: something to check and a block.
    Control,
    /// `else`, `try`: only a block.
    Bare,
    Type,
    /// The parameters' bracket, if it is there, or the name.
    Function {
        name: usize,
        parameters: Option<usize>,
    },
    /// `case`, `default`.
    Label,
    /// Of a `match`.
    Arm,
    /// Something that a comma ends.
    Entry,
    /// Nothing ends it but the line.
    Member,
    Simple,
}

/// What is in a pair of braces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Context {
    Top,
    /// Whether it is the body of a function that gives something back.
    Block {
        returns: bool,
    },
    /// Of a type with methods; the methods have no bodies in an interface.
    Class {
        is_interface: bool,
    },
    Variants,
    /// The fields of a type, a name and its type each.
    Fields,
    Switch,
    Arms,
    /// Values, or names and values.
    List,
    /// The same, as part of the statement around it.
    Values,
    /// Nothing is written at the ends of its lines.
    Members,
}

impl Context {
    fn has_commas(self) -> bool {
        matches!(self, Self::Variants | Self::Fields | Self::Arms | Self::List)
    }
}

/// What to do after the changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Then {
    Stay,
    /// It is in its new line already.
    Entered,
    /// Start New Line.
    NewLine,
    Enter,
    /// To the end of the blank line, or its indentation.
    LineEnd,
    /// The same in the line below.
    LineBelow,
}

type Edits = Vec<(Range<usize>, String)>;

/// Where the caret is afterwards.
#[derive(Debug, Clone, Copy)]
enum At {
    /// After what is put in at an offset of the text before.
    Offset(usize),
    /// Before what is put in there.
    Before(usize),
    /// That many characters into the text of an edit, by its number.
    Edit(usize, usize),
}

/// What is to be changed.
struct Fix {
    edits: Edits,
    caret: At,
    then: Then,
}

impl Fix {
    fn only(caret: usize, then: Then) -> Self {
        Self { edits: Vec::new(), caret: At::Offset(caret), then }
    }
}

struct Source<'a> {
    text: &'a [char],
    base: usize,
    family: Family,
    is_header_file: bool,
    /// The caret's offset.
    caret: usize,
    tokens: Vec<Token>,
    /// The bracket that belongs to each.
    pairs: Vec<Option<usize>>,
    /// A level of indentation.
    unit: String,
    /// What the caret is at has just been chosen from the suggestions (`processAfterCompletion`).
    is_chosen: bool,
}

/// The statement around the caret, by the indices of its tokens.
#[derive(Debug, Clone)]
struct Statement {
    first: usize,
    last: usize,
    what: What,
    context: Context,
    /// The first word that says what it is.
    word: usize,
    /// The brackets in it that aren't closed.
    open: Vec<usize>,
    /// The brace of its block.
    body: Option<usize>,
}

impl Source<'_> {
    /// Completes the statement with the token `index`.
    fn complete(&self, index: usize) -> Fix {
        let statement = self.statement(index);
        let Statement { first, last, what, word, ref open, body, .. } = statement;
        // The last token that isn't the end's own sign, which that of `for (int i = 0;` isn't.
        let is_header = what == What::Control && self.word(word) == "for" && open.contains(&(word + 1));
        let ended = last > first && matches!(self.tokens[last].kind, Kind::Sign(';' | ',')) && !is_header;
        let tail = if ended { self.previous(last).unwrap_or(last) } else { last };
        let mut fix = Changes::default();
        for at in first..=last {
            if let Kind::Text(Some(end)) = self.tokens[at].kind {
                fix.put(self.end(at), end);
            }
        }
        let closers = |open: &[usize]| -> String {
            open.iter()
                .rev()
                .map(|index| {
                    if self.is(*index, '(') {
                        ')'
                    } else if self.is(*index, '[') {
                        ']'
                    } else {
                        '}'
                    }
                })
                .collect()
        };
        let mut within = index;
        if let Some((at, inner)) = self.open_within(index, first) {
            fix.put(self.end(at), &closers(&inner));
            within = at;
        }
        let indent = self.indent_text(first);
        let block = format!(" {{\n{indent}{}\n{indent}}}", self.unit);
        let in_block = block.chars().count() - indent.chars().count() - 2;
        let empty_block = format!(" {{\n{indent}}}");
        let semicolon = if self.has_semicolons() { ";" } else { "" };
        match what {
            What::Control | What::Bare => {
                let mut then_stands_at = None;
                if what == What::Control {
                    then_stands_at = if self.family.has_parentheses() {
                        self.fix_parenthesized(&statement, tail, closers(open), &mut fix)
                    } else {
                        self.fix_condition(&statement, tail, closers(open), &mut fix)
                    };
                }
                if let Some(body) = body {
                    return self.enter_block(body, first, fix);
                }
                let header = then_stands_at.map_or(last, |then: usize| self.previous(then).unwrap_or(then));
                let next = then_stands_at.or_else(|| self.next(header));
                let loops = self.word(word) != "if" && self.word(word) != "else";
                let has_then = self.family.has_parentheses()
                    && next.is_some_and(|next| {
                        let is_same_line = self.tokens[next].line == self.line_after(header);
                        !matches!(self.tokens[next].kind, Kind::Sign(';' | '}' | '{'))
                            && matches!(self.word(word), "if" | "else" | "for" | "while" | "foreach")
                            && (is_same_line && !loops || !is_same_line && self.indent(next) > self.indent(first))
                    });
                if let Some(next) = next.filter(|_| has_then) {
                    self.wrap(&statement, header, next, &mut fix);
                    return fix.done(At::Offset(self.end(header)), Then::Stay);
                }
                // `MissingLoopBodyFixer`: what is on a loop's line is what it does.
                let has_body = self.family.has_parentheses()
                    && !is_header
                    && matches!(self.word(word), "for" | "while" | "foreach")
                    && next.is_some_and(|next| {
                        self.tokens[next].line == self.line_after(header) && !matches!(self.tokens[next].kind, Kind::Sign(';' | '}' | '{'))
                    });
                if self.is(header, ';') && self.family.has_parentheses() && !is_header || has_then || has_body {
                    return fix.done(At::Offset(self.end(last)), Then::NewLine);
                }
                // After the bracket that closes the header, which may be a space further.
                let closed = fix.edits.last().filter(|_| is_header).map(|(range, _)| range.end);
                let at = closed.unwrap_or(self.end(header));
                if self.word(word) == "do" {
                    fix.put(at, &format!("{empty_block} while (){semicolon}"));
                    let edit = fix.edits.len() - 1;
                    return fix.done(At::Edit(edit, empty_block.chars().count() + 8), Then::Stay);
                }
                fix.put_block(at, &block, &empty_block, in_block)
            }
            What::Type => {
                if self.family == Family::Java && self.word(word) == "record" && !self.outer(word, last).any(|index| self.is(index, '(')) {
                    fix.put(self.end(tail), "()");
                    fix.caret.get_or_insert(At::Edit(fix.edits.len() - 1, 1));
                } else {
                    fix.put(self.end(tail), &closers(open));
                }
                if let Some(body) = body {
                    return self.enter_block(body, first, fix);
                }
                let mut fix = fix.put_block(self.end(tail), &block, &empty_block, in_block);
                if self.family == Family::C && self.word(word) != "namespace" {
                    fix.edits.push((self.end(tail)..self.end(tail), ";".into()));
                }
                fix
            }
            What::Function { name, parameters } => {
                // A parameter in a list over several lines.
                let start = self.pairs[index].filter(|pair| *pair < index).unwrap_or(index);
                let is_in_list =
                    parameters.is_some_and(|open| self.opener(start) == Some(open) && self.pairs[open].is_some_and(|pair| pair > index));
                let next = self
                    .next(index)
                    .filter(|next| is_in_list && self.tokens[*next].indent.is_some() && (self.is_ended(index) || self.is(index, '>')));
                if next.is_some_and(|next| !self.is(next, ')') || self.family == Family::Rust) && !self.is(index, '(') {
                    fix.put(self.end(index), ",");
                    return fix.done(At::Offset(self.end(index)), Then::NewLine);
                }
                self.complete_function(&statement, (name, parameters), tail, closers(open), fix, (&block, &empty_block, in_block))
            }
            What::Label => {
                fix.put(self.end(tail), &closers(open));
                if matches!(self.tokens[last].kind, Kind::Sign(':') | Kind::Pair('-', '>')) {
                    return self
                        .complete_arrow(last, fix, (&block, in_block))
                        .unwrap_or_else(|fix| fix.done(At::Offset(self.end(last)), Then::NewLine));
                }
                if self.word(last) == "case" {
                    fix.put(self.end(last), " :");
                    return fix.done(At::Edit(0, 1), Then::Stay);
                }
                let brace = self.brace_around(first);
                // `PsiUtil.isRuleFormatSwitch`: as the first one, or with an arrow where there is none.
                let has_arrows = self.family == Family::Java
                    && brace.is_some_and(|brace| {
                        let other = self.outer(brace + 1, self.pairs[brace].unwrap_or(self.tokens.len()) - 1).find(|index| {
                            matches!(self.tokens[*index].kind, Kind::Sign(':') | Kind::Pair('-', '>')) && self.ends_label(*index)
                        });
                        other.is_none_or(|index| self.is_pair(index, ('-', '>')))
                    });
                if has_arrows {
                    fix.put(self.end(tail), &format!(" ->{block}"));
                    let edit = fix.edits.len() - 1;
                    return fix.done(At::Edit(edit, in_block + 3), Then::Stay);
                }
                fix.put(self.end(tail), ":");
                fix.done(At::Offset(self.end(tail)), Then::NewLine)
            }
            What::Arm | What::Entry | What::Member | What::Simple => {
                let end = if ended || what != What::Simple { "" } else { semicolon };
                if let Some((caret, then)) = self.complete_within(within, (&block, in_block), (tail, end), &mut fix) {
                    return fix.done(caret, then);
                }
                let is_lambda = self.is_pair(tail, ('-', '>')) && matches!(self.family, Family::Java)
                    || self.is_pair(tail, ('=', '>')) && self.family != Family::Php;
                let is_closure = self.family == Family::Rust
                    && (self.is_pair(tail, ('|', '|'))
                        || self.is(tail, '|') && (first..tail).filter(|index| self.is(*index, '|')).count() % 2 == 1);
                let header = self.header_in(first, tail);
                let mut in_text = None;
                if is_lambda || is_closure {
                    in_text = Some((block.clone(), in_block));
                } else if let Some((control, is_checked)) = header {
                    let is_empty = control == tail && is_checked;
                    in_text = Some(if is_empty && self.family.has_parentheses() {
                        (format!(" (){empty_block}"), 2)
                    } else if is_empty {
                        (format!(" {empty_block}"), 1)
                    } else {
                        let own: Vec<_> = open.iter().copied().filter(|index| *index > control).collect();
                        let text = format!("{}{block}", closers(&own));
                        (text, in_block + own.len())
                    });
                }
                let opened: Vec<_> = match header {
                    Some((control, _)) => open.iter().copied().filter(|index| *index < control).collect(),
                    None => open.clone(),
                };
                let has_block = in_text.is_some();
                if let Some(text) = self.lacks_value(tail).filter(|_| !ended && !has_block) {
                    fix.put(self.end(tail), text);
                    fix.caret.get_or_insert(At::Edit(fix.edits.len() - 1, text.len()));
                } else if opened.last() == Some(&tail)
                    && self.is(tail, '(')
                    && self.previous(tail).is_none_or(|name| name < first || !self.is_word(name) || self.word(name) == "return")
                {
                    fix.caret.get_or_insert(At::Before(self.end(tail)));
                } else if self.lacks_alternative(first, tail) {
                    fix.put(self.end(tail), " : ");
                    fix.caret.get_or_insert(At::Edit(fix.edits.len() - 1, 3));
                }
                let text = in_text.as_ref().map_or(String::new(), |(text, _)| text.clone()) + &closers(&opened);
                if !text.is_empty() {
                    fix.put(self.end(tail), &text);
                    if let Some((_, caret)) = in_text {
                        fix.caret.get_or_insert(At::Edit(fix.edits.len() - 1, caret));
                    }
                }
                self.end_statement(&statement, tail, ended, has_block, semicolon, fix)
            }
        }
    }

    /// The brackets left open around a token in brackets that are closed, and the last token before their line's end.
    fn open_within(&self, index: usize, first: usize) -> Option<(usize, Vec<usize>)> {
        let mut inner = Vec::new();
        let mut opener = self.opener(index + 1)?;
        while self.pairs[opener].is_none() {
            inner.push(opener);
            opener = self.opener(opener)?;
        }
        let close = self.pairs[opener].filter(|_| opener > first && !inner.is_empty())?;
        let line = self.line_after(index);
        let at = (index..close).take_while(|at| self.tokens[*at].line == line && self.tokens[*at].kind != Kind::Comment).last()?;
        inner.reverse();
        Some((at, inner))
    }

    /// What to put after a sign that a value has to follow, to type the value there.
    fn lacks_value(&self, tail: usize) -> Option<&'static str> {
        matches!(self.tokens[tail].kind, Kind::Sign('=') | Kind::Pair(':' | '+' | '-' | '*', '=')).then_some(" ")
    }

    /// `TernaryColonFixer`.
    fn lacks_alternative(&self, first: usize, tail: usize) -> bool {
        if matches!(self.family, Family::Rust | Family::Go | Family::Php) || self.is(tail, '?') || self.is(tail, ':') {
            return false;
        }
        let asks = |index: usize| {
            self.is(index, '?')
                && !self.is(index + 1, '?')
                && !self.is(index + 1, ':')
                && !self.is(index + 1, '>')
                && !self.previous(index).is_some_and(|before| self.is(before, '?') || self.is(before, '<') || self.is(before, ','))
        };
        let outer: Vec<_> = self.outer(first, tail).collect();
        let questions = outer.iter().rposition(|index| asks(*index));
        questions.is_some_and(|question| !outer[question..].iter().any(|index| self.is(*index, ':') || self.is(*index, '=')))
    }

    /// `MissingLambdaBodyFixer` and `MissingCommaFixer`, inside brackets that are closed.
    fn complete_within(
        &self,
        index: usize,
        (block, in_block): (&str, usize),
        (tail, end): (usize, &str),
        fix: &mut Changes,
    ) -> Option<(At, Then)> {
        let start = self.pairs[index].filter(|pair| *pair < index).unwrap_or(index);
        let opener = self.opener(start).filter(|opener| !self.is(*opener, '{') && self.pairs[*opener].is_some_and(|pair| pair > index))?;
        let next = self.next(index)?;
        let is_arrow = match self.family {
            Family::Java => self.is_pair(index, ('-', '>')),
            Family::Script | Family::Sharp => self.is_pair(index, ('=', '>')),
            _ => false,
        };
        if is_arrow && matches!(self.tokens[next].kind, Kind::Sign(')' | ',')) {
            // Where there is a space after the arrow already.
            fix.edits.push((self.end(index)..self.start(next), block.to_owned()));
            fix.put(self.end(tail), end);
            return Some((At::Edit(0, in_block), Then::Stay));
        }
        // The last value of a list over several lines.
        let ends_line = self.next(opener).is_some_and(|next| self.tokens[next].indent.is_some());
        let is_list = (self.is(opener, '[') || self.family == Family::Rust && ends_line)
            && matches!(self.family, Family::Rust | Family::Php | Family::Script)
            && !(self.is(opener, '[')
                && self.previous(opener).is_some_and(|before| self.is_ended(before) && self.end(before) == self.start(opener)));
        if is_list && self.is_ended(index) && self.tokens[next].indent.is_some() && self.pairs[next] == Some(opener) {
            fix.put(self.end(index), ",");
            return Some((At::Offset(self.end(index)), Then::NewLine));
        }
        if self.family == Family::Go
            || self.tokens[next].indent.is_none()
            || self.is_control(self.previous(opener)?)
            || !(self.breaks(index, next) || self.is_opening(next) && self.is_ended(index))
        {
            return None;
        }
        fix.put(self.end(index), ",");
        Some((At::Offset(self.end(index)), Then::Stay))
    }

    /// Writes what ends a statement or an entry.
    fn end_statement(&self, statement: &Statement, tail: usize, ended: bool, has_block: bool, semicolon: &str, mut fix: Changes) -> Fix {
        let Statement { first, last, what, context, word, .. } = *statement;
        let end = self.end(tail);
        match what {
            What::Arm => {
                let arrow = self.outer(first, tail).find(|index| self.is_pair(*index, ('=', '>')));
                let Some(arrow) = arrow else {
                    if ended {
                        return fix.done(At::Offset(self.end(last)), Then::NewLine);
                    }
                    fix.put(end, " => ");
                    return fix.done(At::Offset(end), Then::Stay);
                };
                let is_block =
                    has_block || self.is(tail, '}') && (self.pairs[tail] == Some(arrow + 1) || self.header_ends(arrow + 1, tail));
                if !ended && !is_block {
                    fix.put(end, ",");
                }
                fix.done(At::Offset(self.end(last)), Then::NewLine)
            }
            // `..rest` takes no comma.
            What::Entry if self.family == Family::Rust && self.is_pair(first, ('.', '.')) => {
                fix.done(At::Offset(self.end(last)), Then::NewLine)
            }
            What::Entry => {
                let has_colon = self.outer(first, tail).any(|index| self.is(index, ':'));
                let is_field = context == Context::Fields && self.is_word(tail) && !has_colon;
                if is_field && !ended {
                    fix.put(end, ": ");
                    return fix.done(At::Offset(end), Then::Stay);
                }
                // `a:` waits for its value.
                if self.is(tail, ':') {
                    let has_space = self.text.get(end - self.base) == Some(&' ');
                    return fix.done(At::Offset(end + usize::from(has_space)), Then::Stay);
                }
                if !ended {
                    fix.put(end, ",");
                }
                // `AfterSemicolonEnterProcessor`: Java's constants are fields.
                let stays = self.family == Family::Java && !fix.edits.is_empty();
                fix.done(At::Offset(self.end(last)), if stays { Then::Stay } else { Then::NewLine })
            }
            What::Member => {
                let then = if fix.edits.is_empty() { Then::NewLine } else { Then::Stay };
                fix.done(At::Offset(self.end(last)), then)
            }
            _ => {
                let name = self.word(word);
                // A comment after it is a part of it.
                let comment = self
                    .tokens
                    .get(last + 1)
                    .filter(|token| self.family == Family::Java && token.kind == Kind::Comment && token.line == self.line_after(last));
                let after = comment.map_or(self.end(last), |comment| comment.range.end);
                if self.ends_do(word) {
                    let open = self.is(word + 1, '(');
                    if !open {
                        fix.put(self.end(word), " ()");
                        fix.caret.get_or_insert(At::Edit(fix.edits.len() - 1, 2));
                    } else if self.is(word + 2, ')') || tail == word + 1 {
                        fix.caret.get_or_insert(At::Offset(self.end(word + 1)));
                    }
                }
                let is_annotation = !self.is_word(word) && (self.is(first, '@') || self.is(first, '#'));
                if is_annotation {
                    let then = if fix.edits.is_empty() || self.family != Family::C { Then::NewLine } else { Then::Stay };
                    return fix.done(At::Offset(self.end(last)), then);
                }
                if !ended && !semicolon.is_empty() && !self.is_value(statement) && !self.is(tail, ';') {
                    fix.put(self.end(tail), semicolon);
                    // `MissingReturnExpressionFixer`, `MissingThrowExpressionFixer`.
                    let lacks_value = name == "return" && matches!(self.function_around(first), Some(true)) || name == "throw";
                    if tail == word && lacks_value {
                        fix.caret.get_or_insert(At::Edit(fix.edits.len() - 1, 0));
                    }
                }
                if fix.edits.is_empty() && fix.caret.is_none() {
                    // `LeaveCodeBlockEnterProcessor`.
                    let is_alone = self.previous(first).is_none_or(|before| !self.is(before, ')') && self.word(before) != "else");
                    if is_alone
                        && !self.is_chosen
                        && matches!(name, "return" | "throw")
                        && let Some(close) = self.brace_around(first).and_then(|brace| self.pairs[brace])
                        && matches!(context, Context::Block { .. })
                        && self.next(close).is_none_or(|next| self.tokens[next].line > self.tokens[close].line)
                    {
                        return Fix::only(self.end(close), self.after_line(self.end(close)));
                    }
                    return Fix::only(self.end(last), Then::NewLine);
                }
                fix.done(At::Offset(after), Then::Stay)
            }
        }
    }

    /// Whether the function around gives something back.
    fn function_around(&self, first: usize) -> Option<bool> {
        let mut at = first;
        while let Some(brace) = self.brace_around(at) {
            let start = self.header_start(brace);
            let last = self.previous(brace)?;
            let (_, what) = self.what(start, last, self.context_around(start));
            if matches!(what, What::Function { .. }) {
                return Some(matches!(self.context(brace, first), Context::Block { returns: true }));
            }
            at = brace;
        }
        None
    }

    /// Down onto the line after one if it is blank, or a new line there.
    fn after_line(&self, offset: usize) -> Then {
        let mut rest = self.text[offset - self.base..].iter().skip_while(|c| matches!(c, ' ' | '\t' | '\r'));
        let is_line_end = rest.next() == Some(&'\n');
        let is_blank = rest.find(|c| !matches!(c, ' ' | '\t' | '\r')).is_none_or(|c| *c == '\n');
        if is_line_end && is_blank && self.text.len() > offset - self.base + 1 { Then::LineBelow } else { Then::NewLine }
    }

    /// The `if` or `match` in a statement whose block is missing, and whether there is something to check.
    fn header_in(&self, first: usize, tail: usize) -> Option<(usize, bool)> {
        // An arm's condition has no block.
        let arrow = self.outer(first, tail).find(|index| self.family == Family::Rust && self.is_pair(*index, ('=', '>')));
        let from = arrow.map_or(first, |arrow| (arrow + 1).min(tail));
        let outer: Vec<_> = self.outer(from, tail).collect();
        let index = outer.iter().rposition(|index| self.is_control(*index) || self.is_bare(*index) && self.word(*index) != "try")?;
        let control = outer[index];
        if control == first && self.family.has_parentheses()
            || self.ends_do(control)
            || self.family == Family::Script && self.word(control) != "switch"
        {
            return None;
        }
        let has_block = outer[index..].iter().any(|index| self.is(*index, '{'));
        let is_checked = self.is_control(control);
        (!has_block && (is_checked || control == tail)).then_some((control, is_checked))
    }

    /// Whether a value from `first` on is `match a {}` or the like, up to `tail`.
    fn header_ends(&self, first: usize, tail: usize) -> bool {
        self.pairs[tail].is_some() && self.tokens.get(first).is_some_and(|_| self.is_control(first) || self.is_bare(first))
    }

    /// `IfConditionFixer`, `WhileConditionFixer` and the like: parentheses, and something in them. Gives the statement that
    /// follows where it was taken for the condition.
    fn fix_parenthesized(&self, statement: &Statement, tail: usize, closers: String, fix: &mut Changes) -> Option<usize> {
        let Statement { word, last, body, ref open, .. } = *statement;
        let after = self.end(word);
        let name = self.word(word);
        let last_of_header = body.map_or(tail, |body| self.previous(body).unwrap_or(word));
        if !self.is(word + 1, '(') {
            if name == "catch" && self.family == Family::Script && last_of_header == word {
                return None;
            }
            let is_statement = self.is(last, ';') && last > word;
            if last_of_header == word || is_statement {
                let end = body.filter(|_| !is_statement).map_or(after, |body| self.start(body));
                fix.edits.push((after..end, if end > after { " () " } else { " ()" }.into()));
                fix.caret.get_or_insert(At::Edit(fix.edits.len() - 1, 2));
                return is_statement.then_some(word + 1);
            }
            fix.edits.push((after..self.start(word + 1), " (".into()));
            fix.put(self.end(last_of_header), &format!("{closers})"));
            return None;
        }
        let open_paren = word + 1;
        let is_open = open.contains(&open_paren);
        let close = self.pairs[open_paren];
        if is_open && self.is(last, ';') && name != "for" {
            // `if (a();`: what follows is the statement to do.
            fix.edits.push((self.end(open_paren)..self.end(open_paren), ")".into()));
            fix.caret.get_or_insert(At::Offset(self.end(open_paren)));
            fix.caret_before_text = true;
            return Some(word + 2);
        }
        let last_inside = if is_open { last_of_header } else { self.previous(close?)? };
        let mut closes_at = self.end(last_inside);
        if last_inside == open_paren {
            fix.caret.get_or_insert(At::Offset(self.end(open_paren)));
            fix.caret_before_text = true;
        } else if name == "for" {
            let inside: Vec<_> = self.outer(open_paren + 1, last_inside).collect();
            let count = inside.iter().filter(|index| self.is(**index, ';')).count();
            let is_each = inside.iter().any(|index| self.is(*index, ':') || matches!(self.word(*index), "in" | "of"));
            let end = self.end(last_inside);
            if !is_each && count < 2 {
                let assigns = inside.iter().any(|index| self.is(*index, '='));
                if count == 1 && !self.is(last_inside, ';') || count == 0 && assigns {
                    fix.put(end, "; ");
                    fix.caret.get_or_insert(At::Edit(fix.edits.len() - 1, 2));
                } else if count == 1 && last_inside > open_paren + 1 {
                    closes_at = self.after_semicolon(end, fix);
                }
            } else if !is_each && count == 2 && self.is(last_inside, ';') && !self.is(self.previous(last_inside).unwrap_or(0), ';') {
                closes_at = self.after_semicolon(end, fix);
            }
        }
        if is_open {
            fix.put(closes_at, &closers);
        }
        None
    }

    /// The caret goes a space after a `;` of `for` (`ForStatementFixer.registerErrorOffset`), where a bracket closes it too.
    fn after_semicolon(&self, end: usize, fix: &mut Changes) -> usize {
        if self.text.get(end - self.base) == Some(&' ') {
            fix.caret.get_or_insert(At::Offset(end + 1));
            fix.caret_before_text = true;
            return end + 1;
        }
        fix.put(end, " ");
        fix.caret.get_or_insert(At::Edit(fix.edits.len() - 1, 1));
        end
    }

    /// The same where there are no parentheses.
    fn fix_condition(&self, statement: &Statement, tail: usize, closers: String, fix: &mut Changes) -> Option<usize> {
        let Statement { word, body, .. } = *statement;
        let last = body.map_or(tail, |body| self.previous(body).unwrap_or(word));
        let end = self.end(last);
        fix.put(end, &closers);
        let has_in = |word: &str| self.outer(statement.word, last).any(|index| self.word(index) == word);
        if last == word {
            if self.family == Family::Rust || self.word(word) == "if" {
                fix.put(end, " ");
                fix.caret = Some(At::Edit(fix.edits.len() - 1, 1));
            }
        } else if self.family == Family::Rust && self.word(word) == "for" && !has_in("in") {
            fix.put(end, " in ");
            fix.caret = Some(At::Edit(fix.edits.len() - 1, 4));
        } else if self.family == Family::Rust && self.word(word) == "for" && self.word(last) == "in" {
            fix.put(end, " ");
            fix.caret = Some(At::Edit(fix.edits.len() - 1, 1));
        }
        None
    }

    /// `MissingIfBranchesFixer`: braces around the only statement after a condition, and around that after `else`.
    fn wrap(&self, statement: &Statement, header: usize, next: usize, fix: &mut Changes) {
        let indent = self.indent_text(statement.first);
        let inner = format!("{indent}{}", self.unit);
        let has_caret = fix.caret.is_some();
        let then = self.statement(next);
        let last = then.body.and_then(|body| self.pairs[body]).unwrap_or(then.last);
        let blank = if has_caret { String::new() } else { format!("{inner}\n") };
        fix.edits.push((self.end(header)..self.start(next), format!(" {{\n{blank}{inner}")));
        if !has_caret {
            fix.caret = Some(At::Edit(fix.edits.len() - 1, 3 + inner.chars().count()));
        }
        let other = self.next(last).filter(|next| self.word(*next) == "else");
        let Some(other) = other else {
            fix.put(self.end(last), &format!("\n{indent}}}"));
            return;
        };
        fix.edits.push((self.end(last)..self.start(other), format!("\n{indent}}} ")));
        if let Some(next) = self.next(other).filter(|next| !self.is(*next, '{') && !self.is_control(*next)) {
            let last = self.statement(next).last;
            fix.edits.push((self.end(other)..self.start(next), format!(" {{\n{inner}")));
            fix.put(self.end(last), &format!("\n{indent}}}"));
        }
    }

    /// `ParameterListFixer` and `MissingMethodBodyFixer`.
    #[allow(clippy::too_many_arguments)]
    fn complete_function(
        &self,
        statement: &Statement,
        (name, parameters): (usize, Option<usize>),
        tail: usize,
        closers: String,
        mut fix: Changes,
        (block, empty_block, in_block): (&str, &str, usize),
    ) -> Fix {
        let Statement { first, last, context, word, body, .. } = *statement;
        let end = body.map_or(self.end(tail), |body| self.end(self.previous(body).unwrap_or(tail)));
        if parameters.is_none() {
            fix.put(end, "()");
            fix.caret.get_or_insert(At::Edit(fix.edits.len() - 1, 1));
        }
        fix.put(end, &closers);
        if self.is_pair(tail, ('-', '>')) {
            fix.put(end, " ");
            fix.caret.get_or_insert(At::Edit(fix.edits.len() - 1, 1));
        }
        if let Some(body) = body {
            return self.enter_block(body, first, fix);
        }
        let modifier = |names: &[&str]| (first..name).any(|index| names.contains(&self.word(index)));
        let in_interface = matches!(context, Context::Class { is_interface: true }) && !modifier(&["default", "static", "private"])
            || matches!(context, Context::Members);
        let has_no_body = in_interface
            || modifier(&["abstract", "native", "declare"])
            || self.family == Family::C && (self.is_header_file || modifier(&["extern"]) || self.is(last, ';'))
            || self.family == Family::C && self.outer(word, tail).any(|index| self.is(index, '='));
        if has_no_body {
            if !self.is(last, ';') && self.has_semicolons() {
                fix.put(self.end(tail), ";");
            }
            let then = if fix.edits.is_empty() { Then::NewLine } else { Then::Stay };
            return fix.done(At::Offset(self.end(last)), then);
        }
        if self.is(last, ';') {
            fix.edits.push((self.end(tail)..self.end(last), String::new()));
        }
        fix.put_block(self.end(last), block, empty_block, in_block)
    }

    fn complete_arrow(&self, last: usize, mut fix: Changes, (block, in_block): (&str, usize)) -> Result<Fix, Changes> {
        let is_alone = self.next(last).is_none_or(|next| self.tokens[next].line > self.tokens[last].line);
        if !self.is_pair(last, ('-', '>')) || !is_alone {
            return Err(fix);
        }
        fix.put(self.end(last), block);
        let edit = fix.edits.len() - 1;
        Ok(fix.done(At::Edit(edit, in_block), Then::Stay))
    }

    /// `PlainEnterProcessor.expandCodeBlock`: onto a blank line at the start of the block.
    fn enter_block(&self, brace: usize, first: usize, mut fix: Changes) -> Fix {
        if fix.caret.is_some() {
            return fix.done(At::Offset(self.end(brace)), Then::Stay);
        }
        let after = self.end(brace);
        let Some(close) = self.pairs[brace] else { return fix.done(At::Offset(after), Then::Enter) };
        let blank: String = self.text[after - self.base..].iter().take_while(|c| c.is_whitespace()).collect();
        if blank.matches('\n').count() >= 2 {
            let line = blank.find('\n').unwrap_or(0) + 1;
            return fix.done(At::Offset(after + line), Then::LineEnd);
        }
        if close == brace + 1 {
            let indent = self.indent_text(first);
            fix.edits.push((after..self.start(close), format!("\n{indent}{}\n{indent}", self.unit)));
            let edit = fix.edits.len() - 1;
            return fix.done(At::Edit(edit, 1 + indent.chars().count() + self.unit.chars().count()), Then::Entered);
        }
        fix.done(At::Offset(after), if blank.contains('\n') { Then::NewLine } else { Then::Enter })
    }

    /// `CommentBreakerEnterProcessor`: the next line is a comment too.
    fn complete_comment(&self, index: usize, caret: usize) -> Fix {
        let token = &self.tokens[index];
        let text: String = self.text[token.range.start - self.base..token.range.end - self.base].iter().collect();
        if text.starts_with("/*") {
            return Fix::only(caret, if text.ends_with("*/") && text.len() > 3 { Then::NewLine } else { Then::Enter });
        }
        let sign: String = text.chars().take_while(|c| matches!(c, '/' | '#' | '!')).collect();
        let text = format!("\n{}{sign} ", self.indent_text(index));
        let length = text.chars().count();
        Fix { edits: vec![(self.end(index)..self.end(index), text)], caret: At::Edit(0, length), then: Then::Stay }
    }

    /// `JsonObjectPropertyFixer` and `JsonArrayElementFixer`.
    fn complete_json(&self, index: usize) -> Fix {
        let mut fix = Changes::default();
        let ends_line = |at: usize| self.next(at).is_none_or(|next| self.tokens[next].line > self.line_after(index));
        let mut at = index;
        if self.is(at, ',') {
            return Fix::only(self.end(at), Then::NewLine);
        }
        loop {
            // The key or value with the token, and what is right before it.
            let last = self.pairs[at].filter(|pair| *pair > at).unwrap_or(at);
            if self.line_after(last) != self.line_after(index) {
                break;
            }
            if let Kind::Text(Some(end)) = self.tokens[last].kind {
                fix.put(self.end(last), end);
            }
            let open = self.pairs[last].filter(|pair| *pair < last).unwrap_or(at);
            let opener = self.opener(open);
            let is_key =
                opener.is_some_and(|opener| self.is(opener, '{')) && self.previous(open).is_none_or(|before| !self.is(before, ':'));
            if is_key && !self.is(last, ':') {
                if ends_line(last) {
                    if self.is_word(last) {
                        fix.edits.push((self.start(last)..self.start(last), "\"".into()));
                        fix.put(self.end(last), "\"");
                    }
                    fix.put(self.end(last), ": ");
                    return fix.done(At::Offset(self.end(last)), Then::Stay);
                }
            } else if self.is(last, ':') {
                let has_space = self.text.get(self.end(last) - self.base) == Some(&' ');
                return fix.done(At::Offset(self.end(last) + usize::from(has_space)), Then::Stay);
            } else if opener.is_some() && ends_line(last) {
                fix.put(self.end(last), ",");
                return fix.done(At::Offset(self.end(last)), Then::NewLine);
            }
            match opener {
                Some(opener) if self.pairs[opener].is_some() => at = opener,
                _ => break,
            }
        }
        fix.done(At::Offset(self.end(index)), Then::NewLine)
    }
}

/// A [`Fix`] in the making.
#[derive(Default)]
struct Changes {
    edits: Edits,
    /// Where something has to be typed first (`registerUnresolvedError`).
    caret: Option<At>,
    /// The caret stays before what is put in at its offset.
    caret_before_text: bool,
}

impl Changes {
    fn put(&mut self, at: usize, text: &str) {
        if !text.is_empty() {
            self.edits.push((at..at, text.to_owned()));
        }
    }

    fn done(self, caret: At, then: Then) -> Fix {
        let Self { edits, caret: own, caret_before_text } = self;
        let Some(own) = own else { return Fix { edits, caret, then } };
        let caret = match own {
            At::Offset(offset) if caret_before_text => At::Before(offset),
            own => own,
        };
        Fix { edits, caret, then: Then::Stay }
    }

    /// Adds a block with a line in it, or none if the caret has to be elsewhere.
    fn put_block(mut self, at: usize, block: &str, empty: &str, in_block: usize) -> Fix {
        self.put(at, if self.caret.is_some() { empty } else { block });
        let edit = self.edits.len() - 1;
        self.done(At::Edit(edit, in_block), Then::Entered)
    }
}

fn source<'a>(document: &Document, (caret, is_chosen): (usize, bool), family: Family, text: &'a mut Vec<char>) -> Source<'a> {
    let line = document.position_of(caret).0;
    let mut start = document.char_index(line.saturating_sub(REACH.0), 0);
    // Not in the middle of a comment.
    let after = (start + 1).min(document.len_chars());
    if let Some((literal, _)) = document.literals(start..after).first().filter(|(literal, _)| start > 0 && literal.contains(&start)) {
        start = literal.start;
    }
    let last = (line + REACH.1).min(document.line_count() - 1);
    let end = document.char_index(last, document.line_len(last));
    *text = document.rope().slice(start..end).chars().collect();
    let tokens = tokens::tokens(text, start, document.position_of(start).0, family);
    let pairs = tokens::pairs(&tokens);
    let (columns, tabs) = indent_style(document, document.syntax().map(|syntax| syntax.language().typing()));
    let unit = if tabs { "\t".to_owned() } else { " ".repeat(columns) };
    let is_header_file = document.name().and_then(|name| name.rsplit_once('.')).is_some_and(|(_, extension)| extension.starts_with('h'));
    Source { text, base: start, family, is_header_file, caret, tokens, pairs, unit, is_chosen }
}

/// What the caret is at: the last thing before it in its line, else the first after it (`SmartEnterProcessor.getStatementAtCaret`).
fn token_at(source: &Source, caret: usize, line: usize) -> Option<usize> {
    let before = source
        .tokens
        .iter()
        .rposition(|token| token.range.start < caret)
        .filter(|index| source.end(*index) >= caret || source.line_after(*index) == line);
    before.or_else(|| source.tokens.iter().position(|token| token.range.start >= caret && token.line == line))
}

fn fix(source: &Source, caret: usize, line: usize) -> Fix {
    let plain = Fix::only(caret, Then::NewLine);
    let Some(index) = token_at(source, caret, line) else { return plain };
    if source.tokens[index].kind == Kind::Comment {
        let is_over = source.end(index) <= caret;
        // What is before it, if that isn't complete.
        let before = source.previous(index).filter(|before| source.line_after(*before) == line);
        let before = before.map(|before| fix_at(source, before, caret));
        return match before {
            Some(fix) if is_over || source.family != Family::Python && !fix.edits.is_empty() => fix,
            // Only within one, but in Python.
            _ if is_over && source.family != Family::Python => plain,
            _ => source.complete_comment(index, caret),
        };
    }
    fix_at(source, index, caret)
}

/// Completes what the token `index` is in.
fn fix_at(source: &Source, index: usize, caret: usize) -> Fix {
    let plain = Fix::only(caret, Then::NewLine);
    if source.family == Family::Python {
        return source.complete_python(index);
    }
    if source.is(index, '{') && source.end(index) <= caret {
        let is_empty = source.pairs[index].is_some_and(|close| source.start(close) == source.end(index));
        return if is_empty || source.pairs[index].is_none() { Fix::only(source.end(index), Then::Enter) } else { plain };
    }
    if source.family == Family::Json {
        return source.complete_json(index);
    }
    if source.is(index, '}') {
        // Only a value's brace is in a statement.
        let Some(open) = source.pairs[index] else { return plain };
        let first = source.start_of(index);
        let statement = source.statement(open);
        let is_entry = source.brace_around(open).is_some_and(|brace| source.context(brace, open).has_commas());
        let is_value = (first < open || is_entry && statement.what == What::Entry)
            && statement.body != Some(open)
            && !matches!(source.context(open, open + 1), Context::Class { .. } | Context::Switch if first == open);
        let is_block = statement.first == open && !is_entry
            || matches!(source.word(source.previous(open).unwrap_or(0)), "else" | "loop" | "unsafe")
                && !matches!(statement.what, What::Simple | What::Entry);
        if !is_value || is_block {
            return plain;
        }
    }
    source.complete(index)
}

/// Whether there are rules for a document's language.
pub(crate) fn is_supported(document: &Document) -> bool {
    document.syntax().is_some_and(|syntax| Family::of(syntax.language().name).is_some())
}

/// Completes the statement at `caret`, or starts a new line where there is nothing to complete, unless what is there has
/// just been chosen from the suggestions.
pub(crate) fn complete(document: &Document, caret: usize, is_chosen: bool, settings: SmartKeysSettings) -> Option<Completed> {
    let family = Family::of(document.syntax()?.language().name)?;
    let line = document.position_of(caret).0;
    let mut text = Vec::new();
    let source = source(document, (caret, is_chosen), family, &mut text);
    let Fix { mut edits, caret: at, mut then } = fix(&source, caret, line);
    if is_chosen && edits.is_empty() {
        then = Then::Stay;
    }
    let is_last = line + 1 >= document.line_count();
    let separator = if is_last { "\n".into() } else { crate::line_actions::separator(document, line) };
    if separator == "\r\n" {
        // Only the caret's place in a text has to follow.
        for (_, text) in &mut edits {
            *text = text.replace('\n', "\r\n");
        }
    }
    let mut order: Vec<usize> = (0..edits.len()).collect();
    order.sort_by_key(|index| edits[*index].0.start);
    let mut after = document.clone();
    let mut shift = 0_isize;
    let mut caret = match at {
        At::Offset(offset) | At::Before(offset) => offset,
        At::Edit(..) => 0,
    };
    for index in order {
        let (range, text) = &edits[index];
        let length = text.chars().count();
        let start = range.start.saturating_add_signed(shift);
        after.replace(start, start + range.len(), text);
        match at {
            At::Edit(edit, within) if edit == index => {
                let breaks =
                    if separator == "\r\n" { text.replace("\r\n", "\n").chars().take(within).filter(|c| *c == '\n').count() } else { 0 };
                caret = start + within + breaks;
            }
            At::Offset(offset) if range.end <= offset => caret = caret.saturating_add_signed(length as isize - range.len() as isize),
            At::Before(offset) if range.end <= offset && range.start < offset => {
                caret = caret.saturating_add_signed(length as isize - range.len() as isize);
            }
            _ => {}
        }
        shift += length as isize - range.len() as isize;
    }
    after.parse(Some(crate::statement_moving::PARSE_BUDGET));
    caret = follow_up(document, &mut after, caret, then, settings);
    let (range, text) = difference(document, &after);
    Some(Completed { range, text, caret, enters: matches!(then, Then::Entered | Then::NewLine | Then::Enter) })
}

/// Does what is to be done after the changes; gives the caret.
fn follow_up(document: &Document, after: &mut Document, caret: usize, then: Then, settings: SmartKeysSettings) -> usize {
    let (line, _) = after.position_of(caret);
    let edit = match then {
        Then::Stay | Then::Entered => return caret,
        Then::LineBelow | Then::LineEnd => {
            let line = if then == Then::LineBelow { line + 1 } else { line };
            let end = crate::line_actions::line_end(after, line);
            match Code::new(after, end..end, settings).styled_as(document).line_end(end) {
                Some(edit) => edit,
                None => return end,
            }
        }
        Then::NewLine | Then::Enter => {
            let at = if then == Then::Enter { caret } else { crate::line_actions::line_end(after, line) };
            Code::new(after, at..at, settings).styled_as(document).enter(at..at)
        }
    };
    after.replace(edit.range.start, edit.range.end, &edit.text);
    edit.range.start + edit.caret
}

/// The part of a text that differs in the other, and what is there in that.
pub(crate) fn difference(before: &Document, after: &Document) -> (Range<usize>, String) {
    let (old, new) = (before.rope(), after.rope());
    let most = old.len_chars().min(new.len_chars());
    let start = old.chars().zip(new.chars()).take_while(|(a, b)| a == b).count();
    let (mut from_end, mut to_end) = (old.chars_at(old.len_chars()), new.chars_at(new.len_chars()));
    let mut end = 0;
    while end < most - start && from_end.prev() == to_end.prev() {
        end += 1;
    }
    (start..old.len_chars() - end, new.slice(start..new.len_chars() - end).to_string())
}
