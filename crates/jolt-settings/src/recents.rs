// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/ui/RecentsManager.java.

//! What was typed lately in a project's dialogs, by the field's key, the last first.

use jolt_util::machine_path::MachinePath;
use serde_json::{Value, json};

use crate::ProjectProperties;

/// `myRecentsNumberToKeep`.
const KEPT: usize = 5;
const PROPERTY: &str = "RecentsManager";

/// `getRecentEntries`.
pub fn entries(root: &MachinePath, key: &str) -> Vec<String> {
    let saved = ProjectProperties::get(root, PROPERTY).unwrap_or_default();
    saved[key].as_array().into_iter().flatten().filter_map(|entry| Some(entry.as_str()?.to_owned())).collect()
}

/// `registerRecentEntry`.
pub fn register(root: &MachinePath, key: &str, entry: &str) {
    let mut saved = ProjectProperties::get(root, PROPERTY).filter(Value::is_object).unwrap_or_else(|| json!({}));
    saved[key] = json!(with(entries(root, key), entry));
    ProjectProperties::set(root, PROPERTY, saved);
}

fn with(mut entries: Vec<String>, entry: &str) -> Vec<String> {
    entries.retain(|old| old != entry);
    entries.insert(0, entry.to_owned());
    entries.truncate(KEPT);
    entries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_entries_are_kept_in_order() {
        let entries = ["a", "b", "c", "d", "e", "f"].iter().fold(Vec::new(), |entries, entry| with(entries, entry));
        assert_eq!(entries, ["f", "e", "d", "c", "b"]);
        assert_eq!(with(entries, "d"), ["d", "f", "e", "c", "b"]);
    }
}
