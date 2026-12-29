// Copyright 2000-2025 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/VcsLogGraphOptionsChooserGroup.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/NoMergesFilterAction.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/CollapseOrExpandGraphAction.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/CollapseGraphAction.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/actions/ExpandGraphAction.java

//! The Graph Options of the log: how its commits are sorted, which of them the graph leaves out, and its linear branches
//! collapsed or expanded all at once.

use gpui::{App, Bounds, Context, Pixels, Window};
use jolt_settings::LogProperties;
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::list_popup::{ListEntry, ListItem, PopupChain};
use jolt_ui::popup_menu::{ActionShortcuts, ActionTexts};
use jolt_ui::{ActionButton, ActiveTheme as _, live_indicator};

use super::{GitLogView, LogRequest};
use crate::changes_tree::toggle_entry;
use crate::filter_popups::FilterOwner as _;
use crate::main_menu::log_message;
use crate::permanent_graph::{Collapsed, GraphOptions};

/// `MainVcsLogUiProperties.GRAPH_OPTIONS`.
const GRAPH_OPTIONS: &str = "GRAPH_OPTIONS";
const NO_MERGES: &str = "vcs.log.filter.no.merges";
const COLLAPSE_ALL: &str = "Vcs.Log.CollapseAll";
const EXPAND_ALL: &str = "Vcs.Log.ExpandAll";

/// The key of the option's name (`GraphOptionsUtil.getLocalizedName`).
fn name(options: GraphOptions) -> &'static str {
    match options {
        GraphOptions::ByDate => "graph.sort.off",
        GraphOptions::Topological => "graph.sort.standard",
        GraphOptions::FirstParent => "graph.options.first.parent",
    }
}

pub(super) fn kept_options(properties: &LogProperties) -> GraphOptions {
    properties.texts(GRAPH_OPTIONS).and_then(|kept| GraphOptions::from_kept(&kept)).unwrap_or_default()
}

impl GitLogView {
    /// The button of the popup, with a dot while the options aren't the usual ones.
    pub(super) fn graph_options_button(&self, cx: &mut Context<Self>) -> ActionButton {
        let help = HelpTooltip::new(log_message("group.Vcs.Log.GraphOptionsGroup.text", &[], cx));
        let has_changed = self.filter.set.no_merges || self.options != GraphOptions::default();
        let view = cx.weak_entity();
        ActionButton::new("log-graph-options", "new/intelliSort.svg")
            .help(help)
            .badge(has_changed.then(|| live_indicator(cx.theme())))
            .dropdown(true)
            .on_click_bounds(move |bounds, window, cx| {
                view.update(cx, |this, cx| this.show_graph_options(bounds, window, cx)).ok();
            })
    }

    fn graph_option_entries(&self, _: Option<&str>, cx: &App) -> Vec<ListEntry> {
        let header = |key: &str| ListEntry::Header(log_message(key, &[], cx));
        let is_empty = self.table.read(cx).rows().is_empty();
        let option =
            |options: GraphOptions| match toggle_entry(name(options), log_message(name(options), &[], cx), self.options == options, cx) {
                ListEntry::Item(item) => ListEntry::Item(item.enabled(!is_empty)),
                entry => entry,
            };
        let mut entries = vec![
            header("action.vcs.log.sort.type.separator"),
            option(GraphOptions::ByDate),
            option(GraphOptions::Topological),
            header("action.vcs.log.graph.options.separator"),
            option(GraphOptions::FirstParent),
            toggle_entry(NO_MERGES, log_message(NO_MERGES, &[], cx), self.filter.set.no_merges, cx),
        ];
        // `EmptyVisibleGraph` supports all actions.
        if is_empty || self.filtered.is_collapsible() {
            entries.push(header("action.vcs.log.branches.separator"));
            entries.extend([COLLAPSE_ALL, EXPAND_ALL].map(|id| {
                let mut item = ListItem::new(id, ActionTexts::text(id, None, cx).unwrap_or_default()).enabled(!is_empty);
                item.shortcut = ActionShortcuts::text(id, cx);
                ListEntry::Item(item)
            }));
        }
        entries
    }

