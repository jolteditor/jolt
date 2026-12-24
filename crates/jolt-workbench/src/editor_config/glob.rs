//! The file name patterns of `.editorconfig` files, after the EditorConfig specification (<https://spec.editorconfig.org>).

use std::ops::RangeInclusive;

use regex::Regex;

/// A section's pattern.
#[derive(Debug)]
pub(super) struct Glob {
    regex: Regex,
    /// What the numbers found by the regular expression's groups have to be in.
    numbers: Vec<RangeInclusive<i64>>,
}

impl Glob {
    pub fn new(pattern: &str) -> Option<Self> {
        let chars: Vec<char> = pattern.chars().collect();
        let mut translation = Translation { chars: &chars, regex: String::from("(?s)^"), numbers: Vec::new() };
        // Without a separator it is for files in any folder below.
        let rest = if translation.has_separator() { &chars[usize::from(chars.first() == Some(&'/'))..] } else { &chars };
        if !translation.has_separator() {
            translation.regex.push_str("(?:.*/)?");
        }
        translation.chars = rest;
        translation.add(0..rest.len(), false);
        translation.regex.push('$');
        Some(Self { regex: Regex::new(&translation.regex).ok()?, numbers: translation.numbers })
    }

    /// Whether it is for the file at `path`, which is relative to the folder of the pattern's file and has slashes.
    pub fn matches(&self, path: &str) -> bool {
        self.regex.captures(path).is_some_and(|found| {
            self.numbers.iter().enumerate().all(|(index, range)| {
                // A group in another branch of braces found nothing.
                found.get(index + 1).is_none_or(|number| number.as_str().parse().is_ok_and(|number| range.contains(&number)))
            })
        })
    }
}

struct Translation<'a> {
    chars: &'a [char],
    regex: String,
    numbers: Vec<RangeInclusive<i64>>,
}

