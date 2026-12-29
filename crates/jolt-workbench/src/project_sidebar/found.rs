//! What the text in the list's field finds: open projects, those that are being cloned, and closed ones.

use std::path::{Path, PathBuf};

use gpui::SharedString;
use jolt_ui::name_matcher::MinusculeMatcher;
use jolt_ui::speed_search::{Comparator, HARD_SEPARATORS};

use crate::project_widget::{self, path_to_display};

/// A line of the list that the keys can go to, by its place among those of its kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Line {
    Project(usize),
    Clone(usize),
    /// Of [`Found::closed`].
    Closed(usize),
}

/// A project that was open before.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Closed {
    pub root: PathBuf,
    pub name: SharedString,
    pub color: usize,
}

impl Closed {
    pub fn at(root: &Path) -> Self {
        let name = root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        Self { root: root.to_owned(), name: name.into(), color: project_widget::color_of(root) }
    }
}

/// A search in the list.
pub(super) struct Found {
    text: String,
    pub matcher: MinusculeMatcher,
    /// All closed projects, the last used first.
    pub closed: Vec<Closed>,
    /// What has the text: the open projects, then the clones, then the closed ones.
    pub lines: Vec<Line>,
}

/// What a line is found by.
pub(super) struct Texts<'a> {
    pub name: &'a str,
    pub branch: Option<&'a str>,
    pub root: &'a Path,
}

impl Found {
    pub fn new(text: &str, closed: Vec<Closed>) -> Self {
        Self { text: text.to_owned(), matcher: Comparator::LIST_FILTER.matcher(text), closed, lines: Vec::new() }
    }

    /// Whether a project's name or folder has the text, as in the project widget's popup (`ProjectWidgetSpeedsearchFilter`), or its
    /// branch where that shows.
    pub fn has(&self, texts: &Texts) -> bool {
        let Texts { name, root, .. } = texts;
        self.is_told_by_name(texts) || self.matcher.matches(&format!("{name}{HARD_SEPARATORS}{name} {}", path_to_display(root)))
    }

    /// Whether what the line shows usually has the text: otherwise its folder shows.
    pub fn is_told_by_name(&self, texts: &Texts) -> bool {
        self.matcher.matches(texts.name) || texts.branch.is_some_and(|branch| self.matcher.matches(&format!("{} {branch}", texts.name)))
    }

    /// The line that Enter opens before the keys go elsewhere: the one with this name, else the first whose name begins so, else the
    /// first (`ListPopupImpl.onSpeedSearchPatternChanged`).
    pub fn best(&self, name: impl Fn(Line) -> String) -> usize {
        let text = self.text.to_uppercase();
        let names: Vec<String> = self.lines.iter().map(|line| name(*line).to_uppercase()).collect();
        let is_it = names.iter().position(|name| *name == text);
        is_it.or_else(|| names.iter().position(|name| name.starts_with(&text))).unwrap_or(0)
    }

    /// The place of the first closed one, which a heading is over.
    pub fn first_closed(&self) -> Option<usize> {
        self.lines.iter().position(|line| matches!(line, Line::Closed(_)))
    }
}

/// The folder that a project is in.
pub(super) fn folder(root: &Path) -> String {
    root.parent().map(path_to_display).unwrap_or_default()
}
