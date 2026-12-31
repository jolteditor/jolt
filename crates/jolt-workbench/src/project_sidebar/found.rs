//! What the text in the list's field finds: open projects, those that are being cloned, and closed ones.

use jolt_ui::name_matcher::MinusculeMatcher;
use jolt_ui::speed_search::{Comparator, HARD_SEPARATORS};
use jolt_util::machine_path::MachinePath;

use super::listing::Item;
use crate::project_widget::path_to_display;

/// A search in the list.
pub(super) struct Found {
    text: String,
    pub matcher: MinusculeMatcher,
    /// What has the text: the open projects, then the clones, then the closed ones.
    pub items: Vec<Item>,
}

/// What a line is found by.
pub(super) struct Texts<'a> {
    pub name: &'a str,
    pub branch: Option<&'a str>,
    pub root: &'a MachinePath,
    /// The group that it is in, with those that this is in.
    pub group: Option<&'a str>,
}

impl Found {
    pub fn new(text: &str) -> Self {
        Self { text: text.to_owned(), matcher: Comparator::LIST_FILTER.matcher(text), items: Vec::new() }
    }

    /// Whether a project's name or folder has the text, as in the project widget's popup (`ProjectWidgetSpeedsearchFilter`), or its
    /// branch where that shows, or its group.
    pub fn has(&self, texts: &Texts) -> bool {
        let Texts { name, root, .. } = texts;
        self.is_told_by_name(texts)
            || self.is_told_by_group(texts)
            || self.matcher.matches(&format!("{name}{HARD_SEPARATORS}{name} {}", path_to_display(root)))
    }

    /// Whether something that is no project has the text in its name.
    pub fn has_place(&self, name: &str) -> bool {
        self.matcher.matches(name)
    }

    /// Whether a worktree has the text in its line, its branch or the name of its folder. Its path has that of the project, which would
    /// find all of them.
    pub fn has_worktree(&self, name: &str, branch: Option<&str>, root: &MachinePath) -> bool {
        let folder = super::listing::name_of(root);
        [Some(name), branch, Some(folder.as_ref())].into_iter().flatten().any(|text| self.matcher.matches(text))
    }

    /// Whether what the line shows usually has the text: otherwise its folder shows.
    pub fn is_told_by_name(&self, texts: &Texts) -> bool {
        self.matcher.matches(texts.name) || texts.branch.is_some_and(|branch| self.matcher.matches(&format!("{} {branch}", texts.name)))
    }

    pub fn is_told_by_group(&self, texts: &Texts) -> bool {
        texts.group.is_some_and(|group| self.matcher.matches(group))
    }

    /// The line that Enter opens before the keys go elsewhere: the one with this name, else the first whose name begins so, else the
    /// first (`ListPopupImpl.onSpeedSearchPatternChanged`).
    pub fn best(&self, name: impl Fn(&Item) -> String) -> Option<&Item> {
        let text = self.text.to_uppercase();
        let names: Vec<String> = self.items.iter().map(|item| name(item).to_uppercase()).collect();
        let is_it = names.iter().position(|name| *name == text);
        self.items.get(is_it.or_else(|| names.iter().position(|name| name.starts_with(&text))).unwrap_or(0))
    }
}

/// The folder that a project is in.
pub(crate) fn folder(root: &MachinePath) -> String {
    root.parent().map(path_to_display).unwrap_or_default()
}
