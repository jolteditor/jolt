// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from plugins/git4idea/backend/src/config/GitVcsPanel.kt (updateProjectInfoFilter).

//! What the Git settings page needs for its filter of the commits that updates bring: the popup of the log's Paths filter, and the
//! filter's texts.

use std::sync::Arc;

use gpui::{App, AppContext as _, Bounds, Context, Entity, Global, Pixels, Window};
use jolt_settings::{LogProperties, PathsFilter, PathsFilterUi};
use jolt_util::machine_path::MachinePath;
use jolt_vcs_log::{Filters, LogRefs};

use crate::filter_popups::{FilterKind, FilterOwner, FilterState};
use crate::log_data::LogData;
use crate::log_filters;

/// The paths that updates' commits are filtered by, from the root.
pub(crate) fn update_paths(project_root: &MachinePath) -> Option<Vec<String>> {
    LogProperties::of_updates(project_root).filter_values("structure")
}

/// The paths being edited on the settings page (`FileFilterModel`).
struct EditedPaths {
    /// Only for the repository's root.
    data: Entity<LogData>,
    refs: Arc<LogRefs>,
    filter: FilterState,
    on_change: Box<dyn Fn(Option<Vec<String>>, &mut App)>,
}

impl FilterOwner for EditedPaths {
    fn log_data(&self) -> &Entity<LogData> {
        &self.data
    }

    fn refs(&self) -> &Arc<LogRefs> {
        &self.refs
    }

    fn filter(&self) -> &FilterState {
        &self.filter
    }

    fn filter_mut(&mut self) -> &mut FilterState {
        &mut self.filter
    }

    fn apply_filters(&mut self, cx: &mut Context<Self>) {
        (self.on_change)(self.filter.set.paths.clone(), cx);
    }
}

/// The last one, for as long as its popup and dialogs may be open.
struct Shown(#[allow(dead_code)] Entity<EditedPaths>);

impl Global for Shown {}

fn show(filter: PathsFilter, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let PathsFilter { project_root, paths, on_change } = filter;
    let recent = LogProperties::of_log(&project_root);
    let filter = FilterState::new(Filters { paths, ..Default::default() }, recent);
    let data = cx.new(|cx| LogData::new(project_root, cx));
    let edited = cx.new(|_| EditedPaths { data, refs: Arc::default(), filter, on_change });
    edited.update(cx, |edited, cx| edited.show_filter_popup(FilterKind::Paths, bounds, window, cx));
    cx.set_global(Shown(edited));
}

/// Gives the settings page the filter.
pub(crate) fn init(cx: &mut App) {
    cx.set_global(PathsFilterUi {
        text: |paths| log_filters::paths_text(paths),
        tooltip: |paths, cx| {
            let title = crate::main_menu::log_message("vcs.log.filter.tooltip.folders", &[], cx);
            log_filters::paths_tooltip(&title, paths).into()
        },
        show,
    });
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::test_support;

    #[gpui::test]
    fn the_popup_changes_the_paths(cx: &mut TestAppContext) {
        let (_folder, repository) = test_support::repository(&[("a.txt", "a\n")]);
        jolt_settings::ProjectProperties::keep_in_memory(MachinePath::new(repository.root()));
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            test_support::load_texts(cx);
        });
        let paths = |paths: &[&str]| paths.iter().map(|path| path.to_string()).collect::<Vec<_>>();
        LogProperties::of_log(MachinePath::new(repository.root())).add_recent_group("Paths", paths(&["src/", "a.txt"]));
        let changed = Rc::new(RefCell::new(Vec::new()));
        let filter = PathsFilter {
            project_root: repository.root().to_owned().into(),
            paths: None,
            on_change: Box::new({
                let changed = changed.clone();
                move |paths, _| changed.borrow_mut().push(paths)
            }),
        };
        let mut cx = cx.add_empty_window();
        let cx = &mut cx;
        cx.update(|window, cx| show(filter, Bounds::default(), window, cx));
        cx.run_until_parked();
        let edited = cx.update(|_, cx| cx.global::<Shown>().0.clone());
        let popup = cx.windows().into_iter().last().expect("the popup");
        // Select…, Select in Tree… and the paths filtered by lately.
        let mut within = VisualTestContext::from_window(popup, cx);
        within.update(|window, _| window.activate_window());
        within.run_until_parked_with_frame();
        within.simulate_keystrokes("down down enter");
        cx.run_until_parked();
        edited.update(cx, |edited, cx| edited.reset_filter(FilterKind::Paths, cx));
        assert_eq!(*changed.borrow(), [Some(paths(&["src/", "a.txt"])), None]);
    }
}
