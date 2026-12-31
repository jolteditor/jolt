// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/vfs/encoding/EncodingProjectManagerImpl.java
// - platform/platform-impl/src/com/intellij/openapi/vfs/encoding/EncodingManagerImpl.java
// - plugins/editorconfig/backend/src/configmanagement/EditorConfigEncodingCache.kt

//! The encodings chosen for files, folders and projects.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{LazyLock, Mutex, MutexGuard};

use gpui::{App, Global};
use jolt_editor::charset::Charset;
use jolt_text::encodings::ProjectEncodings;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use serde_json::{Map, Value, json};

use crate::{AppProperties, ProjectProperties};

/// The property that a project's choices are in, and the one of the encoding for all projects.
const PROPERTY: &str = "encodings";
const GLOBAL: &str = "default.encoding";
/// `EncodingProjectManagerImpl`'s file, and what it calls the project's encoding (`PROJECT_URL`).
pub const FILE: &str = ".idea/encodings.xml";
const PROJECT_URL: &str = "PROJECT";

/// `BOMForNewUTF8Files`: whether new files in UTF-8 start with a byte order mark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BomForNewFiles {
    Always,
    #[default]
    Never,
    WindowsOnly,
}

impl BomForNewFiles {
    pub const ALL: [Self; 3] = [Self::Always, Self::Never, Self::WindowsOnly];

    /// `EXTERNAL_NAMES`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Always => "with BOM",
            Self::Never => "with NO BOM",
            Self::WindowsOnly => "with BOM under Windows, with no BOM otherwise",
        }
    }

    fn named(name: &str) -> Self {
        Self::ALL.into_iter().find(|option| option.name().eq_ignore_ascii_case(name)).unwrap_or_default()
    }

    /// `shouldAddBOMForNewUtf8File`.
    fn applies(self) -> bool {
        self == Self::Always || self == Self::WindowsOnly && cfg!(windows)
    }
}

/// What is chosen in a project (`EncodingProjectManagerImpl`'s state).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Encodings {
    /// Those of files and folders; a folder's goes for all in it that have none of their own.
    pub files: BTreeMap<MachinePathBuf, Charset>,
    /// `myProjectCharset`; without one the encoding for all projects goes.
    pub project: Option<Charset>,
    /// `myDefaultCharsetForPropertiesFiles`.
    pub properties: Option<Charset>,
    pub bom_for_new_files: BomForNewFiles,
    /// The files that got the encoding `.editorconfig` asks for, or that aren't to be compared with it (none).
    asked: BTreeMap<MachinePathBuf, Option<Charset>>,
}

impl Encodings {
    /// Takes what is chosen on the settings page.
    pub fn choose(&mut self, chosen: Self) {
        *self = Self { asked: std::mem::take(&mut self.asked), ..chosen };
    }

    /// `xml` is the project's [`FILE`], for one that Jolt has nothing of.
    fn read(root: &MachinePath, xml: Option<&str>) -> Self {
        if let Some(Value::Object(saved)) = ProjectProperties::get(root, PROPERTY) {
            return Self::from_json(root, &saved);
        }
        xml.and_then(|text| Self::from_xml(root, text)).unwrap_or_default()
    }

    fn from_json(root: &MachinePath, saved: &Map<String, Value>) -> Self {
        let charset = |value: &Value| Charset::named(value.as_str()?);
        let files = |key: &str| saved.get(key).and_then(Value::as_object).into_iter().flatten();
        Self {
            files: files("files").filter_map(|(path, value)| Some((root.join(path), charset(value)?))).collect(),
            project: saved.get("project").and_then(charset),
            properties: saved.get("properties").and_then(charset),
            bom_for_new_files: BomForNewFiles::named(saved.get("bomForNewFiles").and_then(Value::as_str).unwrap_or_default()),
            asked: files("editorConfig").map(|(path, value)| (root.join(path), charset(value))).collect(),
        }
    }

