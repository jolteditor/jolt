// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/VcsLogPopupComponent.kt
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/FilterPopupComponent.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/MultipleValueFilterPopupComponent.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/BranchFilterPopupComponent.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/BranchLogSpeedSearchPopup.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/UserFilterPopupComponent.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/DateFilterPopupComponent.java
// - platform/vcs-log/impl/src/com/intellij/vcs/log/ui/filter/StructureFilterPopupComponent.java
//! The filters of the log and of a file's history (`VcsLogPopupComponent`s): each a component in the toolbar with its value, and
//! the popups that choose one.

use std::sync::Arc;

use chrono::Local;
use gpui::{App, AppContext as _, Context, Entity, IntoElement as _, Pixels, SharedString, Window};
use jolt_git::RefKind;
use jolt_protocol::ReadGitLogUsers;
use jolt_settings::LogProperties;
use jolt_ui::ActiveTheme as _;
use jolt_ui::filter_component::FilterComponent;
use jolt_util::machine_path::MachinePath;
use jolt_vcs_log::LogRefs;

use crate::log_data::LogData;
use crate::log_filters;
use crate::workers;

/// The log's filters, in the toolbar's order (`VcsLogClassicFilterUi.createActionGroup`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FilterKind {
    Branch,
    User,
    Date,
    Paths,
}

impl FilterKind {
    pub(crate) const ALL: [Self; 4] = [Self::Branch, Self::User, Self::Date, Self::Paths];

    /// VcsLogBundle `vcs.log.branch.filter.label`, `user`, `date` and `vcs.log.filter.popup.paths`.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Branch => "Branch",
            Self::User => "User",
            Self::Date => "Date",
            Self::Paths => "Paths",
        }
    }
}

/// The key context of the filters' popups, where the keymap's Delete clears their filter
/// (`VcsLogPopupComponent.showPopupMenu`'s `registerCustomShortcutSet`).
pub const FILTER_POPUP_KEY_CONTEXT: &str = "GitLogFilterPopup";
/// The actions bound there.
pub const FILTER_POPUP_ACTIONS: [&str; 1] = ["$Delete"];
/// `UserLogSpeedSearchPopup` and `BranchLogSpeedSearchPopup`'s least widths.
const USER_POPUP_MIN_WIDTH: f32 = 200.;
const BRANCH_POPUP_MIN_WIDTH: f32 = 250.;

/// The filters set, the values filtered by lately, and the filter popup showing.
pub(crate) struct FilterState {
    pub(crate) set: jolt_vcs_log::Filters,
    /// Where the values filtered by lately are kept, for all tabs alike.
    recent: LogProperties,
    pub(crate) popup: Option<jolt_ui::list_popup::PopupChain>,
}

impl FilterState {
    pub(crate) fn new(set: jolt_vcs_log::Filters, recent: LogProperties) -> Self {
        Self { set, recent, popup: None }
    }
}

