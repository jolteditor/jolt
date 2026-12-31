//! The files of the open projects in which the language servers found errors: what `WolfTheProblemSolver` tells IntelliJ's lists of
//! files, editor tabs and trees, so that they underline them.

use std::collections::{HashMap, HashSet};

use gpui::{App, Global, Hsla};
use jolt_ui::ActiveTheme as _;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

/// By the project's folder.
#[derive(Default)]
pub(crate) struct ProblemFiles(HashMap<MachinePathBuf, HashSet<MachinePathBuf>>);

impl Global for ProblemFiles {}

impl ProblemFiles {
    /// Takes `files` as those with errors in the project in `root`.
    pub fn set(root: &MachinePath, files: HashSet<MachinePathBuf>, cx: &mut App) {
        if cx.default_global::<Self>().0.get(root).map_or(files.is_empty(), |known| *known == files) {
            return;
        }
        cx.global_mut::<Self>().0.insert(root.to_owned(), files);
    }

    /// Those of the project in `root`.
    pub fn of<'a>(root: &MachinePath, cx: &'a App) -> Option<&'a HashSet<MachinePathBuf>> {
        cx.try_global::<Self>()?.0.get(root)
    }

    /// `WolfTheProblemSolver.isProblemFile`.
    pub fn contains(file: &MachinePath, cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|problems| problems.0.values().any(|files| files.contains(file)))
    }

    /// The color of the wave under the name of a file with errors in lists (`JBColor.RED`), `None` for one without.
    pub fn list_wave(file: &MachinePath, cx: &App) -> Option<Hsla> {
        Self::contains(file, cx).then(|| gpui::rgb(if cx.theme().is_dark() { 0xFF6464 } else { 0xFF0000 }).into())
    }

    /// The color of the wave under the name of a file with errors in a tab (`CodeInsightColors.ERRORS_ATTRIBUTES` in
    /// `FileEditorManagerImpl.computeTabPresentation`), `None` for one without.
    pub fn tab_wave(file: &MachinePath, cx: &App) -> Option<Hsla> {
        let attributes = Self::contains(file, cx).then(|| cx.theme().ui_scheme().attributes_or_fallback("ERRORS_ATTRIBUTES"))??;
        attributes.effect_color.map(jolt_ui::hsla)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn each_project_has_its_own(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let set = |root: &str, files: &[&str], cx: &mut App| {
                ProblemFiles::set(MachinePath::new(root), files.iter().map(MachinePathBuf::from).collect(), cx);
            };
            let found = |cx: &App| ["/a/x", "/b/y"].map(|file| ProblemFiles::contains(MachinePath::new(file), cx));
            assert_eq!(found(cx), [false, false]);
            set("/a", &["/a/x"], cx);
            set("/b", &["/b/y"], cx);
            assert_eq!(found(cx), [true, true]);
            set("/a", &[], cx);
            assert_eq!(found(cx), [false, true]);
        });
    }
}