    /// Paths in the project are relative to it.
    fn to_json(&self, root: &MachinePath) -> Value {
        let name = |path: &MachinePath| path.strip_prefix(root).unwrap_or(path).to_string_lossy().into_owned();
        json!({
            "files": self.files.iter().map(|(path, charset)| (name(path), charset.name().into())).collect::<Map<_, _>>(),
            "project": self.project.map(Charset::name),
            "properties": self.properties.map(Charset::name),
            "bomForNewFiles": self.bom_for_new_files.name(),
            "editorConfig":
                self.asked.iter().map(|(path, charset)| (name(path), charset.map(Charset::name).into())).collect::<Map<_, _>>(),
        })
    }

    /// `loadState`.
    fn from_xml(root: &MachinePath, text: &str) -> Option<Self> {
        let document = roxmltree::Document::parse(text).ok()?;
        let component = document.descendants().find(|node| node.attribute("name") == Some("Encoding"))?;
        let mut found = Self {
            properties: component.attribute("defaultCharsetForPropertiesFiles").and_then(Charset::named),
            bom_for_new_files: BomForNewFiles::named(component.attribute("addBOMForNewFiles").unwrap_or_default()),
            ..Self::default()
        };
        for file in component.children().filter(|node| node.has_tag_name("file")) {
            let (Some(url), Some(charset)) = (file.attribute("url"), file.attribute("charset").and_then(Charset::named)) else { continue };
            if url == PROJECT_URL {
                found.project = Some(charset);
            } else if let Some(path) = url.strip_prefix("file://") {
                let path = path.replace("$PROJECT_DIR$", &root.to_string_lossy());
                found.files.insert(root.on_same_machine(&path), charset);
            }
        }
        Some(found)
    }

    /// `getEncoding`: the file's own, or that of the closest folder with one.
    fn of(&self, path: &MachinePath) -> Option<Charset> {
        path.ancestors().find_map(|path| self.files.get(path)).copied().or(self.project)
    }
}

/// Gives a project what is chosen on the settings page, asking how to change files that wouldn't stay the same: what the workbench does.
pub struct ApplyEncodings(pub fn(&MachinePath, Encodings, &mut App));

impl Global for ApplyEncodings {}

/// Tells the settings page that something else is chosen now.
#[derive(Default)]
pub struct EncodingsApplied;

impl Global for EncodingsApplied {}

#[derive(Default)]
struct State {
    projects: Vec<(MachinePathBuf, Encodings)>,
    /// `EncodingManagerImpl.State.myDefaultEncoding`; none is the system's.
    global: Option<Option<Charset>>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|error| error.into_inner())
}

impl State {
    /// The project that a file is in, the innermost one.
    fn project_of(&self, path: &MachinePath) -> Option<&Encodings> {
        let of = self.projects.iter().filter(|(root, _)| path.starts_with(root));
        of.max_by_key(|(root, _)| root.as_os_str().len()).map(|(_, encodings)| encodings)
    }

    fn global(&mut self) -> Option<Charset> {
        *self.global.get_or_insert_with(|| match AppProperties::get(GLOBAL) {
            Some(Value::String(name)) if name.is_empty() => None,
            saved => Some(saved.and_then(|name| Charset::named(name.as_str()?)).unwrap_or(Charset::UTF_8)),
        })
    }
}

/// Before the files of the project in `root` are opened. `xml` is what its [`FILE`] has.
pub fn project_opened(root: &MachinePath, xml: Option<&str>) {
    let encodings = Encodings::read(root, xml);
    let projects = &mut state().projects;
    projects.retain(|(project, _)| project != root);
    projects.push((root.to_owned(), encodings));
}

/// `CharsetToolkit.getDefaultSystemCharset`: Java's `file.encoding`, which is UTF-8 unless it is told otherwise.
pub fn system() -> Charset {
    Charset::UTF_8
}

/// `EncodingManager.getDefaultCharsetName`: the encoding for all projects, or none for the system's.
pub fn global() -> Option<Charset> {
    state().global()
}

pub fn set_global(charset: Option<Charset>) {
    state().global = Some(charset);
    AppProperties::set(GLOBAL, charset.map_or("", Charset::name).into());
}