/// A view of commits with filters in its toolbar.
pub(crate) trait FilterOwner: Sized + 'static {
    fn log_data(&self) -> &Entity<LogData>;
    /// The references that the popups offer.
    fn refs(&self) -> &Arc<LogRefs>;
    fn filter(&self) -> &FilterState;
    fn filter_mut(&mut self) -> &mut FilterState;
    /// The filters changed.
    fn apply_filters(&mut self, cx: &mut Context<Self>);

    /// A filter's component for a toolbar, and its width.
    fn filter_component(
        &self,
        kind: FilterKind,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (f32, impl Fn(&mut Window, &mut App) -> gpui::AnyElement + 'static + use<Self>) {
        let value = self.filter_value(kind, cx);
        let tooltip = self.filter_tooltip(kind, cx);
        let width = FilterComponent::preferred_width(kind.name(), value.as_deref(), window, cx);
        let view = cx.entity().downgrade();
        let component = move |_: &mut Window, _: &mut App| {
            let (popup_view, reset_view) = (view.clone(), view.clone());
            FilterComponent::new(SharedString::from(format!("log-filter-{}", kind.name())), kind.name())
                .value(value.clone().map(SharedString::from))
                .tooltip(tooltip.clone())
                .on_show_popup(move |bounds, window, cx| {
                    popup_view.update(cx, |this, cx| this.show_filter_popup(kind, bounds, window, cx)).ok();
                })
                .on_reset(move |_, cx| {
                    reset_view.update(cx, |this, cx| this.reset_filter(kind, cx)).ok();
                })
                .into_any_element()
        };
        (width, component)
    }

    /// A filter component's text (`FilterPopupComponent.getCurrentText`), when it is set.
    fn filter_value(&self, kind: FilterKind, cx: &App) -> Option<String> {
        match kind {
            FilterKind::Branch => {
                self.filter().set.branch.as_ref().map(|values| log_filters::values_text(&log_filters::branch_values(values)))
            }
            FilterKind::User => {
                self.filter().set.user.as_ref().map(|values| log_filters::values_text(&log_filters::localized_users(values)))
            }
            FilterKind::Date => self.filter().set.date.map(|date| log_filters::date_text(&date)),
            FilterKind::Paths => match &self.filter().set.paths {
                Some(paths) => Some(log_filters::paths_text(paths)),
                // `getTextFromRoots`: all of the repositories, as there is one.
                None => self.filter().set.root.as_ref().map(|_| crate::main_menu::log_message("vcs.log.filter.all", &[], cx).into()),
            },
        }
    }

    /// `FilterPopupComponent.getToolTip`.
    fn filter_tooltip(&self, kind: FilterKind, cx: &App) -> Option<SharedString> {
        let text = match kind {
            FilterKind::Branch => log_filters::branch_values(self.filter().set.branch.as_ref()?).join(", "),
            FilterKind::User => log_filters::localized_users(self.filter().set.user.as_ref()?).join(", "),
            FilterKind::Date => return None,
            FilterKind::Paths => {
                let title = crate::main_menu::log_message("vcs.log.filter.tooltip.folders", &[], cx);
                log_filters::paths_tooltip(&title, self.filter().set.paths.as_ref()?)
            }
        };
        Some(text.into())
    }

    /// `FilterPopupComponent.createResetAction`: the filter cleared.
    fn reset_filter(&mut self, kind: FilterKind, cx: &mut Context<Self>) {
        match kind {
            FilterKind::Branch => self.filter_mut().set.branch = None,
            FilterKind::User => self.filter_mut().set.user = None,
            FilterKind::Date => self.filter_mut().set.date = None,
            FilterKind::Paths => (self.filter_mut().set.paths, self.filter_mut().set.root) = (None, None),
        }
        self.apply_filters(cx);
    }

    /// `PredefinedValueAction.actionPerformed`: the filter set to the values, remembered among
    /// the recent ones when the action does.
    fn set_filter_values(&mut self, kind: FilterKind, values: Vec<String>, add_to_recent: bool, cx: &mut Context<Self>) {
        match kind {
            FilterKind::Branch => self.filter_mut().set.branch = Some(values.clone()),
            FilterKind::User => self.filter_mut().set.user = Some(values.clone()),
            // One takes the other's place (`FileFilterModel.structureFilter`).
            FilterKind::Paths => (self.filter_mut().set.paths, self.filter_mut().set.root) = (Some(values.clone()), None),
            FilterKind::Date => return,
        }
        if add_to_recent {
            self.filter().recent.add_recent_group(kind.name(), values);
        }
        self.apply_filters(cx);
    }

    /// `SelectPathsInTreeAction.actionPerformed`: the repository's tree with the filter's paths
    /// checked; OK sets the filter to the checked ones and remembers them (`setStructureFilter`).
    fn show_structure_chooser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.log_data().read(cx).repository().map(|repository| repository.root().to_owned()) else { return };
        let initial = self.filter().set.paths.clone().unwrap_or_default();
        let view = cx.entity().downgrade();
        crate::structure_chooser::show(&root, initial, window, cx, move |values, cx| {
            view.update(cx, |this, cx| this.set_filter_values(FilterKind::Paths, values, true, cx)).ok();
        });
    }

    /// `SelectMultipleValuesAction.actionPerformed`: the filter's values, one a line, in a
    /// `MultilinePopupBuilder` popup under the component; finished, the values typed set the
    /// filter (and are remembered), or clear it when there are none.
    fn show_select_popup(&mut self, kind: FilterKind, origin: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.with_users(kind, window, cx, move |this, users, window, cx| this.open_select_popup(kind, users, origin, window, cx));
    }

    /// Goes on with the users of the log for the filter of them, and with none for the others.
    fn with_users(
        &mut self,
        kind: FilterKind,
        window: &mut Window,
        cx: &mut Context<Self>,
        go_on: impl FnOnce(&mut Self, Vec<String>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if kind != FilterKind::User {
            return go_on(self, Vec::new(), window, cx);
        }
        let root = self.log_data().read(cx).project_root().to_owned();
        let users = workers::ask(&root, |folder| ReadGitLogUsers { folder }, cx);
        let task = workers::then_in(users, self, window, cx, |this, users, window, cx| go_on(this, users.unwrap_or_default(), window, cx));
        task.into_iter().for_each(gpui::Task::detach);
    }

    fn open_select_popup(
        &mut self,
        kind: FilterKind,
        users: Vec<String>,
        origin: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let values = match kind {
            FilterKind::Branch => self.filter().set.branch.as_ref().map(|values| log_filters::branch_values(values)),
            FilterKind::User => self.filter().set.user.as_ref().map(|values| log_filters::localized_users(values)),
            // `EditPathsAction`: the paths in order, one a line (`path2Text`).
            FilterKind::Paths => self.filter().set.paths.clone().map(|mut paths| {
                paths.sort_by(|a, b| jolt_vcs_log::filters::plain_path(a).cmp(jolt_vcs_log::filters::plain_path(b)));
                paths
            }),
            FilterKind::Date => {
                let (after, before) = self.filter().set.date.map_or((None, None), |date| (date.after, date.before));
                let view = cx.entity().downgrade();
                crate::date_filter_dialog::show(after, before, window, cx, move |after, before, cx| {
                    view.update(cx, |this, cx| {
                        this.filter_mut().set.date = Some(jolt_vcs_log::DateFilter { after, before });
                        this.apply_filters(cx);
                    })
                    .ok();
                });
                return;
            }
        };
        let separators: &'static [char] = if kind == FilterKind::Paths { &['\n'] } else { crate::multiline_popup::SEPARATORS };
        let root = self.log_data().read(cx).repository().map(|repository| repository.root().to_owned());
        // `getAllValues`.
        let completed = match kind {
            FilterKind::Branch => {
                let names = jolt_vcs_log::filters::branch_names(&self.refs().refs).into_iter().collect();
                Some(crate::multiline_popup::completion(names, Some(log_filters::typed_branch)))
            }
            FilterKind::User => {
                let names = std::iter::once(log_filters::ME_TEXT.to_owned()).chain(users).collect();
                Some(crate::multiline_popup::completion(names, None))
            }
            _ => None,
        };
        let view = cx.entity().downgrade();
        crate::multiline_popup::MultilinePopup::open(
            values.unwrap_or_default().join("\n"),
            separators,
            completed,
            origin,
            window,
            move |values, cx| {
                let Some(values) = values else { return };
                view.update(cx, |this, cx| {
                    // `parseLocalizedValues`: "me" is the current user.
                    let values: Vec<String> = match kind {
                        FilterKind::User => values
                            .into_iter()
                            .map(|value| if value == log_filters::ME_TEXT { jolt_vcs_log::filters::ME.to_owned() } else { value })
                            .collect(),
                        // `text2Path`: relative to the root, a folder when it ends with a slash or
                        // is one.
                        FilterKind::Paths => values.into_iter().map(|value| structure_path(&value, root.as_deref(), cx)).collect(),
                        _ => values,
                    };
                    if values.is_empty() {
                        this.reset_filter(kind, cx);
                    } else {
                        this.set_filter_values(kind, values, true, cx);
                    }
                })
                .ok();
            },
            cx,
        );
    }

    /// `VcsLogPopupComponent.showPopupMenu`: the filter's actions in a list popup under its
    /// component (`showUnderneathOf`), with the reset shortcut advertised at its bottom and
    /// bound in it.
    fn show_filter_popup(&mut self, kind: FilterKind, bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.with_users(kind, window, cx, move |this, users, window, cx| this.open_filter_popup(kind, users, bounds, window, cx));
    }

    fn open_filter_popup(
        &mut self,
        kind: FilterKind,
        users: Vec<String>,
        bounds: gpui::Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use jolt_ui::list_popup::{ListEntry, ListItem, ListPopup, ListPopupEvent, ListStyle, PopupChain, SearchShow};
        if let Some(popup) = self.filter_mut().popup.take() {
            popup.close(cx);
        }
        // Each level's actions, by their ids.
        let mut steps: Vec<(SharedString, FilterChoice)> = Vec::new();
        // `SelectMultipleValuesAction` (Branch, User), the Date's period dialog and the Paths'
        // `EditPathsAction`; the last two aren't ported.
        let select = ListItem::new("select", "Select\u{2026}");
        let mut entries = vec![ListEntry::Item(select)];
        steps.push(("select".into(), FilterChoice::Select));
        let min_width = match kind {
            FilterKind::Branch => {
                let actions =
                    log_filters::branch_actions(&self.refs().refs, &self.filter().recent.recent_groups(kind.name()), |kind, name| {
                        crate::branches_popup::is_favorite(kind, name, cx)
                    });
                entries.extend(branch_entries(&actions, "b", &mut steps));
                // `BranchLogSpeedSearchPopup.createSpeedSearchActionGroup`: while searching, each
                // submenu's branches under its name instead of the submenu.
                for (index, action) in actions.iter().enumerate() {
                    if let log_filters::BranchAction::Group { text, actions } = action {
                        entries.push(ListEntry::Header(text.clone().into()));
                        let mut flat = Vec::new();
                        let items = branch_entries(actions, &format!("b{index}."), &mut flat);
                        entries.extend(items.into_iter().map(|entry| match entry {
                            ListEntry::Item(item) => ListEntry::Item(item.search(SearchShow::OnlyWhileSearching)),
                            entry => entry,
                        }));
                    }
                }
                BRANCH_POPUP_MIN_WIDTH
            }
            FilterKind::User => {
                // `UserFilterPopupComponent.createActionGroup`: me, when the current user is known,
                // then the recent values.
                // While searching (`UserLogSpeedSearchPopup.shouldBeShowing`), single values show
                // only from the searchable group.
                if self.log_data().read(cx).knows_me() {
                    entries.push(ListEntry::Item(ListItem::new("me", log_filters::ME_TEXT).search(SearchShow::NotWhileSearching)));
                    steps.push(("me".into(), FilterChoice::Values(vec![jolt_vcs_log::filters::ME.to_owned()], true)));
                }
                entries.extend(recent_entries(&self.filter().recent.recent_groups(kind.name()), &mut steps, |values| {
                    log_filters::action_name(&log_filters::localized_users(values))
                }));
                // `createSpeedSearchActionGroup`: me, then every user, shown only while searching.
                entries.push(ListEntry::Item(ListItem::new("me", log_filters::ME_TEXT).search(SearchShow::OnlyWhileSearching)));
                entries.push(ListEntry::Separator);
                for (index, user) in users.into_iter().enumerate() {
                    let id = SharedString::from(format!("u{index}"));
                    entries.push(ListEntry::Item(ListItem::new(id.clone(), user.clone()).search(SearchShow::OnlyWhileSearching)));
                    steps.push((id, FilterChoice::Values(vec![user], true)));
                }
                USER_POPUP_MIN_WIDTH
            }
            FilterKind::Date => {
                for (index, (text, after)) in log_filters::date_presets(Local::now()).into_iter().enumerate() {
                    let id = SharedString::from(format!("d{index}"));
                    entries.push(ListEntry::Item(ListItem::new(id.clone(), text)));
                    steps.push((id, FilterChoice::Date(jolt_vcs_log::DateFilter { after: Some(after), before: None })));
                }
                0.
            }
            FilterKind::Paths => {
                // `StructureFilterPopupComponent.createActionGroup`: Select, Select in Tree, then
                // the recent paths (`SelectFromHistoryAction`), the current one checked.
                entries.push(ListEntry::Item(ListItem::new("tree", "Select in Tree\u{2026}")));
                steps.push(("tree".into(), FilterChoice::SelectInTree));
                let recent = self.filter().recent.recent_groups(kind.name());
                if !recent.is_empty() {
                    entries.push(ListEntry::Header("Recent".into()));
                }
                for (index, paths) in recent.iter().enumerate() {
                    let id = SharedString::from(format!("p{index}"));
                    let mut item = ListItem::new(id.clone(), log_filters::paths_text(paths));
                    if self.filter().set.paths.as_ref() == Some(paths) {
                        item = item.icon("expui/actions/checked.svg");
                    }
                    entries.push(ListEntry::Item(item));
                    steps.push((id, FilterChoice::Values(paths.clone(), true)));
                }
                0.
            }
        };
        let steps = std::rc::Rc::new(steps);
        let shortcut = jolt_ui::popup_menu::ActionShortcuts::text("$Delete", cx).unwrap_or_default();
        // The Branch filter's renderer (`PopupListElementRendererWithIcon`): the icon, its gap
        // (`ActionsList.icon.gap`) and a text label with a border of 1.
        let colored_renderer = (kind == FilterKind::Branch).then(|| jolt_ui::list_popup::ColoredRenderer {
            icon_gap: cx.theme().int("ActionsList.icon.gap", 6) as f32,
            column_gap: 0.,
            icon_when_any: true,
        });
        // `SelectFromHistoryAction`: its check (`AllIcons.Actions.Checked`, 16 in the New UI) in a
        // slot of `CHECKBOX_ICON_SIZE` (15).
        let sized_icons = (kind == FilterKind::Paths).then_some((15., 16.));
        let style =
            ListStyle { min_width, key_context: Some(FILTER_POPUP_KEY_CONTEXT), colored_renderer, sized_icons, ..Default::default() };
        let view = cx.entity().downgrade();
        let reset_view = view.clone();
        let make_popup = {
            let reset_view = reset_view.clone();
            let steps = steps.clone();
            // The root has the least width and the ad; its steps neither.
            move |entries: Vec<ListEntry>, root: bool, cx: &mut App| {
                let reset_view = reset_view.clone();
                let steps = steps.clone();
                let style = if root { style } else { ListStyle { min_width: 0., ..style } };
                let ad = root.then(|| format!("Press {shortcut} to clear the filter"));
                cx.new(|cx| {
                    let popup = ListPopup::new(None, entries, cx).with_style(style);
                    // `VcsLogPopupComponent.createPopupMenu`'s action group, `FlatSpeedSearchPopup` for Branch and User.
                    let popup = popup.with_speed_search();
                    let popup = match ad {
                        Some(ad) => popup.with_ad_text(ad),
                        None => popup,
                    };
                    popup
                        // `resetFilter` and `cancel`.
                        .with_on_action(move |id, cx| {
                            if id != "$Delete" {
                                return false;
                            }
                            reset_view
                                .update(cx, |this, cx| {
                                    if let Some(popup) = this.filter_mut().popup.take() {
                                        popup.close(cx);
                                    }
                                    this.reset_filter(kind, cx);
                                })
                                .ok();
                            true
                        })
                        // `MyBranchLogSpeedSearchPopup.handleSelect`: a branch's star toggles its
                        // favorite, the popup staying open.
                        .with_on_icon_click(move |id, cx| {
                            let Some((_, FilterChoice::Branch { kind: Some(ref_kind), name, .. })) =
                                steps.iter().find(|(step, _)| step == id)
                            else {
                                return None;
                            };
                            crate::branches_popup::toggle_favorite(*ref_kind, name, cx);
                            Some(branch_icons(crate::branches_popup::is_favorite(*ref_kind, name, cx)))
                        })
                })
            }
        };
        let popup = make_popup(entries, true, cx);
        // `AbstractPopup.calcHorizontalAlignment`: the popup's content lined up with the
        // component's (its insets, less the popup's selection insets).
        let component_left = jolt_ui::filter_component::BORDER_SIZE + 2.;
        let origin = window.bounds().origin + jolt_ui::popup_window::underneath(bounds, component_left, cx);
        let main_window = window.window_handle();
        let chain = PopupChain::open(
            popup,
            origin,
            window,
            move |chain, level, event, cx| {
                let ListPopupEvent::Chosen(id) = event else { return };
                let Some((_, choice)) = steps.iter().find(|(step, _)| step == id) else { return };
                match choice {
                    FilterChoice::Group(entries) => {
                        let popup = make_popup(entries.clone(), false, cx);
                        chain.open_step(level, popup, cx);
                    }
                    FilterChoice::SelectInTree => {
                        chain.close(cx);
                        let view = view.clone();
                        cx.defer(move |cx| {
                            main_window
                                .update(cx, |_, window, cx| {
                                    view.update(cx, |this, cx| this.show_structure_chooser(window, cx)).ok();
                                })
                                .ok();
                        });
                    }
                    FilterChoice::Select => {
                        chain.close(cx);
                        // Once the list's windows are gone, so that the frame's activation as they
                        // close doesn't count as a click outside the new popup.
                        let view = view.clone();
                        cx.defer(move |cx| {
                            main_window
                                .update(cx, |_, window, cx| {
                                    view.update(cx, |this, cx| this.show_select_popup(kind, origin, window, cx)).ok();
                                })
                                .ok();
                        });
                    }
                    choice => {
                        chain.close(cx);
                        let choice = choice.clone();
                        view.update(cx, |this, cx| match choice {
                            FilterChoice::Values(values, add_to_recent) => this.set_filter_values(kind, values, add_to_recent, cx),
                            FilterChoice::Branch { values, .. } => this.set_filter_values(kind, values, true, cx),
                            FilterChoice::Date(date) => {
                                this.filter_mut().set.date = Some(date);
                                this.apply_filters(cx);
                            }
                            FilterChoice::Group(_) | FilterChoice::Select | FilterChoice::SelectInTree => {}
                        })
                        .ok();
                    }
                }
            },
            |_| {},
            cx,
        );
        self.filter_mut().popup = Some(chain);
    }
}

