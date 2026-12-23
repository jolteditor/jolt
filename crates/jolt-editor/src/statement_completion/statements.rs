//! Finds the statement at a place, and what is around it.

use super::tokens::{Family, Kind};
use super::{Context, Source, Statement, What};

/// Words after which a line's end isn't a statement's.
const LEADING: &[&str] = &[
    "extends",
    "implements",
    "throws",
    "new",
    "in",
    "as",
    "is",
    "of",
    "let",
    "var",
    "val",
    "else",
    "do",
    "try",
    "public",
    "private",
    "protected",
    "static",
    "final",
    "abstract",
    "pub",
    "async",
    "unsafe",
    "where",
    "instanceof",
    "mut",
    "ref",
    "dyn",
    "impl",
    "export",
    "default",
    "case",
    "extern",
    "inline",
    "virtual",
    "await",
    "typeof",
    "not",
    "and",
    "or",
];
/// Words that go on with what the line before began.
const TRAILING: &[&str] = &[
    "extends",
    "implements",
    "throws",
    "where",
    "instanceof",
    "as",
    "in",
    "of",
    "and",
    "or",
    "is",
    "permits",
    "with",
    "noexcept",
    "override",
];

impl Source<'_> {
    pub(super) fn word(&self, index: usize) -> &str {
        self.tokens.get(index).map_or("", |token| &token.word)
    }

    pub(super) fn is(&self, index: usize, sign: char) -> bool {
        self.tokens.get(index).is_some_and(|token| token.kind == Kind::Sign(sign))
    }

    pub(super) fn is_pair(&self, index: usize, pair: (char, char)) -> bool {
        self.tokens.get(index).is_some_and(|token| token.kind == Kind::Pair(pair.0, pair.1))
    }

    pub(super) fn is_word(&self, index: usize) -> bool {
        self.tokens.get(index).is_some_and(|token| token.kind == Kind::Word)
    }

    pub(super) fn start(&self, index: usize) -> usize {
        self.tokens[index].range.start
    }

    pub(super) fn end(&self, index: usize) -> usize {
        self.tokens[index].range.end
    }

    /// The token before, comments aside.
    pub(super) fn previous(&self, index: usize) -> Option<usize> {
        self.tokens[..index].iter().rposition(|token| token.kind != Kind::Comment)
    }

    pub(super) fn next(&self, index: usize) -> Option<usize> {
        (index + 1..self.tokens.len()).find(|index| self.tokens[*index].kind != Kind::Comment)
    }

    /// The tokens from one to another, without what is in brackets that are closed: these are left out after the first.
    pub(super) fn outer(&self, first: usize, last: usize) -> impl Iterator<Item = usize> + '_ {
        let mut index = first;
        std::iter::from_fn(move || {
            while index <= last && self.tokens[index].kind == Kind::Comment {
                index += 1;
            }
            let own = (index <= last).then_some(index)?;
            index = self.pairs[own].filter(|pair| *pair > own).unwrap_or(own) + 1;
            Some(own)
        })
    }

    /// The indentation of the line that a token is in, in characters from its start.
    pub(super) fn indent(&self, index: usize) -> usize {
        self.tokens[..=index].iter().rev().find_map(|token| token.indent).unwrap_or(0)
    }

    pub(super) fn indent_text(&self, index: usize) -> String {
        let first = self.tokens[..=index].iter().rev().find(|token| token.indent.is_some());
        first.map_or(String::new(), |token| {
            let start = token.range.start - self.base;
            self.text[start - token.indent.unwrap_or(0)..start].iter().collect()
        })
    }

    /// The innermost bracket open before a token.
    pub(super) fn opener(&self, index: usize) -> Option<usize> {
        let mut at = index;
        while at > 0 {
            at -= 1;
            match self.tokens[at].kind {
                Kind::Sign(')' | ']' | '}') => at = self.pairs[at].unwrap_or(at),
                Kind::Sign('(' | '[' | '{') => return Some(at),
                _ => {}
            }
        }
        None
    }

    pub(super) fn brace_around(&self, index: usize) -> Option<usize> {
        let mut at = self.opener(index)?;
        while !self.is(at, '{') {
            at = self.opener(at)?;
        }
        Some(at)
    }

    pub(super) fn is_control(&self, index: usize) -> bool {
        let next_opens = self.is(index + 1, '(');
        match (self.word(index), self.family) {
            ("if" | "for", _) => true,
            ("while" | "match", Family::Rust) => true,
            ("switch" | "select", Family::Go) => true,
            (_, Family::Rust | Family::Go) => false,
            ("while" | "switch" | "catch", _) => true,
            ("synchronized", Family::Java) => next_opens || !self.is_word(index + 1),
            ("foreach" | "lock" | "fixed", Family::Sharp) => true,
            ("using", Family::Sharp) => next_opens,
            ("foreach" | "elseif" | "match", Family::Php) => true,
            _ => false,
        }
    }

    pub(super) fn is_bare(&self, index: usize) -> bool {
        match (self.word(index), self.family) {
            ("else", _) => !self.tokens.get(index + 1).is_some_and(|_| self.is_control(index + 1)),
            ("loop", Family::Rust) => true,
            ("unsafe", Family::Rust) => !self.is_word(index + 1),
            (_, Family::Rust | Family::Go) => false,
            ("try" | "finally" | "do", _) => true,
            _ => false,
        }
    }

    pub(super) fn is_modifier(&self, index: usize) -> bool {
        let goes_on = self.is_word(index + 1);
        match (self.word(index), self.family) {
            ("pub", Family::Rust) => true,
            ("async" | "unsafe" | "default", Family::Rust) => goes_on,
            ("const", Family::Rust) => {
                matches!(self.tokens.get(index + 1).map(|_| self.word(index + 1)), Some("fn" | "unsafe" | "async" | "extern"))
            }
            ("extern", Family::Rust) => matches!(self.tokens.get(index + 1).map(|token| token.kind), Some(Kind::Text(_))),
            (_, Family::Rust | Family::Go) => false,
            (
                "public" | "private" | "protected" | "static" | "abstract" | "final" | "native" | "sealed" | "transient" | "volatile"
                | "internal" | "readonly" | "override" | "virtual" | "partial" | "async" | "export" | "declare" | "inline" | "extern"
                | "friend" | "constexpr" | "explicit" | "strictfp" | "unsafe" | "default",
                _,
            ) => goes_on || self.is(index + 1, '@'),
            ("synchronized", Family::Java) => goes_on,
            _ => false,
        }
    }

    /// The first word of a statement that isn't one about how it is to be seen, a label or an annotation.
    pub(super) fn telling(&self, first: usize) -> usize {
        let mut at = first;
        let past = |bracket: usize| self.pairs.get(bracket).copied().flatten().map_or(bracket, |pair| pair + 1);
        while at < self.tokens.len() {
            let next = if self.is_modifier(at) {
                let next = at + 1;
                match self.tokens.get(next).map(|token| token.kind) {
                    Some(Kind::Sign('(')) if self.family == Family::Rust => past(next),
                    Some(Kind::Text(_)) => next + 1,
                    _ => next,
                }
            } else if self.is(at, '@') && self.is_word(at + 1) && self.word(at + 1) != "interface" {
                let mut name = at + 1;
                while self.is(name + 1, '.') && self.is_word(name + 2) {
                    name += 2;
                }
                if self.is(name + 1, '(') { past(name + 1) } else { name + 1 }
            } else if self.is(at, '#') {
                past(at + 1 + usize::from(self.is(at + 1, '!')))
            } else if self.is(at, '[') && self.family == Family::Sharp {
                past(at)
            } else {
                break;
            };
            if next <= at || next >= self.tokens.len() {
                break;
            }
            at = next;
        }
        at
    }

    pub(super) fn what(&self, first: usize, last: usize, context: Context) -> (usize, What) {
        let word = self.telling(first);
        if word > last {
            return (first, What::Simple);
        }
        let name = self.word(word);
        let what = match context {
            Context::Switch if matches!(name, "case" | "default") => What::Label,
            Context::Arms => What::Arm,
            Context::Variants | Context::Fields | Context::List | Context::Values => What::Entry,
            Context::Members => What::Member,
            _ => {
                if name == "else" && self.tokens.get(word + 1).is_some_and(|_| self.is_control(word + 1)) {
                    return (word + 1, What::Control);
                }
                if self.ends_do(word) {
                    What::Simple
                } else if self.is_control(word) {
                    What::Control
                } else if self.is_bare(word) {
                    What::Bare
                } else if self.is_type(word, last) {
                    What::Type
                } else {
                    self.function(word, last, context).unwrap_or(What::Simple)
                }
            }
        };
        (word, what)
    }

    /// Whether a word is the `while` of `do {} while ()`.
    pub(super) fn ends_do(&self, index: usize) -> bool {
        self.word(index) == "while"
            && self.family.has_parentheses()
            && self
                .previous(index)
                .filter(|before| self.is(*before, '}'))
                .and_then(|before| self.previous(self.pairs[before]?))
                .is_some_and(|before| self.word(before) == "do")
    }

    pub(super) fn is_type(&self, word: usize, last: usize) -> bool {
        let is_named = self.is_word(word + 1) || word == last;
        let then = |sign| self.outer(word, last).any(|index| self.is(index, sign));
        match (self.word(word), self.family) {
            ("struct" | "union", Family::Rust) => is_named && !then('(') && !then(';'),
            ("enum" | "trait" | "impl", Family::Rust) => true,
            // The tests' module is written where it is.
            ("mod", Family::Rust) => self.is_word(word + 1) && matches!(self.word(word + 1), "tests" | "test") && !then(';'),
            ("type", Family::Go) => self.outer(word, last).any(|index| matches!(self.word(index), "struct" | "interface")),
            (_, Family::Rust | Family::Go) => false,
            ("class" | "enum" | "struct" | "union" | "namespace", Family::C) => {
                // Not `struct A a`.
                let names = self.outer(word + 1, last).take_while(|index| !self.is(*index, ':') && !self.is(*index, '{'));
                names.filter(|index| self.word(*index) != "class" && self.word(*index) != "final").count() <= 1 && !then(';')
            }
            ("class" | "interface" | "enum", _) => true,
            ("record", Family::Java | Family::Sharp) => is_named,
            ("struct" | "namespace", Family::Sharp) | ("trait", Family::Php) | ("namespace", Family::Script) => !then(';'),
            _ => self.is(word, '@') && self.tokens.get(word + 1).is_some_and(|_| self.word(word + 1) == "interface"),
        }
    }

    pub(super) fn function(&self, word: usize, last: usize, context: Context) -> Option<What> {
        let keyword = match self.family {
            Family::Rust => "fn",
            Family::Go => "func",
            _ => "function",
        };
        if self.word(word) == keyword {
            let mut name = word + 1;
            // A method's receiver in Go, a generator's asterisk.
            if self.family == Family::Go && self.is(name, '(') {
                name = self.pairs[name].filter(|pair| self.is_word(pair + 1))? + 1;
            } else if self.is(name, '*') || self.is(name, '&') {
                name += 1;
            }
            if !self.is_word(name) || name > last {
                return None;
            }
            let parameters = (name + 1..=last).find(|index| self.is(*index, '('));
            return Some(What::Function { name, parameters });
        }
        let is_member = matches!(context, Context::Class { .. });
        let may_be = match self.family {
            Family::Java | Family::Sharp => is_member,
            Family::C => is_member || context == Context::Top,
            Family::Script => is_member,
            _ => false,
        };
        if !may_be || matches!(self.word(word), "return" | "typedef" | "using" | "import" | "package" | "new" | "throw") {
            return None;
        }
        let mut outer = self.outer(word, last).take_while(|index| !self.is(*index, '=') && !self.is(*index, ';') && !self.is(*index, '{'));
        let Some(parameters) = outer.find(|index| self.is(*index, '(')) else {
            // `void x` can only be a method.
            let is_method = self.word(word) == "void" && self.is_word(word + 1) && word + 1 == last && is_member;
            return is_method.then_some(What::Function { name: word + 1, parameters: None });
        };
        let name = self.previous(parameters)?;
        let is_named = self.is_word(name) && (name > word || name == word && is_member);
        is_named.then_some(What::Function { name, parameters: Some(parameters) })
    }

    /// Whether a line's end between two tokens that follow each other ends a statement.
    pub(super) fn breaks(&self, before: usize, after: usize) -> bool {
        let (first, second) = (&self.tokens[before], &self.tokens[after]);
        let is_text = |kind| matches!(kind, Kind::Number | Kind::Text(_));
        if !self.tokens[before + 1..=after].iter().any(|token| token.indent.is_some()) {
            let joins = TRAILING.contains(&self.word(after)) || matches!(self.word(after), "if" | "else" | "async");
            let is_abi = self.previous(before).is_some_and(|before| self.word(before) == "extern");
            return is_text(first.kind) && second.kind == Kind::Word && !joins && !is_abi && self.family != Family::Json;
        }
        if self.family == Family::Go {
            const OPEN: &[&str] = &[
                "if",
                "for",
                "switch",
                "func",
                "type",
                "var",
                "const",
                "import",
                "go",
                "defer",
                "range",
                "case",
                "chan",
                "map",
                "struct",
                "interface",
                "select",
                "else",
                "package",
            ];
            return match first.kind {
                Kind::Word => !OPEN.contains(&self.word(before)),
                Kind::Number | Kind::Text(_) | Kind::Sign(')' | ']' | '}') | Kind::Pair('+', '+') | Kind::Pair('-', '-') => true,
                _ => false,
            };
        }
        // Something new, whatever was before.
        let is_annotation = first.kind == Kind::Sign(')')
            && self.pairs[before].and_then(|open| self.previous(open)).is_some_and(|name| self.annotates(name));
        let waits = self.leads(before) && !matches!(self.word(before), "do" | "else")
            || matches!(first.kind, Kind::Sign(',' | ':' | '=' | '(' | '[' | '{'));
        if self.begins_statement(after) && !waits && !is_annotation && !self.annotates(before) {
            return true;
        }
        let ends = match first.kind {
            Kind::Word => !self.leads(before),
            Kind::Sign('*') => self.previous(before).is_some_and(|before| self.is(before, '.') || self.is_pair(before, (':', ':'))),
            // A type's.
            Kind::Sign('>') => second.kind == Kind::Word,
            Kind::Number | Kind::Text(_) | Kind::Sign(')' | ']' | '}' | '?') | Kind::Pair('+', '+') | Kind::Pair('-', '-') => true,
            _ => false,
        };
        let starts = match second.kind {
            Kind::Word => !TRAILING.contains(&self.word(after)),
            Kind::Number | Kind::Text(_) | Kind::Sign('@' | '#') => true,
            // Not a sign between two values.
            Kind::Sign('*' | '&' | '!') => self.tokens.get(after + 1).is_some_and(|next| next.range.start == second.range.end),
            Kind::Sign('(' | '[') => self.indent(after) <= self.indent(before),
            _ => false,
        };
        let is_deeper = matches!(first.kind, Kind::Word | Kind::Sign('>')) && self.indent(after) > self.indent(before);
        ends && starts && !is_deeper
    }

    /// Whether a word is an annotation's name.
    pub(super) fn annotates(&self, name: usize) -> bool {
        self.previous(name).is_some_and(|before| self.is(before, '@'))
    }

    /// Whether something has to follow a word.
    pub(super) fn leads(&self, index: usize) -> bool {
        const NAMES: &[&str] = &["new", "await", "is", "of", "val", "var", "not", "and", "or", "typeof", "final", "default", "case", "do"];
        let word = self.word(index);
        LEADING.contains(&word) && !(self.family == Family::Rust && NAMES.contains(&word))
    }

    /// Whether a word can only start a statement.
    pub(super) fn begins_statement(&self, index: usize) -> bool {
        const STARTS: &[&str] =
            &["return", "break", "continue", "throw", "let", "var", "use", "fn", "function", "import", "package", "using"];
        self.is_word(index)
            && (STARTS.contains(&self.word(index))
                || self.family == Family::Rust && matches!(self.word(index), "const" | "static" | "type" | "mod")
                || self.is_modifier(index) && self.word(index) != "default"
                || self.is_control(index) && self.word(index) != "match"
                || self.is_type(index, index + 1))
    }

    /// Where the statement with a token starts, and whether it is what a label or a condition leads to.
    pub(super) fn start_of(&self, index: usize) -> usize {
        let mut at = index;
        if matches!(self.tokens[at].kind, Kind::Sign(')' | ']' | '}')) {
            at = self.pairs[at].unwrap_or(at);
        }
        while let Some(before) = self.previous(at) {
            let opener = self.opener(at);
            // A line's end is nothing in brackets that are closed.
            let is_enclosed = opener.is_some_and(|opener| !self.is(opener, '{') && self.pairs[opener].is_some_and(|pair| pair > index));
            if (!is_enclosed || self.family == Family::Go) && !self.is(before, '{') && self.breaks(before, at) && !self.is_opening(before) {
                return at;
            }
            let is_brace = self.is(at, '{');
            at = match self.tokens[before].kind {
                Kind::Sign('{') => {
                    if !self.is_within_line(before, index) {
                        return at;
                    }
                    before
                }
                Kind::Sign(',') => {
                    let ends_entry = opener.is_some_and(|opener| self.splits(before, opener, at) && !self.is_within_line(opener, index));
                    if ends_entry {
                        return at;
                    }
                    before
                }
                Kind::Sign(';') => {
                    if !self.is_in_header(before) {
                        return at;
                    }
                    before
                }
                Kind::Sign(')') => {
                    let open = self.pairs[before].unwrap_or(before);
                    let checks = self.previous(open).is_some_and(|word| self.is_control(word) && !self.ends_do(word));
                    if self.family.has_parentheses() && checks && !is_brace && !self.is(at, ')') {
                        return at;
                    }
                    open
                }
                Kind::Sign(']') => self.pairs[before].unwrap_or(before),
                Kind::Sign('}') => {
                    // What the `if` of an `else` is part of.
                    if self.word(at) == "else"
                        && let Some(open) = self.pairs[before]
                    {
                        let start = self.start_of(open);
                        let telling = self.telling(start);
                        return if self.is_control(telling) || self.word(telling) == "else" || telling == open { at } else { start };
                    }
                    let goes_on = match self.tokens[at].kind {
                        Kind::Sign(sign) => !matches!(sign, '{' | '@' | '#' | '(' | '['),
                        Kind::Pair(..) => true,
                        Kind::Word => TRAILING.contains(&self.word(at)),
                        _ => false,
                    };
                    let Some(open) = self.pairs[before].filter(|_| goes_on) else { return at };
                    open
                }
                Kind::Sign(':') if self.ends_label(before) => return at,
                Kind::Pair('-', '>') if !is_brace && self.family == Family::Java && self.ends_label(before) => return at,
                Kind::Word if matches!(self.word(before), "else" | "do") && !is_brace && !self.is_control(at) => return at,
                _ => before,
            };
        }
        at
    }

    /// Whether a comma is between two entries of what a bracket opens, not in the arguments of a type.
    pub(super) fn splits(&self, comma: usize, opener: usize, next: usize) -> bool {
        if !self.is(opener, '{') {
            return false;
        }
        let context = self.context(opener, next);
        let is_in_type = context == Context::Fields && {
            let from =
                self.tokens[opener + 1..comma].iter().rposition(|token| token.indent.is_some()).map_or(opener + 1, |at| opener + 1 + at);
            let count = |sign| (from..comma).filter(|index| self.is(*index, sign)).count();
            count('<') > count('>')
        };
        context.has_commas() && !is_in_type
    }

    /// Whether a semicolon is between the parts of what `for` does, or Go's `if` and `switch`.
    pub(super) fn is_in_header(&self, semicolon: usize) -> bool {
        let opener = self.opener(semicolon).filter(|opener| self.is(*opener, '('));
        if self.family != Family::Go {
            return opener.and_then(|opener| self.previous(opener)).is_some_and(|word| self.word(word) == "for");
        }
        let start = self.tokens[..semicolon].iter().rposition(|token| token.indent.is_some()).unwrap_or(0);
        (start..semicolon).any(|index| matches!(self.word(index), "if" | "for" | "switch"))
    }

    pub(super) fn is_opening(&self, index: usize) -> bool {
        matches!(self.tokens[index].kind, Kind::Sign('(' | '[' | '{'))
    }

    /// Whether a sign ends `case a` or `default`.
    pub(super) fn ends_label(&self, index: usize) -> bool {
        let mut at = index;
        while let Some(before) = self.previous(at) {
            match self.tokens[before].kind {
                Kind::Word if matches!(self.word(before), "case" | "default") => return true,
                Kind::Sign(';' | '{' | ':' | '?') => return false,
                Kind::Sign(')' | ']' | '}') => match self.pairs[before] {
                    Some(open) => at = open,
                    None => return false,
                },
                _ => at = before,
            }
        }
        false
    }

    /// Whether the entry at a token is in braces with something else on its line: it is part of a longer statement.
    pub(super) fn is_within_line(&self, brace: usize, index: usize) -> bool {
        match self.context(brace, index) {
            Context::Values => return true,
            context if context.has_commas() => {}
            _ => return false,
        }
        let Some(close) = self.pairs[brace].filter(|close| *close > index) else { return true };
        if self.tokens[close].line == self.tokens[index].line && self.tokens[brace].line == self.tokens[close].line {
            return true;
        }
        let mut last = index;
        for at in self.outer(index, close) {
            if at > index && self.tokens[at].line > self.line_after(last) {
                return false;
            }
            if self.is(at, ',') || at == close {
                let next = if at == close { Some(at) } else { self.next(at) };
                return next.is_some_and(|next| self.tokens[next].line == self.line_after(last));
            }
            last = self.pairs[at].filter(|pair| *pair > at).unwrap_or(at);
        }
        false
    }

    /// The line where a token ends.
    pub(super) fn line_after(&self, index: usize) -> usize {
        let token = &self.tokens[index];
        let text = &self.text[token.range.start - self.base..token.range.end - self.base];
        token.line + text.iter().filter(|c| **c == '\n').count()
    }

    /// What is in the braces that a token opens, for a statement that starts at `first`.
    pub(super) fn context(&self, brace: usize, first: usize) -> Context {
        let Some(before) = self.previous(brace) else { return Context::Block { returns: false } };
        let start = self.header_start(brace);
        let word = self.telling(start).min(before);
        let outer: Vec<_> = self.outer(start, before).collect();
        let last_control = outer.iter().rev().find(|index| self.is_control(**index)).map(|index| self.word(*index));
        let kind = self.tokens[before].kind;
        let block = || Context::Block { returns: self.gives_back(start) };
        let name = self.word(word);
        let is_value_end = matches!(kind, Kind::Word | Kind::Sign('>' | ']'));
        match self.family {
            Family::Rust => match (name, kind) {
                (_, Kind::Pair('=', '>')) | (_, Kind::Sign('|')) | (_, Kind::Pair('|', '|')) => block(),
                _ if matches!(self.word(before), "else" | "loop" | "unsafe" | "async" | "move" | "try") => block(),
                ("struct" | "union", _) => Context::Fields,
                ("enum", _) => Context::Variants,
                ("trait", _) => Context::Class { is_interface: true },
                ("impl" | "mod", _) => Context::Class { is_interface: false },
                ("fn", _) => Context::Block { returns: outer.iter().any(|index| self.is_pair(*index, ('-', '>'))) },
                ("use", _) => Context::List,
                _ if start == brace || self.telling(start) == brace => block(),
                (_, Kind::Text(_)) if self.previous(before).is_some_and(|word| self.word(word) == "extern") => {
                    Context::Class { is_interface: true }
                }
                _ if last_control == Some("match") => Context::Arms,
                _ if last_control.is_some() => block(),
                _ if is_value_end => Context::List,
                _ => block(),
            },
            Family::Go => {
                let telling = outer
                    .iter()
                    .rev()
                    .map(|index| self.word(*index))
                    .find(|word| matches!(*word, "func" | "if" | "for" | "switch" | "select" | "struct" | "interface" | "else"));
                match telling {
                    Some("struct" | "interface") if matches!(self.word(before), "struct" | "interface") => Context::Members,
                    Some("func") => {
                        Context::Block { returns: !self.is(before, ')') || self.pairs[before].is_some_and(|open| self.is(open - 1, ')')) }
                    }
                    Some("switch" | "select") => Context::Switch,
                    Some("if" | "for" | "else") => block(),
                    // `[]struct{…}{`.
                    _ if self.pairs[before].and_then(|open| self.previous(open)).is_some_and(|word| self.word(word) == "struct") => {
                        Context::List
                    }
                    _ if is_value_end || matches!(kind, Kind::Sign('{' | ',' | ':' | '}')) && self.is_in_list(brace) => Context::List,
                    _ => block(),
                }
            }
            _ => {
                let has = |name: &str| outer.iter().any(|index| self.word(*index) == name);
                match kind {
                    Kind::Pair('=', '>') | Kind::Pair('-', '>') => return block(),
                    Kind::Sign('=' | '[' | '(' | ']' | '?' | ':') => {
                        // The last value of an array takes no comma there.
                        if self.family == Family::Java {
                            return Context::Values;
                        }
                        return if self.word(word) == "type" {
                            Context::Members
                        } else if self.ends_label(before) {
                            block()
                        } else {
                            Context::List
                        };
                    }
                    Kind::Sign(',' | '{') if self.is_in_list(brace) => {
                        return if self.family == Family::Java { Context::Values } else { Context::List };
                    }
                    Kind::Sign(',' | '{') => return block(),
                    _ => {}
                }
                if self.word(before) == "return" || self.family == Family::Script && matches!(name, "import" | "export") && before == word {
                    return Context::List;
                }
                if start == brace {
                    return block();
                }
                let is_new = self.is(before, ')')
                    && self.pairs[before]
                        .is_some_and(|open| self.outer(start, open).any(|index| self.word(index) == "new" && index + 3 >= open));
                if is_new && self.family == Family::Java || has("class") || has("record") && name == "record" {
                    if self.family == Family::C && has("enum") {
                        return Context::Variants;
                    }
                    return Context::Class { is_interface: false };
                }
                match name {
                    "enum" => {
                        // The constants of Java's end with a semicolon, and members follow.
                        let is_over = self.outer(brace + 1, first.max(brace + 1) - 1).any(|index| self.is(index, ';'));
                        if is_over { Context::Class { is_interface: false } } else { Context::Variants }
                    }
                    "struct" | "union" | "trait" => Context::Class { is_interface: false },
                    "interface" if self.family == Family::Script => Context::Members,
                    "interface" | "@" => Context::Class { is_interface: true },
                    "namespace" => Context::Top,
                    "extern" => Context::Top,
                    _ => match last_control {
                        Some("switch") => Context::Switch,
                        Some("match") => Context::List,
                        Some(_) => block(),
                        None => match self.function(word, before, self.context_around(start)) {
                            Some(What::Function { name, .. }) => {
                                let gives =
                                    name > word && self.word(name - 1) != "void" && matches!(self.family, Family::Java | Family::Sharp);
                                Context::Block { returns: gives }
                            }
                            _ => block(),
                        },
                    },
                }
            }
        }
    }

    pub(super) fn context_around(&self, first: usize) -> Context {
        self.brace_around(first).map_or(Context::Top, |brace| self.context(brace, first))
    }

    pub(super) fn is_in_list(&self, brace: usize) -> bool {
        self.opener(brace)
            .is_some_and(|opener| !self.is(opener, '{') || matches!(self.context(opener, brace), Context::List | Context::Values))
    }

    /// Whether a block at the start of a statement can be a value: the function around it gives one back.
    pub(super) fn gives_back(&self, start: usize) -> bool {
        match self.context_around(start) {
            Context::Block { returns } => returns,
            Context::Arms | Context::List | Context::Values | Context::Switch => true,
            _ => false,
        }
    }

    /// Where the statement starts whose block a brace opens.
    pub(super) fn header_start(&self, brace: usize) -> usize {
        let mut at = brace;
        while let Some(before) = self.previous(at) {
            if self.is(before, '{') || self.is(before, ';') && !self.is_in_header(before) {
                return at;
            }
            if self.is(before, '}') {
                let goes_on = TRAILING.contains(&self.word(at))
                    || matches!(self.tokens[at].kind, Kind::Sign(sign) if !matches!(sign, '{' | '@' | '#' | '(' | '['))
                    || matches!(self.tokens[at].kind, Kind::Pair(..));
                if !goes_on {
                    return at;
                }
            }
            if self.is(before, ',') && self.opener(at).is_some_and(|opener| self.splits(before, opener, at)) {
                return at;
            }
            if self.is(before, '(') || self.is(before, '[') {
                // What a call or list is given.
                if self.pairs[before].is_some_and(|pair| pair > brace) && !self.is_control(self.previous(before).unwrap_or(before)) {
                    return at;
                }
                at = before;
                continue;
            }
            let is_enclosed = self.opener(at).is_some_and(|opener| !self.is(opener, '{'));
            if !is_enclosed && at != brace && self.breaks(before, at) {
                return at;
            }
            if self.is(before, ':') && self.ends_label(before) {
                return at;
            }
            at = self.pairs[before].filter(|pair| *pair < before).unwrap_or(before);
        }
        at
    }

    /// Whether a brace in a statement opens its block, not a pattern, a type or a value.
    pub(super) fn starts_body(&self, brace: usize, word: usize, what: What) -> bool {
        let before = self.previous(brace);
        let after = self.pairs[brace].map(|pair| pair + 1);
        let is_after = |sign| after.is_some_and(|after| self.is(after, sign));
        match self.family {
            Family::Rust if what == What::Control => {
                !is_after('=') && !is_after('|') && !after.is_some_and(|after| after < self.tokens.len() && self.word(after) == "in")
            }
            Family::Go => {
                let before = before.map_or("", |before| self.word(before));
                let is_empty_type = matches!(before, "struct" | "interface") && self.word(word) != "type";
                let is_slice = self.previous(brace).and_then(|name| self.previous(name)).is_some_and(|before| self.is(before, ']'))
                    && what == What::Control;
                !is_empty_type && !is_slice
            }
            Family::Script => !before.is_some_and(|before| self.is(before, ':')),
            _ => true,
        }
    }

    /// The statement with the token `index`.
    pub(super) fn statement(&self, index: usize) -> Statement {
        let first = self.start_of(index);
        let context = match self.brace_around(first) {
            Some(brace) => self.context(brace, first),
            None => Context::Top,
        };
        let line_last = self.tokens.iter().rposition(|token| token.line <= self.line_after(index)).unwrap_or(index);
        let (word, what) = self.what(first, line_last.max(index), context);
        let has_body = matches!(what, What::Control | What::Bare | What::Type | What::Function { .. });
        let is_for = self.word(word) == "for";
        let line = self.line_after(index);
        let (mut open, mut body, mut last, mut at) = (Vec::new(), None, first, first);
        while let Some(token) = self.tokens.get(at) {
            if token.kind == Kind::Comment {
                at += 1;
                continue;
            }
            if at > index.max(first) {
                let is_enclosed = self.opener(at).is_some_and(|opener| opener >= first && !open.contains(&opener));
                if !is_enclosed && !self.is_opening(last) && self.breaks(last, at) {
                    break;
                }
                if !open.is_empty() && token.line > line && token.indent.is_some() {
                    if open.last() == Some(&last) {
                        break;
                    }
                    let goes_on = matches!(self.tokens[last].kind, Kind::Sign(sign) if !matches!(sign, '(' | '[' | '{' | ')' | ']' | '}'))
                        || matches!(token.kind, Kind::Sign('.' | '?' | '+' | '-') | Kind::Pair('?', '.'));
                    if !goes_on {
                        break;
                    }
                }
            }
            match token.kind {
                Kind::Sign('{') if has_body && self.starts_body(at, word, what) => {
                    let ends_line = self.next(at).is_none_or(|next| self.tokens[next].line > token.line);
                    if open.is_empty() || ends_line {
                        body = Some(at);
                        break;
                    }
                    open.push(at);
                }
                Kind::Sign('(' | '[' | '{') => match self.pairs[at] {
                    Some(pair) => {
                        // The next statement is a block.
                        if self.is(at, '{')
                            && at > index
                            && open.is_empty()
                            && token.indent.is_some()
                            && self.is_ended(last)
                            && self.header_in(first, last).is_none()
                        {
                            break;
                        }
                        last = pair;
                        at = pair + 1;
                        if what == What::Control && self.family.has_parentheses() && self.is(at, '{') {
                            continue;
                        }
                        if what == What::Control
                            && self.family.has_parentheses()
                            && open.is_empty()
                            && self.previous(at) == Some(pair)
                            && self.pairs[pair] == Some(word + 1)
                        {
                            break;
                        }
                        continue;
                    }
                    None => open.push(at),
                },
                Kind::Sign(')' | ']' | '}') => break,
                // The length of an array.
                Kind::Sign(';') if self.family == Family::Rust && open.last().is_some_and(|open| self.is(*open, '[')) => {}
                Kind::Sign(';') if open.is_empty() && !matches!(what, What::Control) || !is_for && self.family != Family::Go => {
                    last = at;
                    break;
                }
                Kind::Sign(',') if open.is_empty() && self.brace_around(at).is_some_and(|brace| self.splits(at, brace, first)) => {
                    last = at;
                    break;
                }
                Kind::Sign(':') | Kind::Pair('-', '>') if what == What::Label => {
                    last = at;
                    break;
                }
                _ => {}
            }
            last = at;
            at += 1;
            if what == What::Bare && self.family.has_parentheses() && !self.is(at, '{') && !self.is(at, '(') {
                break;
            }
        }
        Statement { first, last, what, context, word, open, body }
    }

    pub(super) fn is_ended(&self, last: usize) -> bool {
        matches!(self.tokens[last].kind, Kind::Word | Kind::Number | Kind::Text(_) | Kind::Sign(')' | ']' | '}' | '?'))
    }

    /// Whether the language's statements end with a semicolon, or this file's where they don't have to.
    pub(super) fn has_semicolons(&self) -> bool {
        match self.family {
            Family::Go | Family::Python | Family::Json => false,
            Family::Script => {
                let (mut with, mut without) = (0, 0);
                for index in 0..self.tokens.len() {
                    let next = self.next(index);
                    if next.is_some_and(|next| self.tokens[next].indent.is_none()) || self.tokens[index].kind == Kind::Comment {
                        continue;
                    }
                    let is_bare = !self.is(index, '}') && next.is_none_or(|next| self.breaks(index, next));
                    with += usize::from(self.is(index, ';'));
                    without += usize::from(is_bare && self.is_ended(index));
                }
                // One of them may be what is to be completed.
                without < 2 || with >= without
            }
            _ => true,
        }
    }

    /// Whether what ends a block in Rust is its value: at the end, and not the kind of thing done for its effect.
    pub(super) fn is_value(&self, statement: &Statement) -> bool {
        let Statement { first, last, context, .. } = *statement;
        if self.family != Family::Rust || !matches!(context, Context::Block { returns: true }) {
            return false;
        }
        let is_last = self.next(last).is_none_or(|next| self.is(next, '}'));
        let is_kept = matches!(
            self.word(first),
            "let" | "return" | "break" | "continue" | "use" | "const" | "static" | "type" | "struct" | "mod" | "extern"
        );
        let outer: Vec<_> = self.outer(first, last).collect();
        let assigns =
            outer.iter().any(|index| self.is(*index, '=') || matches!(self.tokens[*index].kind, Kind::Pair('+' | '-' | '*', '=')));
        let is_call = self.is(last, ')') || self.is(last, '?') || !statement.open.is_empty();
        let wraps = self.is_word(first) && matches!(self.word(first), "Ok" | "Err" | "Some" | "Self") && self.is(first + 1, '(');
        is_last && !is_kept && !assigns && (!is_call || wraps)
    }
}