/// The encoding that a file is expected to be in (`EncodingProjectManagerImpl.getEncoding`).
pub fn of(path: &MachinePath) -> Charset {
    let mut state = state();
    let of_project = state.project_of(path).and_then(|encodings| encodings.of(path));
    of_project.or_else(|| state.global()).unwrap_or_else(system)
}

/// What is chosen in the project in `root`.
pub fn of_project(root: &MachinePath) -> Encodings {
    let of = |state: &State| Some(state.projects.iter().find(|(project, _)| project == root)?.1.clone());
    let known = of(&state());
    known.unwrap_or_else(|| Encodings::read(root, None))
}

/// Changes what is chosen in the project in `root`, and keeps it.
pub fn change(root: &MachinePath, change: impl FnOnce(&mut Encodings)) {
    let mut encodings = of_project(root);
    let before = encodings.clone();
    change(&mut encodings);
    if encodings != before {
        ProjectProperties::set(root, PROPERTY, encodings.to_json(root));
        let projects = &mut state().projects;
        projects.retain(|(project, _)| project != root);
        // The repository's other worktrees that are open have the same.
        for (project, encodings) in projects.iter_mut().filter(|(project, _)| ProjectProperties::are_shared(project, root)) {
            *encodings = Encodings::read(project, None);
        }
        projects.push((root.to_owned(), encodings));
    }
}

/// What the files of the project in `root` are expected to be in, for who reads many. Those that `.editorconfig` asked for count
/// only if it `is_active`.
pub fn of_files(root: &MachinePath, is_active: bool) -> ProjectEncodings {
    let encodings = of_project(root);
    let mut files = encodings.files;
    if is_active {
        files.extend(encodings.asked.into_iter().filter_map(|(path, charset)| Some((path, charset?))));
    }
    let usual = encodings.project.or_else(global).unwrap_or_else(system);
    ProjectEncodings { files, usual, properties: encodings.properties.unwrap_or(Charset::UTF_8) }
}

/// The encoding of properties files, whose type has one (`PropertiesFileType.getCharset`).
pub fn of_properties_files(path: &MachinePath) -> Charset {
    state().project_of(path).and_then(|encodings| encodings.properties).unwrap_or(Charset::UTF_8)
}

/// `shouldAddBOMForNewUtf8File`.
pub fn adds_bom_to_new_files(path: &MachinePath) -> bool {
    state().project_of(path).is_some_and(|encodings| encodings.bom_for_new_files.applies())
}

/// `EditorConfigEncodingCache.getCachedEncoding`: the encoding that a file got because `.editorconfig` asked for it.
pub fn asked(path: &MachinePath) -> Option<Charset> {
    *state().project_of(path)?.asked.get(path)?
}

/// `isIgnored`: whether the file isn't to be compared with what `.editorconfig` asks for.
pub fn ignores_asked(path: &MachinePath) -> bool {
    state().project_of(path).is_some_and(|encodings| encodings.asked.get(path) == Some(&None))
}

/// `computeAndCacheEncoding`, or `setIgnored` without one.
pub fn set_asked(root: &MachinePath, path: &MachinePath, charset: Option<Charset>) {
    change(root, |encodings| _ = encodings.asked.insert(path.to_owned(), charset));
}

/// A file or folder has another path: its encodings follow, as do IntelliJ's pointers.
pub fn moved(root: &MachinePath, old: &MachinePath, new: &MachinePath) {
    fn follow<T>(files: &mut BTreeMap<MachinePathBuf, T>, old: &MachinePath, new: &MachinePath) {
        let paths: Vec<MachinePathBuf> = files.keys().filter(|path| path.starts_with(old)).cloned().collect();
        for path in paths {
            if let (Some(value), Ok(rest)) = (files.remove(&path), path.strip_prefix(old)) {
                files.insert(if rest.as_os_str().is_empty() { new.to_owned() } else { new.join(rest) }, value);
            }
        }
    }
    change(root, |encodings| {
        follow(&mut encodings.files, old, new);
        follow(&mut encodings.asked, old, new);
    });
}