/// `StructureFilterPopupComponent.text2Path` then `path2Text`: a typed path relative to `root`
/// (an absolute one under it made relative), ending with a slash when it names a folder.
fn structure_path(text: &str, root: Option<&MachinePath>, cx: &App) -> String {
    let folder = text.ends_with('/');
    let plain = text.trim_end_matches('/');
    let relative = match root {
        Some(root) if MachinePath::new(plain).is_absolute() => {
            MachinePath::new(plain).strip_prefix(root).map(|path| path.to_string_lossy().into_owned()).unwrap_or_else(|_| plain.to_owned())
        }
        _ => plain.to_owned(),
    };
    let is_folder = folder || root.is_some_and(|root| crate::files::is_folder(&root.join(&relative), cx));
    if is_folder { format!("{relative}/") } else { relative }
}

/// What choosing an item of a filter's popup does.
#[derive(Clone)]
enum FilterChoice {
    /// Sets the filter to the values, remembering them when asked (`PredefinedValueAction`).
    Values(Vec<String>, bool),
    /// A branch (`BranchFilterAction`), with the ref its star toggles.
    Branch {
        values: Vec<String>,
        kind: Option<RefKind>,
        name: String,
    },
    Date(jolt_vcs_log::DateFilter),
    /// A submenu's entries.
    Group(Vec<jolt_ui::list_popup::ListEntry>),
    /// Select…: the values typed in a popup (`SelectMultipleValuesAction`).
    Select,
    /// Select in Tree…: the paths checked in a dialog (`SelectPathsInTreeAction`).
    SelectInTree,
}

