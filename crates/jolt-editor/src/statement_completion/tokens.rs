//! The words and signs of code that isn't finished: a syntax tree of it guesses, and guesses differently with each character.

use std::ops::Range;

/// The languages whose statements can be completed, by what they have in common.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Family {
    Rust,
    Go,
    C,
    Java,
    Sharp,
    Script,
    Php,
    Python,
    Json,
}

impl Family {
    pub fn of(language: &str) -> Option<Self> {
        Some(match language {
            "rust" => Self::Rust,
            "go" => Self::Go,
            "c" | "cpp" => Self::C,
            "java" => Self::Java,
            "c_sharp" => Self::Sharp,
            "javascript" | "typescript" | "tsx" => Self::Script,
            "php" => Self::Php,
            "python" => Self::Python,
            "json" => Self::Json,
            _ => return None,
        })
    }

    /// Whether what `if` and the like check is in parentheses.
    pub fn has_parentheses(self) -> bool {
        !matches!(self, Self::Rust | Self::Go | Self::Python)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Word,
    Number,
    /// A string or character, with what is missing at its end.
    Text(Option<&'static str>),
    Comment,
    Sign(char),
    /// Two signs that mean one thing, such as `=>`.
    Pair(char, char),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Token {
    pub range: Range<usize>,
    pub kind: Kind,
    pub line: usize,
    /// A word's text.
    pub word: String,
    /// Whether it is the first of its line, and the blanks before it then.
    pub indent: Option<usize>,
}

/// Splits `text`, whose first character has the offset `base`.
pub(super) fn tokens(text: &[char], base: usize, first_line: usize, family: Family) -> Vec<Token> {
    let at = |index: usize| text.get(index).copied();
    let starts = |index: usize, sign: &str| sign.chars().enumerate().all(|(i, c)| at(index + i) == Some(c));
    let mut found = Vec::new();
    let (mut i, mut line, mut line_start, mut is_first) = (0, first_line, 0, true);
    while let Some(c) = at(i) {
        if c == '\n' {
            (line, line_start, is_first) = (line + 1, i + 1, true);
        }
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        let from = i;
        let line_end = (i..text.len()).find(|i| text[*i] == '\n').unwrap_or(text.len());
        // Up to `end`, which has to come before `limit`.
        let until = |start: usize, end: &str, limit: usize, escapes: bool| {
            let mut i = start;
            while i < limit {
                if escapes && text[i] == '\\' {
                    i += 2;
                } else if starts(i, end) {
                    return Ok(i + end.chars().count());
                } else {
                    i += 1;
                }
            }
            Err(limit)
        };
        let hash_comments = matches!(family, Family::Python) || family == Family::Php && at(i + 1) != Some('[');
        let kind = if starts(i, "//") && family != Family::Python || c == '#' && hash_comments {
            i = line_end;
            Kind::Comment
        } else if starts(i, "/*") && family != Family::Python {
            i = until(i + 2, "*/", text.len(), false).unwrap_or_else(|end| end);
            Kind::Comment
        } else if let Some((prefix, end, whole, escapes)) = text_start(&text[i..], family) {
            let limit = if whole { text.len() } else { line_end };
            match until(i + prefix, end, limit, escapes) {
                Ok(end) => {
                    i = end;
                    Kind::Text(None)
                }
                Err(limit) => {
                    // The text ends with the line, wherever it was to end.
                    i = if whole && from + prefix < line_end { line_end } else { limit.max(from + prefix) };
                    while i > from + prefix && text[i - 1].is_whitespace() {
                        i -= 1;
                    }
                    Kind::Text(Some(end))
                }
            }
        } else if c.is_alphanumeric() || matches!(c, '_' | '$') || c == '\'' {
            let is_number = c.is_ascii_digit();
            i += 1;
            while let Some(next) = at(i)
                && (next.is_alphanumeric()
                    || matches!(next, '_' | '$')
                    || is_number && next == '.' && at(i + 1).is_some_and(|next| next.is_ascii_digit()))
            {
                i += 1;
            }
            if is_number { Kind::Number } else { Kind::Word }
        } else {
            const PAIRS: [&str; 17] =
                ["=>", "->", "::", "++", "--", "&&", "||", "==", "!=", "<=", ">=", "..", ":=", "+=", "-=", "*=", "?."];
            match PAIRS.iter().find(|pair| starts(i, pair)) {
                Some(_) => {
                    i += 2;
                    Kind::Pair(c, text[i - 1])
                }
                None => {
                    i += 1;
                    Kind::Sign(c)
                }
            }
        };
        let i_end = i.min(text.len());
        i = i_end;
        let word = if kind == Kind::Word { text[from..i_end].iter().collect() } else { String::new() };
        found.push(Token { range: base + from..base + i_end, kind, line, word, indent: is_first.then_some(from - line_start) });
        is_first = false;
        for (at, _) in text[from..i_end].iter().enumerate().filter(|(_, c)| **c == '\n') {
            (line, line_start) = (line + 1, from + at + 1);
        }
    }
    found
}

/// The length of a text's start, its end, whether it goes on over lines, and whether a backslash escapes in it.
fn text_start(text: &[char], family: Family) -> Option<(usize, &'static str, bool, bool)> {
    let starts = |index: usize, sign: &str| sign.chars().enumerate().all(|(i, c)| text.get(index + i) == Some(&c));
    // Letters such as `r`, `b` and `f`.
    let letters = match family {
        Family::Rust | Family::Python | Family::C => {
            text.iter().take(3).take_while(|c| matches!(c, 'r' | 'b' | 'f' | 'u' | 'R' | 'B' | 'F' | 'c' | 'L')).count()
        }
        Family::Sharp => text.iter().take_while(|c| matches!(c, '$' | '@')).count(),
        _ => 0,
    };
    let raw = text[..letters].iter().any(|c| matches!(c, 'r' | 'R' | '@'));
    if family == Family::Rust && raw {
        const ENDS: [&str; 4] = ["\"", "\"#", "\"##", "\"###"];
        let signs = text[letters..].iter().take_while(|c| **c == '#').count();
        return (text.get(letters + signs) == Some(&'"')).then(|| (letters + signs + 1, ENDS[signs.min(3)], true, false));
    }
    let long = match family {
        Family::Java => &["\"\"\""][..],
        Family::Python => &["\"\"\"", "'''"][..],
        _ => &[],
    };
    if let Some(quotes) = long.iter().find(|quotes| starts(letters, quotes)) {
        return Some((letters + 3, quotes, true, true));
    }
    match text.get(letters)? {
        '"' => Some((letters + 1, "\"", family == Family::Rust, !raw)),
        // A lifetime is a word.
        '\'' if family == Family::Rust => {
            let is_character = text.get(letters + 1) == Some(&'\\') || text.get(letters + 2) == Some(&'\'');
            is_character.then_some((letters + 1, "'", false, true))
        }
        '\'' => Some((letters + 1, "'", false, !raw)),
        '`' if family == Family::Go => Some((1, "`", true, false)),
        '`' if family == Family::Script => Some((1, "`", true, true)),
        _ => None,
    }
}

/// The index of the bracket that belongs to each one. A closing brace ends the parentheses left open in its block, and
/// the blocks left open that are indented more than it.
pub(super) fn pairs(tokens: &[Token]) -> Vec<Option<usize>> {
    let balance: isize = tokens
        .iter()
        .map(|token| match token.kind {
            Kind::Sign('{') => 1,
            Kind::Sign('}') => -1,
            _ => 0,
        })
        .sum();
    let indent = |index: usize| tokens[..=index].iter().rev().find_map(|token| token.indent).unwrap_or(0);
    let mut found = vec![None; tokens.len()];
    let mut open: Vec<usize> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let opener = match token.kind {
            Kind::Sign('(' | '[' | '{') => {
                open.push(index);
                continue;
            }
            Kind::Sign(')') => '(',
            Kind::Sign(']') => '[',
            Kind::Sign('}') => '{',
            _ => continue,
        };
        let is_opener = |at: &usize| tokens[*at].kind == Kind::Sign(opener);
        let place = if opener == '{' {
            let own = token.indent.filter(|_| balance > 0);
            open.iter().rposition(|at| is_opener(at) && own.is_none_or(|own| indent(*at) <= own))
        } else {
            let block = open.iter().rposition(|at| tokens[*at].kind == Kind::Sign('{')).map_or(0, |at| at + 1);
            // One that starts its line ends what is indented as much, whatever is left open in between.
            let own = token.indent.filter(|own| open[block..].iter().any(|at| is_opener(at) && indent(*at) == *own));
            open[block..].iter().rposition(|at| is_opener(at) && own.is_none_or(|own| indent(*at) <= own)).map(|at| block + at)
        };
        if let Some(place) = place {
            (found[open[place]], found[index]) = (Some(index), Some(open[place]));
            open.truncate(place);
        }
    }
    found
}
