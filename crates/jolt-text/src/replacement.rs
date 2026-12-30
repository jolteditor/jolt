// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/find/impl/RegExReplacementBuilder.java.

//! What a regular expression's match is replaced by.

/// A stretch of the replacement whose case is changed; without an end while it is open.
struct CaseConversionRegion {
    start: usize,
    end: Option<usize>,
    upper: bool,
}

/// `RegExReplacementBuilder`, over UTF-16 units as Java's strings are.
struct Builder<'a> {
    regex: &'a regex::Regex,
    /// None while only validating: what is wrong with a template doesn't depend on the match.
    captures: Option<&'a regex::Captures<'a>>,
    template: Vec<u16>,
    cursor: usize,
    replacement: Vec<u16>,
    regions: Vec<CaseConversionRegion>,
}

/// `RegExReplacementBuilder.createReplacement`: `template` with its groups (`$1`, `${name}`),
/// special characters (`\n`, `\t`, `\xNNNN`) and case conversions (`\l`, `\u`, `\L`, `\U`, `\E`);
/// an error for a malformed one.
pub(crate) fn create_replacement(regex: &regex::Regex, captures: &regex::Captures, template: &str) -> Result<String, String> {
    build(regex, Some(captures), template)
}

/// `RegExReplacementBuilder.validate`: the error a template has with any match.
pub(crate) fn validate(regex: &regex::Regex, template: &str) -> Result<(), String> {
    build(regex, None, template).map(|_| ())
}

fn build(regex: &regex::Regex, captures: Option<&regex::Captures>, template: &str) -> Result<String, String> {
    Builder { regex, captures, template: template.encode_utf16().collect(), cursor: 0, replacement: Vec::new(), regions: Vec::new() }
        .create()
        // `FindManagerBase.createMalformedReplacementException`.
        .map_err(|message| format!("Malformed replacement string: {message}"))
}

