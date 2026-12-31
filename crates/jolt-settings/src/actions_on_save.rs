// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lang-impl/src/com/intellij/codeInsight/actions/onSave/FormatOnSaveOptionsBase.java
// - platform/lang-impl/src/com/intellij/codeInsight/actions/onSave/FormatOnSaveOptions.java
// - platform/lang-impl/src/com/intellij/codeInsight/actions/onSave/OptimizeImportsOnSaveOptions.java
// - platform/lang-impl/src/com/intellij/codeInsight/actions/onSave/CodeCleanupOnSaveActionInfo.java

//! What a project does to a file as it is saved.

use std::collections::BTreeSet;
use std::rc::Rc;

use gpui::{App, Global, SharedString};
use jolt_util::machine_path::MachinePath;
use serde_json::{Value, json};

use crate::ProjectProperties;

const FORMAT: &str = "FormatOnSaveOptions";
const OPTIMIZE_IMPORTS: &str = "OptimizeOnSaveOptions";
const CLEAN_UP: &str = "code.cleanup.on.save";

const RUN: &str = "myRunOnSave";
const ALL_TYPES: &str = "myAllFileTypesSelected";
const TYPES: &str = "mySelectedFileTypes";
const CHANGED_LINES: &str = "myFormatOnlyChangedLines";

/// Whether an action runs, and for files of which types (`FormatOnSaveOptionsBase.StateBase`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunOnSave {
    pub is_on: bool,
    pub all_types: bool,
    /// The names of the types chosen, which count unless it is for all.
    pub types: BTreeSet<String>,
}

impl Default for RunOnSave {
    fn default() -> Self {
        Self { is_on: false, all_types: true, types: BTreeSet::new() }
    }
}

impl RunOnSave {
    /// `isFileTypeSelected`.
    pub fn is_for(&self, file_type: &str) -> bool {
        self.all_types || self.types.contains(file_type)
    }

    /// `setRunForAllFileTypes`, or `setRunForSelectedFileTypes` for some.
    pub fn choose(&mut self, types: Option<BTreeSet<String>>) {
        self.all_types = types.is_none();
        self.types = types.unwrap_or_default();
    }

    fn read(value: &Value) -> Self {
        let default = Self::default();
        let flag = |key: &str, default: bool| value.get(key).and_then(Value::as_bool).unwrap_or(default);
        let types = value.get(TYPES).and_then(Value::as_array).into_iter().flatten();
        Self {
            is_on: flag(RUN, default.is_on),
            all_types: flag(ALL_TYPES, default.all_types),
            types: types.filter_map(|name| Some(name.as_str()?.to_owned())).collect(),
        }
    }

    fn written(&self) -> Value {
        json!({ RUN: self.is_on, ALL_TYPES: self.all_types, TYPES: self.types })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActionsOnSave {
    pub format: RunOnSave,
    /// Only the lines that differ from what Git has.
    pub only_changed_lines: bool,
    pub optimize_imports: RunOnSave,
    pub clean_up: bool,
}

impl ActionsOnSave {
    /// Those of the project in a folder.
    pub fn of(root: &MachinePath) -> Self {
        let format = ProjectProperties::get(root, FORMAT).unwrap_or_default();
        Self {
            only_changed_lines: format.get(CHANGED_LINES).and_then(Value::as_bool).unwrap_or(false),
            format: RunOnSave::read(&format),
            optimize_imports: RunOnSave::read(&ProjectProperties::get(root, OPTIMIZE_IMPORTS).unwrap_or_default()),
            clean_up: ProjectProperties::get(root, CLEAN_UP).and_then(|value| value.as_bool()).unwrap_or(false),
        }
    }

    pub fn save(&self, root: &MachinePath) {
        let mut format = self.format.written();
        format[CHANGED_LINES] = self.only_changed_lines.into();
        ProjectProperties::set(root, FORMAT, format);
        ProjectProperties::set(root, OPTIMIZE_IMPORTS, self.optimize_imports.written());
        ProjectProperties::set(root, CLEAN_UP, self.clean_up.into());
    }
}

/// The actions that run for some types of files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypedAction {
    Format,
    OptimizeImports,
}

/// A type of files to choose, by the name that settings have for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileTypeChoice {
    pub name: &'static str,
    pub text: SharedString,
    pub icon: SharedString,
}

/// The types of files that an action can run for (`addApplicableFileTypes`), which the languages' plugins know.
#[allow(clippy::type_complexity)]
pub struct ApplicableTypes(pub Rc<dyn Fn(&MachinePath, TypedAction, &App) -> Vec<FileTypeChoice>>);

impl Global for ApplicableTypes {}

impl ApplicableTypes {
    /// Those in a project, by their texts.
    pub fn of(root: &MachinePath, action: TypedAction, cx: &App) -> Vec<FileTypeChoice> {
        let mut types = cx.try_global::<Self>().map(|types| (types.0)(root, action, cx)).unwrap_or_default();
        types.sort_by_key(|file_type| file_type.text.to_lowercase());
        types
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_runs_unless_told_to_and_then_for_all() {
        let mut run = RunOnSave::read(&Value::Null);
        assert_eq!(run, RunOnSave::default());
        assert!(!run.is_on && run.is_for("Rust"));
        run.choose(Some(BTreeSet::from(["Go".to_owned()])));
        assert!(run.is_for("Go") && !run.is_for("Rust"));
        assert_eq!(RunOnSave::read(&run.written()), run);
        run.choose(None);
        assert_eq!(run, RunOnSave::default());
    }
}
