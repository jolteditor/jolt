// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/lang-impl/src/com/intellij/ide/analysisignore/AnalysisIgnorePattern.kt (patternSource, validate) and
// platform/lang-impl/src/com/intellij/ide/analysisignore/AnalysisIgnoreService.kt (appendLine).

//! What the lines of `.analysisignore` files can be.

pub const FILE_NAME: &str = ".analysisignore";

/// `patternSource`: the pattern a line holds, none for a blank line or a comment.
pub fn pattern_source(line: &str) -> Option<&str> {
    let source = line.trim_end_matches(' ');
    (!source.is_empty() && !source.starts_with('#')).then_some(source)
}

/// `validate`: no negations, classes, escapes, or asterisks other than `*` and a `**` that fills a
/// component, and more than separators.
pub fn is_supported(source: &str) -> bool {
    let stars = |component: &str| component == "**" || !component.contains("**");
    let body = source.strip_suffix('/').unwrap_or(source);
    let body = body.strip_prefix('/').unwrap_or(body);
    !source.starts_with('!') && !source.contains(['[', '\\']) && source.split('/').all(stars) && !body.is_empty()
}

/// `appendLine`: a file's text with a line added, and whether `defaults` went in before it, as they do in a new file. `text` is the
/// text so far, none for a new file.
pub fn appended(text: Option<&str>, line: &str, defaults: &[String]) -> (String, bool) {
    let defaults = if text.is_none() { defaults } else { &[] };
    let mut text = text.unwrap_or_default().to_owned();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    for line in defaults.iter().map(String::as_str).filter(|default| *default != line).chain([line]) {
        text.push_str(line);
        text.push('\n');
    }
    (text, !defaults.is_empty())
}

/// `lineIndexOf`: the byte offset of the line whose pattern is `source`.
pub fn line_offset(text: &str, source: &str) -> Option<usize> {
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        if pattern_source(line.trim_end_matches(['\n', '\r'])) == Some(source) {
            return Some(offset);
        }
        offset += line.len();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_added_and_found() {
        let defaults = ["/venv/".to_owned(), "/sub/".to_owned()];
        assert_eq!(appended(None, "/sub/", &defaults), ("/venv/\n/sub/\n".into(), true));
        assert_eq!(appended(Some("x"), "/sub/", &defaults), ("x\n/sub/\n".into(), false));
        assert_eq!(line_offset("a\n/sub/ \n", "/sub/"), Some(2));
    }
}