impl Builder<'_> {
    fn next(&mut self) -> Option<char> {
        let unit = *self.template.get(self.cursor)?;
        self.cursor += 1;
        // A surrogate is none of the characters looked for.
        Some(char::from_u32(unit as u32).unwrap_or('\u{FFFD}'))
    }

    fn create(mut self) -> Result<String, String> {
        while let Some(&unit) = self.template.get(self.cursor) {
            self.cursor += 1;
            match unit {
                0x5C => self.escaped_char()?,
                0x24 => self.group_value()?,
                _ => self.replacement.push(unit),
            }
        }
        Ok(self.result())
    }

    fn escaped_char(&mut self) -> Result<(), String> {
        let at = self.cursor;
        match self.next().ok_or("character to be escaped is missing")? {
            'n' => self.replacement.push(0x0A),
            'r' => self.replacement.push(0x0D),
            'b' => self.replacement.push(0x08),
            't' => self.replacement.push(0x09),
            'f' => self.replacement.push(0x0C),
            'x' => {
                let digits = self.template.get(self.cursor..self.cursor + 4).map(String::from_utf16_lossy);
                if let Some(code) = digits.and_then(|digits| u16::from_str_radix(&digits, 16).ok()) {
                    self.cursor += 4;
                    self.replacement.push(code);
                }
            }
            'l' => self.convert_character(false),
            'u' => self.convert_character(true),
            'L' => self.convert_region(false),
            'U' => self.convert_region(true),
            'E' => self.reset_conversion(),
            _ => self.replacement.push(self.template[at]),
        }
        Ok(())
    }

    fn group_value(&mut self) -> Result<(), String> {
        let next = self.next().ok_or("Illegal group reference: group index is missing")?;
        let group = if next == '{' {
            let start = self.cursor;
            while self.template.get(self.cursor).is_some_and(|&unit| u8::try_from(unit).is_ok_and(|byte| byte.is_ascii_alphanumeric())) {
                self.cursor += 1;
            }
            let name = String::from_utf16_lossy(&self.template[start..self.cursor]);
            if name.is_empty() {
                return Err("named capturing group has 0 length name".into());
            }
            if self.next() != Some('}') {
                return Err("named capturing group is missing trailing '}'".into());
            }
            if name.starts_with(|c: char| c.is_ascii_digit()) {
                return Err(format!("capturing group name {{{name}}} starts with digit character"));
            }
            if !self.regex.capture_names().flatten().any(|group| group == name) {
                return Err(format!("No group with name <{name}>"));
            }
            self.captures.and_then(|captures| captures.name(&name))
        } else {
            // The first number is always a group; the largest group there is goes on with it.
            let mut number = next.to_digit(10).ok_or("Illegal group reference")? as usize;
            let count = self.regex.captures_len() - 1;
            while let Some(&unit) = self.template.get(self.cursor) {
                let Some(digit) = char::from_u32(unit as u32).and_then(|c| c.to_digit(10)) else { break };
                let longer = number * 10 + digit as usize;
                if count < longer {
                    break;
                }
                number = longer;
                self.cursor += 1;
            }
            if number > count {
                return Err(format!("No group {number}"));
            }
            self.captures.and_then(|captures| captures.get(number))
        };
        if let Some(group) = group {
            self.replacement.extend(group.as_str().encode_utf16());
        }
        Ok(())
    }

    fn result(mut self) -> String {
        let length = self.replacement.len();
        if let Some(last) = self.regions.last_mut() {
            last.end = Some(last.end.unwrap_or(length).min(length));
        }
        let mut result = String::new();
        let mut current = 0;
        for region in &self.regions {
            let end = region.end.unwrap_or(length);
            result.push_str(&String::from_utf16_lossy(&self.replacement[current..region.start]));
            let text = String::from_utf16_lossy(&self.replacement[region.start..end]);
            result.push_str(&if region.upper { text.to_uppercase() } else { text.to_lowercase() });
            current = end;
        }
        result.push_str(&String::from_utf16_lossy(&self.replacement[current..]));
        result
    }

    fn convert_character(&mut self, upper: bool) {
        let start = self.replacement.len();
        if self.regions.last().is_none_or(|last| last.end.is_some_and(|end| end <= start)) {
            self.regions.push(CaseConversionRegion { start, end: Some(start + 1), upper });
        }
    }

    fn convert_region(&mut self, upper: bool) {
        let start = self.replacement.len();
        if let Some(last) = self.regions.last_mut() {
            if last.start == start {
                (last.end, last.upper) = (None, upper);
                return;
            }
            if last.end.is_none() {
                if last.upper == upper {
                    return;
                }
                last.end = Some(start);
            }
        }
        self.regions.push(CaseConversionRegion { start, end: None, upper });
    }

    fn reset_conversion(&mut self) {
        let end = self.replacement.len();
        if let Some(last) = self.regions.last_mut() {
            if last.start >= end {
                self.regions.pop();
            } else if last.end.is_none() {
                last.end = Some(end);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn replace(pattern: &str, text: &str, template: &str) -> Result<String, String> {
        let regex = regex::Regex::new(pattern).unwrap();
        create_replacement(&regex, &regex.captures(text).unwrap(), template)
    }

    #[test]
    fn groups() {
        assert_eq!(replace("(l)et", "let", "$1ong").unwrap(), "long");
        assert_eq!(replace("(?<first>l)(e)t", "let", "${first}-$2-$0").unwrap(), "l-e-let");
        // Two digits only when there are as many groups.
        assert_eq!(replace("(l)et", "let", "$10").unwrap(), "l0");
        // A group that took no part is empty.
        assert_eq!(replace("(x)?let", "let", "[$1]").unwrap(), "[]");
    }

    #[test]
    fn special_characters() {
        assert_eq!(replace("a", "a", r"\n\t\\\$1\x0041\q").unwrap(), "\n\t\\$1Aq");
    }

    #[test]
    fn case_conversions() {
        assert_eq!(replace("(foo)(BAR)", "fooBAR", r"\u$1\l$2").unwrap(), "FoobAR");
        assert_eq!(replace("(foo)(BAR)", "fooBAR", r"\U$1\E-\L$2\E!").unwrap(), "FOO-bar!");
        assert_eq!(replace("(foo)", "foo", r"\U$1").unwrap(), "FOO");
        assert_eq!(replace("(foo)", "foo", r"$1\U").unwrap(), "foo");
    }

    #[test]
    fn malformed() {
        for (template, message) in [
            ("$", "Illegal group reference: group index is missing"),
            ("$x", "Illegal group reference"),
            ("$9", "No group 9"),
            ("x\\", "character to be escaped is missing"),
            ("${}", "named capturing group has 0 length name"),
            ("${a", "named capturing group is missing trailing '}'"),
            ("${1a}", "capturing group name {1a} starts with digit character"),
            ("${ab}", "No group with name <ab>"),
        ] {
            let error = format!("Malformed replacement string: {message}");
            assert_eq!(replace("(l)et", "let", template).unwrap_err(), error);
            assert_eq!(validate(&regex::Regex::new("(l)et").unwrap(), template), Err(error));
        }
    }
}