impl Translation<'_> {
    fn has_separator(&self) -> bool {
        let mut at = 0;
        while at < self.chars.len() {
            match self.chars[at] {
                '/' => return true,
                '\\' => at += 1,
                '[' => at = self.closing_bracket(at, self.chars.len()).unwrap_or(at),
                _ => {}
            }
            at += 1;
        }
        false
    }

    /// The end of the characters to choose from that start at `open`; one of them can't be a separator.
    fn closing_bracket(&self, open: usize, end: usize) -> Option<usize> {
        let first = open + 1 + usize::from(self.chars.get(open + 1) == Some(&'!'));
        let mut at = first;
        while at < end {
            match self.chars[at] {
                '/' => return None,
                '\\' => at += 1,
                ']' if at > first => return Some(at),
                _ => {}
            }
            at += 1;
        }
        None
    }

    /// The end of the braces that open at `open`, and where the commas between their parts are.
    fn closing_brace(&self, open: usize, end: usize) -> Option<(usize, Vec<usize>)> {
        let (mut depth, mut commas, mut at) = (0, Vec::new(), open + 1);
        while at < end {
            match self.chars[at] {
                '\\' => at += 1,
                '[' => at = self.closing_bracket(at, end).unwrap_or(at),
                '{' => depth += 1,
                '}' if depth == 0 => return Some((at, commas)),
                '}' => depth -= 1,
                ',' if depth == 0 => commas.push(at),
                _ => {}
            }
            at += 1;
        }
        None
    }

    fn literal(&mut self, ch: char) {
        self.regex.push_str(&regex::escape(ch.encode_utf8(&mut [0; 4])));
    }

    fn add(&mut self, range: std::ops::Range<usize>, in_braces: bool) {
        let (mut at, end) = (range.start, range.end);
        while at < end {
            match self.chars[at] {
                '\\' if at + 1 < end => {
                    at += 1;
                    self.literal(self.chars[at]);
                }
                '?' => self.regex.push_str("[^/]"),
                // Between two separators there may be no folder at all.
                '/' if !in_braces && self.chars[at..end].starts_with(&['/', '*', '*', '/']) => {
                    self.regex.push_str("(?:/|/.*/)");
                    at += 3;
                }
                '*' if self.chars[at..end].starts_with(&['*', '*']) => {
                    self.regex.push_str(".*");
                    at += 1;
                }
                '*' => self.regex.push_str("[^/]*"),
                '[' => match self.closing_bracket(at, end) {
                    Some(close) => {
                        self.choice(at + 1..close);
                        at = close;
                    }
                    None => self.literal('['),
                },
                '{' => match self.closing_brace(at, end) {
                    Some((close, commas)) if !commas.is_empty() => {
                        self.regex.push_str("(?:");
                        let mut start = at + 1;
                        for comma in commas.into_iter().chain([close]) {
                            if start > at + 1 {
                                self.regex.push('|');
                            }
                            self.add(start..comma, true);
                            start = comma + 1;
                        }
                        self.regex.push(')');
                        at = close;
                    }
                    Some((close, _)) => {
                        let inner: String = self.chars[at + 1..close].iter().collect();
                        let numbers = inner.split_once("..").and_then(|(a, b)| Some((a.parse::<i64>().ok()?, b.parse::<i64>().ok()?)));
                        if let Some((a, b)) = numbers {
                            // Numbers with zeros before them aren't such numbers.
                            self.regex.push_str(r"([+-]?(?:0|[1-9]\d*))");
                            self.numbers.push(a.min(b)..=a.max(b));
                        } else {
                            // The braces of a single part are part of the name.
                            self.literal('{');
                            self.add(at + 1..close, true);
                            self.literal('}');
                        }
                        at = close;
                    }
                    None => self.literal('{'),
                },
                ch => self.literal(ch),
            }
            at += 1;
        }
    }

    /// One of the characters `range`, or none of them after an exclamation mark.
    fn choice(&mut self, range: std::ops::Range<usize>) {
        let (mut at, end) = (range.start, range.end);
        self.regex.push('[');
        if self.chars[at] == '!' {
            self.regex.push_str("^/");
            at += 1;
        }
        let first = at;
        while at < end {
            match self.chars[at] {
                '\\' if at + 1 < end => {
                    at += 1;
                    self.literal(self.chars[at]);
                }
                // A range, unless it is at either end.
                '-' if at > first && at + 1 < end => self.regex.push('-'),
                // Signs that mean something only here.
                ch @ ('&' | '~' | '-' | '^' | '[' | ']') => {
                    self.regex.push('\\');
                    self.regex.push(ch);
                }
                ch => self.literal(ch),
            }
            at += 1;
        }
        self.regex.push(']');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn check(pattern: &str, yes: &[&str], no: &[&str]) {
        let glob = Glob::new(pattern).unwrap();
        for path in yes {
            assert!(glob.matches(path), "{pattern} is for {path}: {}", glob.regex);
        }
        for path in no {
            assert!(!glob.matches(path), "{pattern} isn't for {path}: {}", glob.regex);
        }
    }

    #[test]
    fn stars_and_question_marks() {
        check("*", &["a", "a/b.c", ".x"], &[]);
        check("*.rs", &["a.rs", "x/y/a.rs", ".rs"], &["a.rsx", "a.rs/b"]);
        check("a*e.c", &["ae.c", "abcde.c", "x/ae.c"], &["a/e.c"]);
        check("Bar/*", &["Bar/foo.txt"], &["Bar/x/foo.txt", "x/Bar/foo.txt"]);
        check("/a.c", &["a.c"], &["x/a.c"]);
        check("som?.c", &["some.c", "x/some.c"], &["som.c", "something.c", "som/.c"]);
        check("a**z.c", &["a/z.c", "amnz.c", "a/b/z.c"], &["x/a.c"]);
        check("b/**z.c", &["b/z.c", "b/mnz.c", "b/mn/z.c"], &["bz.c"]);
        check("c/**/z.c", &["c/z.c", "c/mn/z.c", "c/m/n/z.c"], &["cz.c", "c/mnz.c"]);
        check("**/x", &["a/x", "a/b/x"], &["a/y"]);
    }

    #[test]
    fn brackets() {
        check("[ab].a", &["a.a", "b.a"], &["ab.a", "c.a"]);
        check("[!ab].b", &["c.b"], &["a.b", "b.b", "cd.b"]);
        check("[!a].b", &["c.b", "x/c.b"], &["a.b"]);
        check("[d-g].c", &["e.c"], &["h.c", "-.c"]);
        check("[!d-g].d", &["h.d"], &["e.d"]);
        check("[abd-g].e", &["e.e", "a.e"], &["c.e"]);
        check("[-ab].f", &["-.f", "b.f"], &["c.f"]);
        check(r"[\]ab].g", &["].g", "a.g"], &["c.g"]);
        check("[]ab].g", &["].g", "a.g"], &["c.g"]);
        check("[!]ab].g", &["c.g"], &["].g", "a.g"]);
        // One that isn't closed, or has a separator, is a name.
        check("ab[e/]cd.i", &["ab[e/]cd.i"], &["abecd.i", "ab/cd.i"]);
        check("ab[/c", &["ab[/c"], &["abc"]);
        check("[ab", &["[ab"], &["a"]);
        check("[^&&a].h", &["^.h", "&.h", "a.h"], &["b.h"]);
    }

    #[test]
    fn braces() {
        check("*.{py,js,html}", &["test.py", "x/test.html"], &["test.pyc"]);
        check("{single}.b", &["{single}.b"], &["single.b", ".b"]);
        check("{}.c", &["{}.c"], &["x.c"]);
        check("a{b,c,}.d", &["ab.d", "ac.d", "a.d"], &["a,.d"]);
        check("a{,b,,c,}.e", &["a.e", "ab.e", "ac.e"], &["ad.e"]);
        check("{.f", &["{.f"], &[".f"]);
        check("{word,{also},this}.g", &["word.g", "{also}.g", "this.g"], &["also.g", "{also.g"]);
        check("{{a,b},c}.k", &["a.k", "b.k", "c.k"], &["{a.k"]);
        check(r"{},b}.h", &["{},b}.h"], &["{}.h", "b.h"]);
        check(r"{\,,a}.i", &[",.i", "a.i"], &["b.i"]);
        check("{package.json,.travis.yml}", &["package.json", "x/.travis.yml"], &["packageXjson"]);
        check("{*.x,b/**}", &["a.x", "b/c/d"], &["c/a.x"]);
        check("{a,[}]}.m", &["a.m", "}.m"], &["[.m"]);
    }

    #[test]
    fn numbers() {
        check("{3..120}", &["3", "15", "60", "120", "x/7"], &["1", "121", "5a", "060", "3..120"]);
        check("a{-3..3}.x", &["a-2.x", "a0.x", "a+2.x"], &["a4.x", "a-4.x", "a.x"]);
        check("{7..1}", &["2"], &["8"]);
        check("{aardvark..antelope}", &["{aardvark..antelope}"], &["aardvark", "ab"]);
        check("{a,x{1..3}}", &["a", "x2"], &["x4", "x"]);
    }
}