    fn choose_graph_option(&mut self, id: &str, cx: &mut Context<Self>) {
        match id {
            NO_MERGES => {
                self.filter.set.no_merges = !self.filter.set.no_merges;
                self.apply_filters(cx);
            }
            COLLAPSE_ALL | EXPAND_ALL => cx.emit(LogRequest::CollapseBranches(id == COLLAPSE_ALL)),
            _ => {
                let Some(options) = GraphOptions::ALL.into_iter().find(|options| name(*options) == id) else { return };
                // `SelectNonBaseOptionsAction`: chosen again, it is off.
                let is_off = options == GraphOptions::FirstParent && self.options == options;
                self.set_graph_options(if is_off { GraphOptions::default() } else { options }, cx);
            }
        }
    }

    pub(super) fn set_graph_options(&mut self, options: GraphOptions, cx: &mut Context<Self>) {
        self.options = options;
        self.properties.set_texts(GRAPH_OPTIONS, Some(options.kept()));
        self.refilter(false, cx);
        cx.emit(LogRequest::DisplayNameChanged);
        cx.notify();
    }

    fn show_graph_options(&mut self, button: &Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        PopupChain::open_groups_below(button, Self::graph_option_entries, Self::choose_graph_option, Self::options_popup, window, cx);
    }

    /// What hides the inside of all linear branches, or shows it again, for [`Self::show_collapsed`].
    pub(crate) fn collapsing(&self, collapses: bool) -> impl FnOnce() -> Collapsed + Send + 'static {
        let (graph, rows) = (self.filtered.graph.clone(), self.filtered.rows.clone());
        move || if collapses { graph.all_collapsed(rows.as_deref()) } else { Collapsed::default() }
    }

    pub(crate) fn show_collapsed(&mut self, collapsed: Collapsed, cx: &mut Context<Self>) {
        if self.filtered.is_collapsible() {
            self.collapsed = collapsed;
            self.show_commits(false, false, cx);
            // `handleAnswer` has no earlier selection to give back once the rows have changed.
            self.table.update(cx, |table, cx| table.clear_selection(cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, TestAppContext};

    use super::*;
    use crate::log_view::CommitTarget;
    use crate::test_support::{commit, git, load_texts, repository};

    const DATE: &str = "graph.sort.off";
    const TOPOLOGICAL: &str = "graph.sort.standard";
    const FIRST_PARENT: &str = "graph.options.first.parent";

    #[gpui::test]
    fn options_change_the_log(cx: &mut TestAppContext) {
        let (_folder, repository) = repository(&[("a.txt", "a")]);
        let root = repository.root();
        jolt_settings::ProjectProperties::keep_in_memory(root);
        git(root, &["checkout", "-q", "-b", "side"]);
        ["side 1", "side 2", "side 3"].iter().for_each(|text| commit(root, &[("b.txt", text)], text));
        git(root, &["checkout", "-q", "main"]);
        ["main 1", "main 2"].iter().for_each(|text| commit(root, &[("a.txt", text)], text));
        git(root, &["merge", "-q", "--no-ff", "-m", "merge", "side"]);
        git(root, &["branch", "-q", "-D", "side"]);
        cx.update(|cx| {
            jolt_ui::init("Islands Dark", cx).expect("the theme");
            load_texts(cx);
        });
        let open = |cx: &mut TestAppContext| {
            let view = cx.new(|cx| GitLogView::new(root.to_owned(), cx));
            view.update(cx, |view, cx| view.refresh(cx));
            cx.run_until_parked();
            view
        };
        // The commits in their usual order, whichever that is: they are all as old.
        let shown = |view: &gpui::Entity<GitLogView>, cx: &mut TestAppContext| {
            let mut shown = view.read_with(cx, |view, cx| {
                let rows = view.table.read(cx).rows();
                (0..rows.len()).map(|row| rows.commit(row).subject.to_string()).collect::<Vec<_>>()
            });
            shown.sort();
            shown
        };
        // The chosen entries, and how many of the others there are.
        let entries = |view: &gpui::Entity<GitLogView>, cx: &mut TestAppContext| {
            let entries = view.read_with(cx, |view, cx| view.graph_option_entries(None, cx));
            let items = entries.into_iter().filter_map(|entry| match entry {
                ListEntry::Item(item) => Some(item),
                _ => None,
            });
            let (on, off): (Vec<_>, Vec<_>) = items.partition(|item| item.icon.is_some());
            (on.into_iter().map(|item| item.id.to_string()).collect::<Vec<_>>(), off.len())
        };
        let choose = |view: &gpui::Entity<GitLogView>, id: &str, cx: &mut TestAppContext| {
            view.update(cx, |view, cx| view.choose_graph_option(id, cx));
            cx.run_until_parked();
            view.read_with(cx, |view, _| view.display_name())
        };
        let all = ["first", "main 1", "main 2", "merge", "side 1", "side 2", "side 3"];
        let main = ["first", "main 1", "main 2", "merge"];

        let view = open(cx);
        assert_eq!((shown(&view, cx), entries(&view, cx)), (all.map(str::to_owned).to_vec(), (vec![DATE.to_owned()], 5)));
        assert_eq!(choose(&view, TOPOLOGICAL, cx), "Log");
        assert_eq!((shown(&view, cx), entries(&view, cx)), (all.map(str::to_owned).to_vec(), (vec![TOPOLOGICAL.to_owned()], 5)));
        assert_eq!(choose(&view, FIRST_PARENT, cx), "Log: --first-parent");
        // No branches to collapse there.
        assert_eq!((shown(&view, cx), entries(&view, cx)), (main.map(str::to_owned).to_vec(), (vec![FIRST_PARENT.to_owned()], 3)));

        // They are kept, and so is the filter.
        assert_eq!(choose(&view, NO_MERGES, cx), "Log: --first-parent --no-merges");
        assert_eq!(shown(&view, cx), main[..3]);
        let view = open(cx);
        let kept = vec![FIRST_PARENT.to_owned(), NO_MERGES.to_owned()];
        assert_eq!((shown(&view, cx), entries(&view, cx).0), (main[..3].iter().map(|name| (*name).to_owned()).collect(), kept));
        assert_eq!(choose(&view, FIRST_PARENT, cx), "Log: --no-merges");
        assert_eq!((shown(&view, cx).len(), entries(&view, cx)), (6, (vec![DATE.to_owned(), NO_MERGES.to_owned()], 2)));
        view.update(cx, |view, cx| view.clear_filters(cx));
        cx.run_until_parked();
        assert_eq!(shown(&view, cx), all);

        // Collapsed, until the order is chosen again.
        let collapse = |view: &gpui::Entity<GitLogView>, collapses: bool, cx: &mut TestAppContext| {
            view.update(cx, |view, cx| view.show_collapsed(view.collapsing(collapses)(), cx));
            cx.run_until_parked();
        };
        view.update(cx, |view, cx| view.table.update(cx, |table, cx| table.jump_to_row(0, cx)));
        collapse(&view, true, cx);
        assert_eq!(shown(&view, cx), ["first", "merge"]);
        assert_eq!(view.read_with(cx, |view, cx| view.table.read(cx).selection().rows().count()), 0);
        // Nothing left shows them again, but nothing can be chosen but the filter.
        view.update(cx, |view, cx| {
            view.filter.set.paths = Some(vec!["none".into()]);
            view.apply_filters(cx);
        });
        cx.run_until_parked();
        assert_eq!((shown(&view, cx).len(), entries(&view, cx)), (0, (vec![DATE.to_owned()], 5)));
        view.update(cx, |view, cx| view.clear_filters(cx));
        cx.run_until_parked();
        choose(&view, DATE, cx);
        assert_eq!(shown(&view, cx), all);
        collapse(&view, true, cx);
        collapse(&view, false, cx);
        assert_eq!(shown(&view, cx), all);
        // A commit to go to comes out again.
        collapse(&view, true, cx);
        let hash = git(root, &["rev-parse", "main~1"]);
        view.update(cx, |view, cx| view.show_commit(CommitTarget { hash, path: None, is_text: false }, cx));
        cx.run_until_parked();
        assert!(shown(&view, cx).contains(&"main 2".to_owned()));
    }
}