/// The Branch filter's actions as a popup's entries, each item's choice in `steps`: a branch with
/// its star, or an empty icon that shows the hollow star while selected (`BranchFilterAction`'s
/// layered icons), a group as a submenu.
fn branch_entries(
    actions: &[log_filters::BranchAction],
    prefix: &str,
    steps: &mut Vec<(SharedString, FilterChoice)>,
) -> Vec<jolt_ui::list_popup::ListEntry> {
    use jolt_ui::list_popup::{ListEntry, ListItem};
    actions
        .iter()
        .enumerate()
        .map(|(index, action)| {
            let id = SharedString::from(format!("{prefix}{index}"));
            match action {
                log_filters::BranchAction::Separator => ListEntry::Separator,
                log_filters::BranchAction::Group { text, actions } => {
                    let entries = branch_entries(actions, &format!("{id}."), steps);
                    steps.push((id.clone(), FilterChoice::Group(entries)));
                    // `BranchLogSpeedSearchPopup.shouldBeShowing`: no groups while searching.
                    ListEntry::Item(
                        ListItem::new(id, text.clone()).submenu(true).search(jolt_ui::list_popup::SearchShow::NotWhileSearching),
                    )
                }
                log_filters::BranchAction::Values { text, values, favorite, add_to_recent } => {
                    let mut item = ListItem::new(id.clone(), text.clone());
                    match favorite {
                        Some((kind, name, favorite)) => {
                            let (icon, selected) = branch_icons(*favorite);
                            item.icon = icon;
                            item.selected_icon = selected;
                            steps.push((id, FilterChoice::Branch { values: values.clone(), kind: *kind, name: name.clone() }));
                        }
                        None => steps.push((id, FilterChoice::Values(values.clone(), *add_to_recent))),
                    }
                    ListEntry::Item(item)
                }
            }
        })
        .collect()
}

