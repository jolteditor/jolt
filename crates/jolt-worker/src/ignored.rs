// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/fileTypes/impl/FileTypeManagerImpl.java.

//! Files and folders that aren't shown.

/// File names IntelliJ hides by default (`FileTypeManagerImpl.DEFAULT_IGNORED`).
const IGNORED: &[&str] = &[
    "*.pyc",
    "*.pyo",
    "*.rbc",
    "*.yarb",
    "*~",
    ".DS_Store",
    ".git",
    ".hg",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    ".svn",
    "CVS",
    "__pycache__",
    "_svn",
    "vssver.scc",
    "vssver2.scc",
];

pub fn is_ignored(name: &str) -> bool {
    IGNORED.iter().any(|pattern| match pattern.strip_prefix('*') {
        Some(suffix) => name.ends_with(suffix),
        None => name == *pattern,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_default_patterns() {
        assert!(is_ignored(".git"));
        assert!(is_ignored("module.pyc"));
        assert!(is_ignored("notes~"));
        assert!(!is_ignored(".gitignore"));
    }
}