/// `getFavorites`: the encodings offered first, by name.
pub fn favorites(root: Option<&MachinePath>) -> Vec<Charset> {
    let encodings = root.map(of_project).unwrap_or_default();
    let global = global().unwrap_or_else(system);
    // `widelyKnownCharsets`.
    let mut favorites = vec![Charset::UTF_8, system(), Charset::UTF_16, Charset::ISO_8859_1, Charset::US_ASCII, global];
    favorites.extend(encodings.files.values().copied().chain(encodings.project));
    let named: BTreeMap<String, Charset> = favorites.into_iter().map(|charset| (charset.name().to_lowercase(), charset)).collect();
    named.into_values().collect()
}

/// The files and folders whose encoding differs between two mappings.
pub fn changed(before: &BTreeMap<MachinePathBuf, Charset>, after: &BTreeMap<MachinePathBuf, Charset>) -> BTreeSet<MachinePathBuf> {
    before.keys().chain(after.keys()).filter(|path| before.get(*path) != after.get(*path)).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_from_the_projects_file() {
        let root = MachinePath::new("/p");
        let text = r#"<?xml version="1.0" encoding="UTF-8"?>
<project version="4">
  <component name="Encoding" defaultCharsetForPropertiesFiles="ISO-8859-1" addBOMForNewFiles="with BOM">
    <file url="file://$PROJECT_DIR$/old" charset="windows-1251" />
    <file url="file://$PROJECT_DIR$/old/new.txt" charset="UTF-8" />
    <file url="file:///elsewhere/a.txt" charset="Shift_JIS" />
    <file url="file://$PROJECT_DIR$/what" charset="no-such-charset" />
    <file url="PROJECT" charset="ISO-8859-1" />
  </component>
</project>"#;
        let found = Encodings::from_xml(root, text).unwrap();
        let name = |path: &str| found.of(MachinePath::new(path)).map(Charset::name);
        assert_eq!(name("/p/old/a/b.txt"), Some("windows-1251"));
        assert_eq!(name("/p/old/new.txt"), Some("UTF-8"));
        assert_eq!(name("/p/older/b.txt"), Some("ISO-8859-1"));
        assert_eq!(name("/elsewhere/a.txt"), Some("Shift_JIS"));
        assert_eq!((found.files.len(), found.bom_for_new_files), (3, BomForNewFiles::Always));
        assert_eq!(found.properties, Some(Charset::ISO_8859_1));
        let Value::Object(saved) = found.to_json(root) else { panic!() };
        assert_eq!(saved["files"]["old/new.txt"], "UTF-8");
        assert_eq!(Encodings::from_json(root, &saved), found);
    }

    #[test]
    fn follow_their_files() {
        let root = MachinePath::new("/jolt-test-encodings");
        ProjectProperties::keep_in_memory(root);
        project_opened(root, None);
        let cyrillic = Charset::named("windows-1251").unwrap();
        change(root, |encodings| {
            encodings.files.insert(root.join("a/b.txt"), cyrillic);
            encodings.files.insert(root.join("ab.txt"), Charset::ISO_8859_1);
        });
        set_asked(root, &root.join("a/c.txt"), None);
        moved(root, &root.join("a"), &root.join("d"));
        assert_eq!(of(&root.join("d/b.txt")), cyrillic);
        assert_eq!(of(&root.join("a/b.txt")), Charset::UTF_8);
        assert_eq!(of(&root.join("ab.txt")), Charset::ISO_8859_1);
        assert!(ignores_asked(&root.join("d/c.txt")) && !ignores_asked(&root.join("a/c.txt")));
        moved(root, &root.join("ab.txt"), &root.join("ac.txt"));
        assert_eq!(of(&root.join("ac.txt")), Charset::ISO_8859_1);
        let names: Vec<_> = favorites(Some(root)).into_iter().map(Charset::name).collect();
        assert_eq!(names, ["ISO-8859-1", "US-ASCII", "UTF-16", "UTF-8", "windows-1251"]);
    }
}
