// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/problemsView/ui/src/com/intellij/analysis/problemsView/toolWindow/ProblemsViewState.kt
// - platform/problemsView/ui/src/com/intellij/analysis/problemsView/toolWindow/ProblemsViewNodeComparator.kt
// - platform/problemsView/ui/src/com/intellij/analysis/problemsView/toolWindow/HighlightingProblem.kt
// - platform/problemsView/ui/src/com/intellij/analysis/problemsView/toolWindow/ProblemFilter.kt

//! The problems that the Problems tool window lists, and how it lists them.

use std::cmp::Ordering;
use std::ops::Range;
use std::sync::Arc;

use gpui::SharedString;
use jolt_editor::{Diagnostic, Document, Severity};
use jolt_lsp::types;
use jolt_ui::strings::natural_compare;
use jolt_ui::tree::TreeNode;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};
use serde::{Deserialize, Serialize};

const KEY: &str = "ProblemsViewState";

/// `HighlightSeverity.myVal`.
pub(super) const WARNING: i32 = 300;
pub(super) const WEAK_WARNING: i32 = 200;
pub(super) const SERVER_PROBLEM: i32 = 100;
/// `HighlightSeverity.TEXT_ATTRIBUTES`, the only severity under `GENERIC_SERVER_ERROR_OR_WARNING`.
pub(super) const TEXT_ATTRIBUTES: i32 = 11;

/// `ProblemsViewState`, kept with the project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(super) struct State {
    pub selected_tab_id: String,
    pub proportion: f32,
    pub autoscroll_to_source: bool,
    pub show_preview: bool,
    pub sort_by_severity: bool,
    pub sort_by_name: bool,
    pub hide_by_severity: Vec<i32>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            selected_tab_id: String::new(),
            proportion: 0.5,
            autoscroll_to_source: false,
            show_preview: false,
            sort_by_severity: true,
            sort_by_name: false,
            hide_by_severity: Vec::new(),
        }
    }
}

impl State {
    pub fn load(root: &MachinePath) -> Self {
        jolt_settings::ProjectProperties::get(root, KEY).and_then(|value| serde_json::from_value(value).ok()).unwrap_or_default()
    }

    pub fn save(&self, root: &MachinePath) {
        jolt_settings::ProjectProperties::set(root, KEY, serde_json::to_value(self).unwrap_or_default());
    }

    /// `SeverityFilterAction.updateState`.
    pub fn toggle_severity(&mut self, severity: i32) {
        match self.hide_by_severity.iter().position(|hidden| *hidden == severity) {
            Some(index) => drop(self.hide_by_severity.remove(index)),
            None => self.hide_by_severity.push(severity),
        }
    }

    /// `ProblemFilter`.
    fn shows(&self, severity: Severity) -> bool {
        !self.hide_by_severity.contains(&value(severity))
    }
}

fn value(severity: Severity) -> i32 {
    match severity {
        Severity::Error => 400,
        Severity::Warning => WARNING,
        Severity::WeakWarning => WEAK_WARNING,
        Severity::ServerProblem => SERVER_PROBLEM,
        Severity::Consideration => TEXT_ATTRIBUTES,
    }
}

/// Where a problem is: at characters of its file's document, or, in a file that may not be open, at
/// a server's positions.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Place {
    Characters(Range<usize>),
    Positions(types::Range),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Problem {
    pub path: Arc<MachinePathBuf>,
    pub severity: Severity,
    pub message: SharedString,
    /// From 0.
    pub line: usize,
    pub column: usize,
    pub place: Place,
    /// Which one it is of the file's problems that say the same.
    index: usize,
}

/// A row. A problem's stays the same while its text moves.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum NodeId {
    File(Arc<MachinePathBuf>),
    Problem(Arc<MachinePathBuf>, i32, SharedString, usize),
}

impl NodeId {
    pub fn path(&self) -> &Arc<MachinePathBuf> {
        match self {
            Self::File(path) | Self::Problem(path, ..) => path,
        }
    }
}

impl Problem {
    pub fn id(&self) -> NodeId {
        NodeId::Problem(self.path.clone(), value(self.severity), self.message.clone(), self.index)
    }

    /// `HighlightingProblem.text`: the message's first line.
    pub fn text(&self) -> String {
        match self.message.split_once(['\n', '\r']) {
            Some((line, _)) => format!("{line}\u{2026}"),
            None => self.message.to_string(),
        }
    }
}

/// A file's problems, in the order they are listed.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct FileProblems {
    pub path: Arc<MachinePathBuf>,
    pub problems: Vec<Problem>,
}

