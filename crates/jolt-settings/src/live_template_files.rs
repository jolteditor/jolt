// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/lang-impl/src/com/intellij/codeInsight/template/impl/TemplateSettings.java.

//! Keeps the user's live templates: a file for each group in the configuration's `templates` folder, as IntelliJ writes them,
//! with the templates that aren't as they came.

use std::path::{Path, PathBuf};

use gpui::App;
use jolt_editor::live_templates::{ExpandKey, LiveTemplates, parse_group};
use serde_json::{Value, json};

use crate::storage::{AppProperties, config_dir};

/// `TemplateSettings`' state besides the files: the deleted ones and the default key.
const STATE: &str = "liveTemplates";

fn folder() -> Option<PathBuf> {
    Some(config_dir()?.join("templates"))
}

/// A group's file (`getFileName`).
fn file_name(group: &str) -> String {
    let name: String =
        group.chars().map(|c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c }).collect();
    format!("{name}.xml")
}

fn read(folder: &Path) -> Vec<String> {
    let mut paths: Vec<_> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).collect();
    paths.retain(|path| path.extension().is_some_and(|extension| extension == "xml"));
    paths.sort();
    paths.iter().filter_map(|path| std::fs::read_to_string(path).ok()).collect()
}

pub(crate) fn load(cx: &mut App) {
    let Some(folder) = folder() else { return };
    let state = AppProperties::get(STATE).unwrap_or_default();
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let deleted = state.get("deletedKeys").and_then(Value::as_array).into_iter().flatten();
    let deleted: Vec<_> = deleted.filter_map(|pair| Some((text(pair.get(0)?)?, text(pair.get(1)?)?))).collect();
    let expands_with = state.get("defaultShortcut").and_then(Value::as_str).map_or(ExpandKey::Tab, |name| ExpandKey::from_name(Some(name)));
    let files = read(&folder);
    if !files.is_empty() || !deleted.is_empty() || expands_with != ExpandKey::Tab {
        cx.set_global(LiveTemplates::from_stored(&files, &deleted, expands_with));
    }
    cx.observe_global::<LiveTemplates>(move |cx| {
        if let Err(error) = save(&folder, LiveTemplates::get(cx)) {
            log::error!("cannot save the live templates to {}: {error}", folder.display());
        }
    })
    .detach();
}

fn save(folder: &Path, templates: &LiveTemplates) -> std::io::Result<()> {
    let (files, deleted) = templates.stored();
    if !files.is_empty() {
        std::fs::create_dir_all(folder)?;
    }
    for (group, file) in &files {
        std::fs::write(folder.join(file_name(group)), file)?;
    }
    // Those of groups that are as they came, or gone. A file that can't be read is kept.
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let is_written = files.iter().any(|(group, _)| name.to_str() == Some(&file_name(group)));
        let is_group = |path: &std::path::Path| std::fs::read_to_string(path).is_ok_and(|text| !parse_group(&text).is_empty());
        if !is_written && Path::new(&name).extension().is_some_and(|extension| extension == "xml") && is_group(&entry.path()) {
            std::fs::remove_file(entry.path())?;
        }
    }
    AppProperties::set(STATE, json!({ "deletedKeys": deleted, "defaultShortcut": templates.expands_with.stored() }));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_have_files() {
        assert_eq!(file_name("Zen HTML"), "Zen HTML.xml");
        assert_eq!(file_name("C/C++"), "C_C++.xml");
    }
}
