// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/ide/analysisignore/AnalysisIgnoreDefaults.kt
// - platform/lang-impl/src/com/intellij/ide/analysisignore/AnalysisIgnoreDefaultsSettings.kt
// - platform/lang-impl/src/com/intellij/ide/analysisignore/AnalysisIgnorePattern.kt (patternSource, validate)

//! The lines that exclude folders and files from search in a project without an `.analysisignore`
//! file: built-in ones, or the user's from the Default Exclusions page.

use std::collections::BTreeSet;
use std::sync::{Arc, LazyLock, PoisonError, RwLock};

use gpui::{App, Global};
use serde_json::{Value, json};

/// `AnalysisIgnoreDefaults.BUILT_IN_LINES`: names excluded anywhere, then those only right under
/// the project's folder.
const DEFAULT_LINES: [&str; 25] = [
    ".ccache",
    ".git",
    ".hg",
    ".jj",
    ".mypy_cache",
    ".next",
    ".parcel-cache",
    ".pnpm-store",
    ".pytest_cache",
    ".ruff_cache",
    ".svn",
    ".tox",
    ".venv",
    ".yarn",
    "CVS",
    "__pycache__",
    "node_modules",
    "/.cache/",
    "/.gradle/",
    "/bin/",
    "/dist/",
    "/obj/",
    "/out/",
    "/target/",
    "/venv/",
];

fn built_in() -> Vec<String> {
    DEFAULT_LINES.map(str::to_owned).to_vec()
}

/// `AnalysisIgnoreDefaultsSettings.currentLines`, read by searches on other threads.
static LINES: LazyLock<RwLock<Arc<Vec<String>>>> = LazyLock::new(|| RwLock::new(Arc::new(built_in())));

/// Set when the lines change (`AnalysisIgnoreDefaultsListener`): what is excluded is worked out again.
#[derive(Default)]
pub struct DefaultExclusions;

impl Global for DefaultExclusions {}

/// The default lines in effect.
pub fn lines() -> Arc<Vec<String>> {
    LINES.read().unwrap_or_else(PoisonError::into_inner).clone()
}

fn is_built_in(lines: &[String]) -> bool {
    lines.iter().map(String::as_str).collect::<BTreeSet<_>>() == BTreeSet::from(DEFAULT_LINES)
}

/// `setLines`: the supported ones of `lines`. The built-in lines in any order are no change of the
/// user's, as the settings page sorts them.
pub fn set_lines(lines: Vec<String>, cx: &mut App) {
    let mut lines: Vec<String> = lines.into_iter().filter(|line| is_supported_line(line)).collect();
    if is_built_in(&lines) {
        lines = built_in();
    }
    if *self::lines() != lines {
        *LINES.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(lines);
        cx.set_global(DefaultExclusions);
    }
}

/// The lines saved, the user's only (`LinesState.customized`): an empty list is the user's too.
pub(crate) fn to_json() -> Option<Value> {
    let lines = lines();
    (!is_built_in(&lines)).then(|| json!(*lines))
}

pub(crate) fn load(saved: Option<&Value>, cx: &mut App) {
    if let Some(Value::Array(lines)) = saved {
        set_lines(lines.iter().filter_map(Value::as_str).map(str::to_owned).collect(), cx);
    }
}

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

/// `isSupportedLine`: whether the line is a pattern the format supports, with nothing to trim.
pub fn is_supported_line(line: &str) -> bool {
    pattern_source(line) == Some(line) && is_supported(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_default_line_is_a_supported_pattern_and_nothing_else() {
        assert!(DEFAULT_LINES.iter().all(|line| is_supported_line(line)));
        assert!(["build", "/a/**/b/", "*.log"].iter().all(|line| is_supported_line(line)));
        assert!(!["", " ", "# a", "build ", "!build", "[ab]", "a\\b", "a**b", "/"].iter().any(|line| is_supported_line(line)));
    }

    #[test]
    fn the_built_in_lines_in_another_order_are_not_customized() {
        let mut lines = built_in();
        lines.reverse();
        assert!(is_built_in(&lines));
        lines.pop();
        assert!(!is_built_in(&lines) && !is_built_in(&[]));
    }
}