impl FileProblems {
    /// The problems of an open file.
    pub fn of_document(path: Arc<MachinePathBuf>, diagnostics: &[Diagnostic], document: &Document, state: &State) -> Self {
        let problems = diagnostics.iter().filter(|diagnostic| state.shows(diagnostic.severity)).map(|diagnostic| {
            let (line, column) = document.position_of(diagnostic.range.start.min(document.len_chars()));
            let place = Place::Characters(diagnostic.range.clone());
            (diagnostic.severity, diagnostic.message.clone(), line, column, place)
        });
        Self::new(path, problems, state.sort_by_severity, state.sort_by_name)
    }

    /// The errors that servers found in a file.
    pub fn of_errors(path: Arc<MachinePathBuf>, errors: Vec<types::Diagnostic>, state: &State) -> Self {
        let problems = errors.into_iter().map(|error| {
            let start = error.range.start;
            (Severity::Error, error.message.into(), start.line as usize, start.character as usize, Place::Positions(error.range))
        });
        // `getSortBySeverity` is null there, which counts as on.
        Self::new(path, problems, true, state.sort_by_name)
    }

    fn new(
        path: Arc<MachinePathBuf>,
        found: impl Iterator<Item = (Severity, SharedString, usize, usize, Place)>,
        by_severity: bool,
        by_name: bool,
    ) -> Self {
        let mut problems: Vec<_> = found
            .map(|(severity, message, line, column, place)| Problem {
                path: path.clone(),
                severity,
                message,
                line,
                column,
                place,
                index: 0,
            })
            .collect();
        problems.sort_by(|a, b| compare(a, b, by_severity, by_name));
        let mut seen = std::collections::HashMap::new();
        for problem in &mut problems {
            let count = seen.entry((problem.severity as u8, problem.message.clone())).or_insert(0);
            problem.index = *count;
            *count += 1;
        }
        Self { path, problems }
    }

    pub fn node(&self) -> TreeNode<NodeId> {
        TreeNode::branch(NodeId::File(self.path.clone()), self.problems.iter().map(|problem| TreeNode::leaf(problem.id())).collect())
    }
}

/// `ProblemsViewNodeComparator`.
fn compare(a: &Problem, b: &Problem, by_severity: bool, by_name: bool) -> Ordering {
    let severity = if by_severity { b.severity.cmp(&a.severity) } else { Ordering::Equal };
    let name = || natural_compare(&a.text(), &b.text());
    let position = || (a.line, a.column).cmp(&(b.line, b.column));
    severity.then_with(|| if by_name { name().then_with(position) } else { position().then_with(name) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diagnostic(at: usize, severity: Severity, message: &str) -> Diagnostic {
        Diagnostic { range: at..at + 1, severity, tag: None, tooltip: Default::default(), message: message.to_owned().into() }
    }

    fn listed(state: &State) -> Vec<String> {
        let document = Document::from_text("ab\ncd\nef\n");
        let found = [
            diagnostic(6, Severity::Error, "z"),
            diagnostic(0, Severity::Warning, "item 10"),
            diagnostic(3, Severity::Warning, "item 9\nmore"),
            diagnostic(4, Severity::WeakWarning, "z"),
        ];
        let file = FileProblems::of_document(Arc::new("/a".into()), &found, &document, state);
        file.problems.iter().map(|problem| format!("{}:{}", problem.text(), problem.line + 1)).collect()
    }

    #[test]
    fn problems_are_sorted_and_filtered() {
        let mut state = State::default();
        assert_eq!(listed(&state), ["z:3", "item 10:1", "item 9\u{2026}:2", "z:2"]);
        state.sort_by_name = true;
        assert_eq!(listed(&state), ["z:3", "item 9\u{2026}:2", "item 10:1", "z:2"]);
        (state.sort_by_name, state.sort_by_severity) = (false, false);
        assert_eq!(listed(&state), ["item 10:1", "item 9\u{2026}:2", "z:2", "z:3"]);
        state.toggle_severity(WARNING);
        assert_eq!(listed(&state), ["z:2", "z:3"]);
        state.toggle_severity(WARNING);
        assert_eq!(listed(&state).len(), 4);
    }

    #[test]
    fn equal_problems_have_rows_of_their_own() {
        let document = Document::from_text("ab\ncd\n");
        let found = [diagnostic(0, Severity::Error, "same"), diagnostic(3, Severity::Error, "same")];
        let file = FileProblems::of_document(Arc::new("/a".into()), &found, &document, &State::default());
        assert_ne!(file.problems[0].id(), file.problems[1].id());
    }
}
