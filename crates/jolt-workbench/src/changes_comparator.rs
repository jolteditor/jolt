// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/ui/ChangesComparator.java
// - platform/vcs-impl/shared/src/com/intellij/openapi/vcs/changes/HierarchicalFilePathComparator.java

//! The order of files in the changes trees (`ChangesBrowserNode.compareFilePaths`, which change,
//! file path and directory nodes all sort by): by name, then folders before files along the path.

use std::cmp::Ordering;
use std::path::Path;

use jolt_ui::strings::{common_prefix_length, file_name_compare};

const SLASH: u16 = b'/' as u16;

/// `ChangesComparator.comparePaths`: `flattened` (as the trees' nodes compare) compares the
/// names first, then the paths as `HierarchicalFilePathComparator.NATURAL` does.
pub(crate) fn compare_paths(path1: &Path, is_directory1: bool, path2: &Path, is_directory2: bool, flattened: bool) -> Ordering {
    let (path1, path2) = (system_independent(path1), system_independent(path2));
    if flattened {
        let name = |path: &str| path.rsplit('/').next().unwrap_or("").to_owned();
        let delta = file_name_compare(&name(&path1), &name(&path2));
        if delta != Ordering::Equal {
            return delta;
        }
    }
    hierarchical_compare(&path1, is_directory1, &path2, is_directory2)
}

/// `HierarchicalFilePathComparator.NATURAL`: at the first path component that differs, a folder
/// sorts before a file, then the names compare as file names do.
fn hierarchical_compare(path1: &str, is_directory1: bool, path2: &str, is_directory2: bool) -> Ordering {
    let s1: Vec<u16> = path1.encode_utf16().collect();
    let s2: Vec<u16> = path2.encode_utf16().collect();
    let directory_first = |is_directory: bool| if is_directory { Ordering::Less } else { Ordering::Greater };
    let common = common_prefix_length(&s1, &s2, true);
    if common == s1.len() && common == s2.len() {
        if is_directory1 != is_directory2 {
            return directory_first(is_directory1);
        }
        Ordering::Equal
    } else if common == s1.len() && s2[common] == SLASH {
        // The first is the second's folder (or a file named as it).
        directory_first(is_directory1)
    } else if common == s2.len() && s1[common] == SLASH {
        directory_first(is_directory2).reverse()
    } else {
        let start = s1[..common].iter().rposition(|&ch| ch == SLASH).map_or(0, |slash| slash + 1);
        let end1 = s1[start..].iter().position(|&ch| ch == SLASH).map(|offset| start + offset);
        let end2 = s2[start..].iter().position(|&ch| ch == SLASH).map(|offset| start + offset);
        let is_directory1 = end1.is_some() || is_directory1;
        let is_directory2 = end2.is_some() || is_directory2;
        if is_directory1 != is_directory2 {
            return directory_first(is_directory1);
        }
        let name1 = String::from_utf16_lossy(&s1[start..end1.unwrap_or(s1.len())]);
        let name2 = String::from_utf16_lossy(&s2[start..end2.unwrap_or(s2.len())]);
        file_name_compare(&name1, &name2)
    }
}

/// `FilePath.getPath`: separated by '/' on every system.
pub(crate) fn system_independent(path: &Path) -> String {
    let text = path.to_string_lossy();
    if std::path::MAIN_SEPARATOR == '/' { text.into_owned() } else { text.replace(std::path::MAIN_SEPARATOR, "/") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn directories(a: &str, b: &str) -> Ordering {
        compare_paths(Path::new(a), true, Path::new(b), true, true)
    }

    #[test]
    fn folders_of_one_name_sort_by_their_paths_component_by_component() {
        // "jolt" is a prefix of "jolt-settings", so it sorts first, though '-' < '/'.
        assert_eq!(directories("crates/jolt/src", "crates/jolt-settings/src"), Ordering::Less);
        assert_eq!(directories("crates/jolt-settings/src", "crates/jolt-ui/src"), Ordering::Less);
    }

    #[test]
    fn names_come_first_when_flattened() {
        let files = |a: &str, b: &str| compare_paths(Path::new(a), false, Path::new(b), false, true);
        assert_eq!(files("z/a.rs", "a/b.rs"), Ordering::Less);
        assert_eq!(files("b/lib.rs", "a/lib.rs"), Ordering::Greater);
        assert_eq!(files("a/Lib.rs", "a/lib.rs"), Ordering::Less);
    }
}
