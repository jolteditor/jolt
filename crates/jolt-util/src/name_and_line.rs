// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/lang-impl/src/com/intellij/ide/util/gotoByName/ChooseByNamePopup.java
// (getTransformedPattern, getLineOrColumn).

//! The line and the column that may follow a file's name where files are searched.

use std::sync::LazyLock;

/// `patternToDetectLinesAndColumns`: a name, a separator, then a line and a column.
static LINES_AND_COLUMNS: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"^(.+?)(?::|@|,| |#|#L|\?l=| on line | at line |:line |:?\(|:?\[)(\d+)?(?:\W(\d+)?)?[)\]]?$")
        .expect("a valid expression")
});

/// `getTransformedPattern`: the pattern without the line and column after the name.
pub fn transformed(pattern: &str) -> &str {
    LINES_AND_COLUMNS.captures(pattern).and_then(|found| found.get(1)).map_or(pattern, |name| name.as_str())
}

/// `getLinePosition` and `getColumnPosition`: the line and column after the name, from 0.
pub fn line_and_column(pattern: &str) -> Option<(usize, usize)> {
    let found = LINES_AND_COLUMNS.captures(pattern.trim())?;
    let number = |group| found.get(group).and_then(|number| number.as_str().parse::<usize>().ok()).map(|number| number.saturating_sub(1));
    Some((number(2)?, number(3).unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_line_and_the_column() {
        assert_eq!(line_and_column("long.rs:12"), Some((11, 0)));
        assert_eq!(line_and_column("long.rs:12:3"), Some((11, 2)));
        assert_eq!(line_and_column("long.rs"), None);
        assert_eq!(transformed("long.rs:12"), "long.rs");
    }
}