/// `BranchFilterAction.updateIcons`: a favorite's star, or an empty icon whose selected variant
/// is the hollow star (`AllIcons.Nodes.Favorite`, `NotFavoriteOnHover`).
fn branch_icons(favorite: bool) -> jolt_ui::list_popup::ItemIcons {
    if favorite { (Some("expui/nodes/star.svg".into()), None) } else { (None, Some("expui/nodes/starEmpty.svg".into())) }
}

/// `MultipleValueFilterPopupComponent.createRecentItemsActionGroup`: the Recent separator, each
/// recent group's action, and a separator.
fn recent_entries(
    recent: &[Vec<String>],
    steps: &mut Vec<(SharedString, FilterChoice)>,
    text: impl Fn(&[String]) -> String,
) -> Vec<jolt_ui::list_popup::ListEntry> {
    use jolt_ui::list_popup::{ListEntry, ListItem, SearchShow};
    if recent.is_empty() {
        return Vec::new();
    }
    let mut entries = vec![ListEntry::Header("Recent".into())];
    for (index, values) in recent.iter().enumerate().filter(|(_, values)| !values.is_empty()) {
        let id = SharedString::from(format!("r{index}"));
        // While searching, only groups of several values (`UserLogSpeedSearchPopup`).
        let search = if values.len() > 1 { SearchShow::Always } else { SearchShow::NotWhileSearching };
        entries.push(ListEntry::Item(ListItem::new(id.clone(), text(values)).search(search)));
        steps.push((id, FilterChoice::Values(values.clone(), true)));
    }
    entries.push(ListEntry::Separator);
    entries
}
