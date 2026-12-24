// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/toolWindow/ToolWindowHeader.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/ToolWindowImpl.kt
// - platform/platform-impl/src/com/intellij/ide/actions/ToolWindowMoveAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/ResizeToolWindowAction.java
// - platform/platform-impl/src/com/intellij/ide/actions/WindowAction.java
// - platform/lang-impl/src/com/intellij/ide/actions/NewElementAction.java
// - platform/lang-impl/src/com/intellij/ide/projectView/impl/CustomizeTreesAction.kt
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/ComboContentLayout.java
// - platform/platform-impl/src/com/intellij/openapi/wm/impl/content/ContentComboLabel.java
// - platform/platform-impl/src/com/intellij/toolWindow/ToolWindowPane.kt (the layout)
// - platform/platform-impl/src/com/intellij/openapi/application/impl/islands/IslandsUICustomization.kt

//! The IDE frame of one project window.
//!
//! ```text
//! ┌──────────────────────── main toolbar ─────────────────────────┐
//! │stripe│ left island │      editor island       │ right │stripe│
//! │      ├─────────────┴──── bottom island ──────────┴───────┤      │
//! └──────────────────────── status bar ───────────────────────────┘
//! ```
//!
//! As in IntelliJ's default (non-widescreen) layout, the bottom tool window spans the full width
//! between the stripes. With the Islands theme every area is a rounded "island" on the window
//! background.

use crate::analysis_ignore::Cancel;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Div, DragMoveEvent, Empty, Entity, FocusHandle, Focusable as _, FontWeight,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use jolt_ui::content_tab::ContentTab;
use jolt_ui::current_theme::{
    islands, main_toolbar as main_toolbar_theme, status_bar as status_bar_theme, tool_window, window as window_theme,
};
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::icons::general;
use jolt_ui::popup_menu::{ActionShortcuts, ActionTexts};
use jolt_ui::{ActionButton, ActiveTheme, Theme, icon, toolbar_separator};

use crate::commit_view::CommitView;
use crate::commit_view::{ShowChangesMenu, ShowStageMenu};
use crate::context_menus::{self, ChangesContext, ChangesNode, FileContext, StageContext};
use crate::editor_area::{DiffSource, EditorArea};
use crate::island::{editor_island, island};
use crate::log_view::GitLogView;
use crate::main_toolbar::{self, MainToolbarModel};
use crate::project_view::{OpenFile, ProjectView, ShowContextMenu};
use crate::status_bar;
use crate::tool_window::{self as layout, Anchor, ToolWindowInfo};
use jolt_ui::notification_balloon::{BalloonEvent, Notification, NotificationBalloons};
use jolt_ui::tool_window_balloon::ToolWindowBalloon;

use crate::contents::ContentManager as _;
use crate::hierarchy_view::HierarchyViews;
use crate::usage_view::UsageViewEvent;
use crate::usage_view::contents::{UsageViews, UsageViewsEvent};

mod content_tabs;
mod docking;
mod hierarchy;
mod navigation_bar;
pub use navigation_bar::{choose_nav_bar_option, nav_bar_option};
mod problems;
mod stripe_drag;
mod transfers;
mod usages;
pub struct Workbench {
    floating: HashMap<&'static str, gpui::WindowHandle<docking::Detached>>,
    frame_bounds: gpui::Bounds<Pixels>,
    file_clipboard: Option<(PathBuf, bool)>,
    root: PathBuf,
    pub(crate) processes: Entity<crate::background_processes::BackgroundProcesses>,
    pub(crate) progress_panel: Entity<crate::progress_panel::ProgressPanel>,
    pub(crate) language_servers: Entity<crate::language_servers::LanguageServers>,
    _file_watcher: Entity<crate::file_watcher::FileWatcher>,
    /// What changed while the settings said not to look.
    held_changes: crate::file_watcher::Changes,
    toolbar: MainToolbarModel,
    tool_windows: Vec<ToolWindowInfo>,
    project_view: Entity<ProjectView>,
    commit_view: Entity<CommitView>,
    log_view: Entity<GitLogView>,
    /// Whether the project is trusted (`IsProjectTrustedCacheService`).
    trusted: bool,
    pub(crate) editors: Entity<EditorArea>,
    /// Focus handles of the tool windows that have no focusable content of their own yet.
    focus_handles: HashMap<&'static str, FocusHandle>,
    left_width: Pixels,
    right_width: Pixels,
    bottom_height: Pixels,
    /// The docked areas' sizes as parts of the frame (`WindowInfo.weight`): a tool window shown
    /// takes this part of the frame's current size, and dragging a divider sets it.
    left_weight: f32,
    right_weight: f32,
    bottom_weight: f32,
    /// A tool window's popup menu while it shows.
    pub(crate) context_menu: jolt_ui::popup_menu::ContextMenu,
    /// The tool window whose header opened `context_menu` (`ToolWindowHeader.isPopupShowing`).
    header_menu_tool: Option<&'static str>,
    /// A tool window dragged by its stripe button or header (`ToolWindowDragHelper`).
    stripe_drag: Option<stripe_drag::StripeDrag>,
    /// The tab whose title the frame's shows, and the title as last set
    /// (`ProjectFrameHelper.updateTitle`).
    frame_title: Option<(Option<PathBuf>, String)>,
    /// The islands' areas as they last painted, by tool window id and `stripe_drag::EDITOR`: the
    /// components they stand for are these grown by the islands' frame (`ToolWindowPane.getComponentAt`).
    island_bounds: StripeBounds,
    /// Where the left button went down on a stripe button, which its drag keeps under the pointer
    /// (`setInitialOffsetFromStripeButton`).
    stripe_press: Option<gpui::Point<Pixels>>,
    /// The popup a main toolbar button opened.
    toolbar_popup: Option<jolt_ui::list_popup::PopupWindow>,
    /// Waits for documentation to show.
    quick_documentation: Option<gpui::Task<()>>,
    quick_definition: Option<gpui::Task<()>>,
    /// Double Shift, which opens Search Everywhere.
    double_shift: crate::search_everywhere::DoubleShift,
    /// The tool window under the mouse, whose header toolbar shows (`isWindowHovered`).
    hovered_tool_window: Option<&'static str>,
    /// The project frame's window, where docking runs even when a floating tool window asks.
    main_window: gpui::AnyWindowHandle,
    /// Each docked tool window's size as last laid out, which it keeps when it floats.
    docked_sizes: std::rc::Rc<std::cell::RefCell<HashMap<&'static str, gpui::Size<Pixels>>>>,
    /// The window's notification balloons.
    notifications: Entity<NotificationBalloons>,
    /// The tool windows' notification balloon, and the stripe buttons it points at, by tool window.
    tool_window_balloon: Entity<ToolWindowBalloon>,
    /// The Find tool window's tabs.
    usage_views: Entity<UsageViews>,
    pub(crate) hierarchy_views: Entity<HierarchyViews>,
    /// Recent Files or the Switcher, while it shows.
    switcher: Option<Entity<crate::switcher::Switcher>>,
    recent_locations: Option<Entity<crate::recent_locations::RecentLocations>>,
    problems_view: Entity<crate::problems_view::ProblemsView>,
    structure_view: Entity<crate::structure_view::StructureView>,
    pub(crate) nav_bar: Entity<crate::nav_bar::NavBar>,
    problems_tab_strip: jolt_ui::content_tab_strip::ContentTabStrip,
    stripe_bounds: StripeBounds,
    /// A fetch runs (`GitFetchSupport.isFetchRunning`), which disables Fetch.
    fetching: bool,
    _subscriptions: Vec<Subscription>,
}

impl Workbench {
    /// The project's folder.
    pub fn root(&self) -> &std::path::Path {
        &self.root
    }

    /// The project's name, as the main toolbar shows it.
    pub fn project_name(&self) -> SharedString {
        self.toolbar.project_name.clone()
    }

    pub fn new(root: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let window_id = window.window_handle().window_id();
        let name: SharedString = root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default().into();
        cx.default_global::<crate::OpenProjects>().0.push(crate::OpenProject { window: window_id, name, root: root.clone() });
        crate::editor_config::project_opened(&root);
        // `RecentProjectsManagerBase.projectOpened`.
        jolt_settings::recent_projects::project_opened(&root);
        crate::find_files::project_opened(&root, window_id, cx);
        cx.on_release(move |this, cx| {
            crate::find_files::save(&this.root, window_id, cx);
            jolt_editor::FindHistory::project_closed(window_id, cx);
            cx.default_global::<crate::OpenProjects>().0.retain(|project| project.window != window_id);
        })
        .detach();
        // The main menu presents its actions for the active project.
        crate::main_menu::refresh(root.clone(), cx);
        cx.observe_window_bounds(window, |this, window, _| this.frame_bounds = window.bounds()).detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                // The floating tool windows are the frame's (`FloatingDecorator` is its dialog):
                // they come to the front with it.
                // So does the Find in Files popup, a dialog of the frame's too.
                let find = this.editors.read(cx).find_window();
                let floats: Vec<_> = this.floating.values().map(|float| (*float).into()).chain(find).collect();
                jolt_ui::owned_window::order_above_owner(window, floats, cx);
                let syncs = jolt_settings::GeneralOptions::get(cx).sync_on_activation;
                if syncs {
                    this.editors.update(cx, |ed, cx| ed.reload(&[], window, cx));
                }
                crate::main_menu::refresh(this.root.clone(), cx);
                // Files, nesting and last-modified details can change outside the IDE.
                if syncs {
                    this.project_view.update(cx, |view, cx| view.refresh(cx));
                    let held = std::mem::take(&mut this.held_changes);
                    this.files_changed(held.into(), window, cx);
                }
                crate::main_menu::set_editor(this.editors.read(cx).edit_menu_state(window, cx), cx);
                crate::main_menu::set_places(this.editors.read(cx).places_state(), cx);
            } else {
                if jolt_settings::GeneralOptions::get(cx).save_on_deactivation {
                    this.editors.update(cx, |ed, cx| ed.save_all(crate::editor_area::SaveReason::Deactivated, window, cx));
                }
                this.save_workspace(cx);
                crate::main_menu::set_editor(None, cx);
            }
        })
        .detach();
        let project_name: SharedString =
            root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| root.display().to_string()).into();
        let project_view = cx.new(|cx| ProjectView::new(root.clone(), window, cx));
        cx.observe(&project_view, |_, _, cx| cx.notify()).detach();
        let editors = cx.new(|cx| EditorArea::new(root.clone(), cx));
        cx.on_release(|this, cx| {
            for (_, float) in this.floating.drain() {
                let _ = float.update(cx, |_, w, _| w.remove_window());
            }
        })
        .detach();
        let weak = cx.weak_entity();
        cx.on_app_quit(|this, cx| {
            this.save_workspace(cx);
            async {}
        })
        .detach();
        window.on_window_should_close(cx, move |window, cx| {
            weak.update(cx, |this, cx| {
                let ok = this.editors.update(cx, |ed, cx| ed.save_all(crate::editor_area::SaveReason::Asked, window, cx));
                if ok {
                    this.save_workspace(cx);
                }
                ok
            })
            .unwrap_or(true)
        });
        cx.defer_in(window, move |this, window, cx| this.editors.update(cx, |ed, cx| ed.recover(window, cx)));
        let notifications = cx.new(|cx| NotificationBalloons::new(window, cx));
        let tool_window_balloon = cx.new(|_| ToolWindowBalloon::default());
        let stripe_bounds = StripeBounds::default();
        cx.default_global::<WindowBalloons>().0.insert(
            window_id,
            WindowNotifications {
                balloons: notifications.downgrade(),
                root: root.clone(),
                tool_window_balloon: tool_window_balloon.downgrade(),
                stripe_bounds: stripe_bounds.clone(),
            },
        );
        cx.on_release(move |_, cx| {
            cx.default_global::<WindowBalloons>().0.remove(&window_id);
        })
        .detach();
        let balloon_root = root.clone();
        let balloon_events = cx.subscribe_in(&notifications, window, move |this, _, event: &BalloonEvent, _, cx| match event {
            // `NotificationsConfigurable`, in the Settings dialog.
            BalloonEvent::ShowSettings(_) => {
                jolt_settings::open_at(Some((this.toolbar.project_name.clone(), this.root.clone())), NOTIFICATIONS_PAGE, cx)
            }
            BalloonEvent::DoNotAsk { id, project } => {
                if *project {
                    let mut ids = project_do_not_ask(&balloon_root);
                    ids.push(id.to_string());
                    jolt_settings::ProjectProperties::set(&balloon_root, DO_NOT_ASK_PROPERTY, ids.into());
                } else {
                    let mut ids = cx.try_global::<jolt_settings::DoNotAsk>().cloned().unwrap_or_default();
                    ids.0.insert(id.to_string());
                    cx.set_global(ids);
                    jolt_settings::save(cx);
                }
            }
        });
        // A key starts the balloons' timers, as the mouse does (`BalloonImpl`'s AWT event listener).
        let balloon_keys = cx.observe_keystrokes(|this, _, window, cx| {
            this.notifications.update(cx, |balloons, cx| balloons.input_event(window, cx));
            // `BalloonImpl`'s `hideOnKeyOutside`.
            this.tool_window_balloon.update(cx, |balloon, cx| balloon.hide(cx));
        });

        cx.subscribe_in(&project_view, window, |this, _, event: &crate::project_view::SelectFile, window, cx| {
            this.editors.update(cx, |editors, cx| editors.select_from_tree(event.path.clone(), event.preview, window, cx));
            cx.notify();
        })
        .detach();
        let subscription = cx.subscribe_in(&project_view, window, |this, _, event: &OpenFile, window, cx| {
            this.editors.update(cx, |editors, cx| editors.open(event.0.clone(), window, cx));
            cx.notify();
        });
        cx.subscribe_in(&project_view, window, |this, _, event: &jolt_ui::tree::TreeDrop<PathBuf>, window, cx| {
            this.drop_path(&event.0, &event.1, window, cx);
        })
        .detach();
        let project_menu = cx.subscribe_in(&project_view, window, |this, _, event: &ShowContextMenu, window, cx| {
            if let Some(path) = &event.path {
                this.show_file_menu(path.clone(), event.position, window, cx);
            }
        });
        // Leaving the find bar can move focus straight to another tool window.
        cx.on_focus_out(&editors.focus_handle(cx), window, |_, _, window, cx| {
            if window.is_window_active() {
                crate::main_menu::set_editor(None, cx);
            }
        })
        .detach();
        // The tabs of excluded files take their color as the Project view reads what is excluded.
        cx.observe(&project_view, |this, view, cx| {
            let exclusions = view.read(cx).exclusions();
            this.editors.update(cx, |editors, cx| editors.set_exclusions(exclusions, cx));
        })
        .detach();
        let exclusions = project_view.read(cx).exclusions();
        editors.update(cx, |editors, cx| editors.set_exclusions(exclusions, cx));
        // `AnalysisIgnoreDefaultsListener`.
        cx.observe_global::<jolt_settings::default_exclusions::DefaultExclusions>(|this, cx| this.exclusions_changed(cx)).detach();
        let usage_views = cx.new(|cx| UsageViews::new(root.clone(), editors.downgrade(), cx));
        cx.observe(&usage_views, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&usage_views, window, Self::usage_views_event).detach();
        let hierarchy_views = cx.new(|cx| HierarchyViews::new(&root, cx));
        cx.observe(&hierarchy_views, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&hierarchy_views, window, Self::hierarchy_views_event).detach();
        let editors_changed = cx.observe_in(&editors, window, |this, editors, window, cx| {
            this.project_view.update(cx, |view, cx| view.editors_changed(&editors, cx));
            if window.is_window_active() {
                crate::main_menu::set_editor(editors.read(cx).edit_menu_state(window, cx), cx);
                crate::main_menu::set_places(editors.read(cx).places_state(), cx);
            }
            cx.notify();
        });
        let trusted = jolt_settings::trusted_projects::is_trusted(&root);
        cx.observe_global::<jolt_settings::trusted_projects::TrustChanged>(|this, cx| this.trust_changed(cx)).detach();
        let commit_view = cx.new(|cx| CommitView::new(root.clone(), window, cx));
        let log_view = cx.new(|cx| GitLogView::new(root.clone(), cx));
        let commit_open = cx.subscribe_in(&commit_view, window, |this, _, event: &OpenFile, window, cx| {
            this.editors.update(cx, |editors, cx| editors.open(event.0.clone(), window, cx));
            cx.notify();
        });
        let changes_menu = cx.subscribe_in(&commit_view, window, |this, _, event: &ShowChangesMenu, window, cx| {
            this.show_changes_menu(event.position, window, cx);
        });
        let stage_menu = cx.subscribe_in(&commit_view, window, |this, _, event: &ShowStageMenu, window, cx| {
            this.show_stage_menu(event.position, window, cx);
        });
        // The Commit view's diff preview (`ChangesViewEditorDiffPreview`), which follows its tree.
        let commit_diff = cx.subscribe_in(&commit_view, window, |this, _, event: &crate::commit_view::ShowDiff, window, cx| {
            let (chain, index) = (event.0.clone(), event.1);
            this.editors.update(cx, |editors, cx| editors.show_change_diff(chain, index, DiffSource::Commit, window, cx));
        });
        let commit_preview = cx.subscribe_in(&commit_view, window, |this, _, event: &crate::commit_view::PreviewChange, window, cx| {
            let (chain, index) = (event.0.clone(), event.1);
            this.editors.update(cx, |editors, cx| editors.update_preview(chain, index, DiffSource::Commit, window, cx));
        });
        let commit_rollback = cx.subscribe_in(&commit_view, window, |this, _, event: &crate::commit_view::Rollback, window, cx| {
            let repository = jolt_git::Repository::discover(&this.root);
            if let Some(repository) = repository {
                this.show_rollback(repository, event.0.clone(), window, cx);
            }
        });
        let commit_push = cx.subscribe_in(&commit_view, window, |this, _, _: &crate::commit_view::PushAfterCommit, window, cx| {
            this.push(window, cx);
        });
        let log_requests = cx.subscribe_in(&log_view, window, |this, _, request: &crate::log_view::LogRequest, window, cx| match request {
            crate::log_view::LogRequest::ContextMenu(position) => this.show_log_menu(*position, window, cx),
            // `ContentMainUiHolder`: the tab takes the log's new name.
            crate::log_view::LogRequest::DisplayNameChanged => cx.notify(),
            crate::log_view::LogRequest::BranchMenu { kind, name, position } => {
                let Some(repository) = jolt_git::Repository::discover(&this.root) else { return };
                let refs = crate::branches_popup::RefsState::read(&repository);
                let entries = crate::branches_popup::ref_menu(*kind, name, &refs, cx);
                let (kind, name) = (*kind, name.clone());
                jolt_ui::popup_menu::ContextMenu::show(
                    this,
                    |this| &mut this.context_menu,
                    entries,
                    *position,
                    move |_, id, window, cx| {
                        let workbench = cx.weak_entity();
                        crate::branches_popup::run_ref_action(
                            repository.clone(),
                            &refs,
                            workbench,
                            window.window_handle(),
                            &id,
                            kind,
                            &name,
                            cx,
                        );
                    },
                    window,
                    cx,
                );
            }
            crate::log_view::LogRequest::ChangesMenu { selected, position } => {
                let entries = log_changes_menu(*selected, cx);
                jolt_ui::popup_menu::ContextMenu::show(
                    this,
                    |this| &mut this.context_menu,
                    entries,
                    *position,
                    |_, id, _, _| log::info!("action {id} is not ported yet"),
                    window,
                    cx,
                );
            }
            crate::log_view::LogRequest::CherryPick => this.apply_commits(true, window, cx),
            // `BranchesDashboardActions` from the branches toolbar: New Branch from HEAD or the
            // selected branch, Delete of each selected ref, Toggle Favorite of each.
            crate::log_view::LogRequest::BranchToolbar { action, refs, head } => {
                let Some(repository) = jolt_git::Repository::discover(&this.root) else { return };
                let state = crate::branches_popup::RefsState::read(&repository);
                let owner = window.window_handle();
                match *action {
                    "Git.New.Branch.In.Log" if *head => this.create_new_branch(window, cx),
                    "Git.New.Branch.In.Log" => {
                        if let Some((kind, name)) = refs.first() {
                            let workbench = cx.weak_entity();
                            crate::branches_popup::run_ref_action(
                                repository,
                                &state,
                                workbench,
                                owner,
                                "GitCheckoutAsNewBranch",
                                *kind,
                                name,
                                cx,
                            );
                        }
                    }
                    "Git.Delete.Branch" => {
                        for (kind, name) in refs {
                            let workbench = cx.weak_entity();
                            crate::branches_popup::run_ref_action(
                                repository.clone(),
                                &state,
                                workbench,
                                owner,
                                "GitDeleteRefAction",
                                *kind,
                                name,
                                cx,
                            );
                        }
                    }
                    "Git.Toggle.Favorite" => {
                        for (kind, name) in refs {
                            crate::branches_popup::toggle_favorite(*kind, name, cx);
                        }
                        this.log_view.update(cx, |log, cx| log.refresh(cx));
                    }
                    _ => {}
                }
            }
            // A toolbar group's popup, in a window of its own (`HeavyWeightWindow`) as the
            // reference shows it.
            crate::log_view::LogRequest::ViewOptions(position) => {
                let entries = this.log_view.read(cx).view_options_entries(cx);
                let log = this.log_view.downgrade();
                let popup = jolt_ui::list_popup::PopupWindow::open(
                    None,
                    entries,
                    Default::default(),
                    window.bounds().origin + *position,
                    window,
                    move |id, cx| {
                        log.update(cx, |log, cx| {
                            if !log.toggle_view_option(&id, cx) {
                                log::info!("action {id} is not ported yet");
                            }
                        })
                        .ok();
                    },
                    cx,
                );
                this.toolbar_popup = Some(popup);
            }
        });
        // The log's diff preview (`VcsLogEditorDiffPreview`), which follows its changes.
        let log_diff = cx.subscribe_in(&log_view, window, |this, _, event: &crate::commit_view::ShowDiff, window, cx| {
            let (chain, index) = (event.0.clone(), event.1);
            this.editors.update(cx, |editors, cx| editors.show_change_diff(chain, index, DiffSource::Log, window, cx));
        });
        let log_preview = cx.subscribe_in(&log_view, window, |this, _, event: &crate::commit_view::PreviewChange, window, cx| {
            let (chain, index) = (event.0.clone(), event.1);
            this.editors.update(cx, |editors, cx| editors.update_preview(chain, index, DiffSource::Log, window, cx));
        });
        let tab_menu = cx.subscribe_in(&editors, window, |this, _, event: &crate::editor_area::EditorAreaEvent, window, cx| match event {
            crate::editor_area::EditorAreaEvent::VcsChanged => this.refresh_vcs(cx),
            crate::editor_area::EditorAreaEvent::SelectInProject(folder) => this.select_in_project(folder, window, cx),
            crate::editor_area::EditorAreaEvent::FilesChanged => {
                this.project_view.update(cx, |view, cx| view.refresh(cx));
                this.refresh_vcs(cx);
            }
            crate::editor_area::EditorAreaEvent::ShowUsages(search) => {
                let new_tab = crate::find_files::opens_new_tab(cx);
                this.usage_views.update(cx, |views, cx| views.find(search.clone(), new_tab, window, cx));
            }
            crate::editor_area::EditorAreaEvent::DocumentChanged(path, editor, change) => {
                let views: Vec<_> = this.usage_views.read(cx).views().cloned().collect();
                for view in views {
                    view.update(cx, |view, cx| view.document_changed(path, editor, change, cx));
                }
                this.problems_view.update(cx, |view, cx| view.document_changed(path, editor, change, cx));
                this.structure_view.update(cx, |view, cx| view.document_changed(path, cx));
                this.language_servers.update(cx, |servers, cx| servers.document_changed(path, change, cx));
                crate::autosave::user_activity(cx);
            }
            crate::editor_area::EditorAreaEvent::ToggleProblems(path) => this.toggle_problems(path, window, cx),
            crate::editor_area::EditorAreaEvent::WentToProblem(path, problem) => this.select_problem(path, problem, cx),
            crate::editor_area::EditorAreaEvent::Refreshed(path) => this.language_servers.read(cx).document_refreshed(path, cx),
            crate::editor_area::EditorAreaEvent::Reloaded(path) => {
                this.language_servers.update(cx, |servers, cx| servers.document_reloaded(path, cx));
            }
            crate::editor_area::EditorAreaEvent::Saved(path) => {
                this.language_servers.read(cx).document_saved(path);
                if path.file_name().is_some_and(|name| name == crate::editor_config::FILE_NAME) {
                    crate::editor_config::refresh(cx);
                }
                this.refresh_vcs(cx);
                this.project_view.update(cx, |view, cx| view.refresh(cx));
            }
            crate::editor_area::EditorAreaEvent::FindFile(text) => {
                this.search_everywhere_for("FileSearchEverywhereContributor", Some(text.clone()), window, cx);
            }
            crate::editor_area::EditorAreaEvent::SavedAll(paths) => {
                this.language_servers.update(cx, |servers, cx| servers.act_on_save(paths, window, cx));
            }
            crate::editor_area::EditorAreaEvent::TabContextMenu { index, position } => this.show_tab_menu(*index, *position, window, cx),
            // `ChangesViewEditorDiffPreview.returnFocusToComponent` activates the Commit tool
            // window; `VcsLogEditorDiffPreview.returnFocusToTree` gives the focus back to the
            // changes it came from.
            crate::editor_area::EditorAreaEvent::PreviewClosed(source) => match source {
                DiffSource::Commit => this.activate("Commit", window, cx),
                DiffSource::Log => this.log_view.update(cx, |view, cx| view.focus_changes(window, cx)),
                DiffSource::Chain => {}
            },
            crate::editor_area::EditorAreaEvent::FileAction { id, path } => {
                let annotated = this.editors.read(cx).is_annotated(path, cx);
                let context = FileContext::read(path, annotated, crate::VcsSettings::get(cx).staging_area);
                this.perform_on_file(id, &context, window, cx);
            }
        });
        editors.focus_handle(cx).focus(window, cx);
        let processes = cx.new(|_| crate::background_processes::BackgroundProcesses::default());
        let progress_panel = cx.new(|cx| crate::progress_panel::ProgressPanel::new(processes.clone(), root.clone(), cx));
        cx.observe(&progress_panel, |_, _, cx| cx.notify()).detach();
        let file_watcher = cx.new(|cx| crate::file_watcher::FileWatcher::new(root.clone(), cx));
        cx.subscribe_in(&file_watcher, window, |this, _, event: &crate::file_watcher::FilesChanged, window, cx| {
            let options = jolt_settings::GeneralOptions::get(cx);
            if options.sync_in_background || options.sync_on_activation && window.is_window_active() {
                this.files_changed(event.0.clone(), window, cx);
            } else {
                this.held_changes.extend(&event.0);
            }
        })
        .detach();
        let language_servers = cx.new(|cx| {
            let (window, editors, processes) = (window.window_handle(), editors.clone(), processes.clone());
            crate::language_servers::LanguageServers::new(root.clone(), window, editors, processes, cx)
        });
        let problems_view = cx.new(|cx| crate::problems_view::ProblemsView::new(root.clone(), &editors, language_servers.clone(), cx));
        cx.observe(&problems_view, |_, _, cx| cx.notify()).detach();
        cx.observe(&language_servers, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&problems_view, window, Self::problems_view_event).detach();
        let structure_view =
            cx.new(|cx| crate::structure_view::StructureView::new(root.clone(), &editors, language_servers.clone(), window, cx));
        cx.observe(&structure_view, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&structure_view, window, Self::structure_view_event).detach();
        let nav_bar = Self::new_nav_bar(&root, &language_servers, window, cx);

        let mut workbench = Self {
            floating: Default::default(),
            frame_bounds: window.bounds(),
            file_clipboard: None,
            toolbar: MainToolbarModel {
                project_name,
                branch: current_branch(&root).filter(|_| trusted).map(Into::into),
                stored_color: main_toolbar::stored_color_index(&root),
            },
            root,
            processes,
            progress_panel,
            language_servers,
            _file_watcher: file_watcher,
            held_changes: Default::default(),
            trusted,
            focus_handles: layout::default_layout()
                .iter()
                .filter(|tw| tw.id != layout::PROJECT)
                .map(|tw| (tw.id, cx.focus_handle()))
                .collect(),
            tool_windows: layout::default_layout(),
            project_view,
            commit_view,
            log_view,
            editors,
            // `WindowInfoImpl.DEFAULT_WEIGHT` and the Project tool window's 0.25, of the frame.
            left_width: window.viewport_size().width * 0.25,
            right_width: window.viewport_size().width * 0.25,
            bottom_height: window.viewport_size().height * 0.33,
            left_weight: 0.25,
            right_weight: 0.25,
            bottom_weight: 0.33,
            context_menu: jolt_ui::popup_menu::ContextMenu::default(),
            header_menu_tool: None,
            stripe_drag: None,
            frame_title: None,
            island_bounds: Default::default(),
            stripe_press: None,
            toolbar_popup: None,
            quick_documentation: None,
            quick_definition: None,
            double_shift: Default::default(),
            hovered_tool_window: None,
            main_window: window.window_handle(),
            docked_sizes: Default::default(),
            notifications,
            tool_window_balloon,
            usage_views,
            hierarchy_views,
            switcher: None,
            recent_locations: None,
            problems_view,
            structure_view,
            nav_bar,
            problems_tab_strip: jolt_ui::content_tab_strip::ContentTabStrip::new(cx),
            stripe_bounds,
            fetching: false,
            _subscriptions: vec![
                subscription,
                project_menu,
                editors_changed,
                commit_open,
                commit_diff,
                commit_preview,
                log_diff,
                log_preview,
                commit_rollback,
                commit_push,
                log_requests,
                changes_menu,
                stage_menu,
                tab_menu,
                balloon_events,
                balloon_keys,
            ],
        };
        workbench.restore_layout(window, cx);
        workbench
    }

    /// `GitFetch.update`: Fetch is enabled with remotes, while no fetch runs.
    fn present_fetch(&self, entries: &mut [jolt_ui::popup_menu::MenuEntry], cx: &App) {
        let enabled = !self.fetching && self.log_view.read(cx).has_remotes();
        fn walk(entries: &mut [jolt_ui::popup_menu::MenuEntry], enabled: bool) {
            for entry in entries {
                if let jolt_ui::popup_menu::MenuEntry::Item(item) = entry {
                    if item.id.as_ref() == "Git.Fetch" {
                        item.set_enabled(enabled);
                    }
                    if let Some(submenu) = &mut item.submenu {
                        walk(submenu, enabled);
                    }
                }
            }
        }
        walk(entries, enabled);
    }

    /// `GitFetch.actionPerformed`: fetches every remote in the background
    /// (`GitFetchSupportImpl.fetchAllRemotes`), then reloads the log and reports the result.
    fn fetch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fetching {
            return;
        }
        let Some(repository) = jolt_git::Repository::discover(&self.root) else { return };
        let options = cx.try_global::<jolt_settings::GitOptions>().cloned().unwrap_or_default();
        let tags = jolt_git::FetchTagsMode::from_index(options.fetch_tags);
        self.set_fetching(true, cx);
        let task = cx.background_spawn(async move {
            let remotes = repository.remotes().unwrap_or_default();
            let results: Vec<jolt_git::FetchResult> = remotes.iter().map(|remote| repository.fetch(remote, tags)).collect();
            (remotes, results)
        });
        let root = self.root.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (remotes, results) = task.await;
            this.update_in(cx, |this, window, cx| {
                this.set_fetching(false, cx);
                // The repository changed: the log reloads (`GitRepository.update`).
                this.log_view.update(cx, |log, cx| log.refresh(cx));
                let auto_fetch = cx.try_global::<jolt_settings::GitOptions>().is_some_and(|options| options.auto_fetch);
                notify(window, crate::git_operations::fetch_notification(&root, &remotes, &results, auto_fetch), cx);
            })
            .ok();
        })
        .detach();
    }

    /// `GitAbortOperationAction` (merge, cherry-pick, revert) and `GitRebaseAbort`
    /// (`GitAbortRebaseProcess`): with the operation in progress, asks, runs `git <command> --abort`
    /// in the background, then reports and reloads the views.
    fn abort_operation(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        use jolt_git::RepositoryState;
        let (state, name, command) = match id {
            "Git.Merge.Abort" => (RepositoryState::Merging, "merge", "merge"),
            "Git.CherryPick.Abort" => (RepositoryState::Grafting, "cherry-pick", "cherry-pick"),
            "Git.Revert.Abort" => (RepositoryState::Reverting, "revert", "revert"),
            "Git.Rebase.Abort" => (RepositoryState::Rebasing, "rebase", "rebase"),
            _ => return,
        };
        // `GitOperationActionBase`: the repository in that state.
        let Some(repository) = jolt_git::Repository::discover(&self.root).filter(|repository| repository.state() == state) else { return };
        let rebase = state == RepositoryState::Rebasing;
        // `StringUtil.capitalizeWords`, words split at whitespace only: "Cherry-pick".
        let capitalised = capitalize(name);
        let repository_name = repository.root().file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let (title, message) = if rebase {
            ("Abort Rebase".to_owned(), format!("Abort rebase in {repository_name}?"))
        } else {
            // `GitUtil.mention`: nothing for a project's only repository.
            (format!("Abort {capitalised}"), format!("Abort {name}?"))
        };
        let options = jolt_ui::alert_dialog::AlertOptions {
            do_not_ask: None,
            help: false,
            title: title.into(),
            message: message.into(),
            options: vec!["Abort".into(), "Cancel".into()],
            default: 0,
            icon: jolt_ui::alert_dialog::AlertIcon::Question,
        };
        let workbench = cx.weak_entity();
        let window_handle = window.window_handle();
        let command = command.to_owned();
        jolt_ui::alert_dialog::AlertDialog::show(
            options,
            window,
            move |choice, cx| {
                if choice != Some(0) {
                    return;
                }
                let task = {
                    let command = command.clone();
                    cx.background_spawn(async move { repository.abort(&command) })
                };
                cx.spawn(async move |cx| {
                    let result = task.await;
                    cx.update_window(window_handle, |_, window, cx| {
                        let (success_id, error_id, failed_title, succeeded) = if rebase {
                            (
                                "git.rebase.abort.succeeded",
                                "git.rebase.abort.failed",
                                "Abort rebase failed".to_owned(),
                                "Abort rebase succeeded".to_owned(),
                            )
                        } else {
                            let ids = match command.as_str() {
                                "merge" => ("git.merge.abort.success", "git.merge.abort.failed"),
                                "cherry-pick" => ("git.cherry.pick.abort.success", "git.cherry.pick.abort.failed"),
                                _ => ("git.revert.abort.success", "git.revert.abort.failed"),
                            };
                            (ids.0, ids.1, format!("{capitalised} abort failed"), format!("{capitalised} abort succeeded"))
                        };
                        match result {
                            Ok(()) => notify_success(window, success_id, "", &succeeded, cx),
                            Err(error) => notify_error(window, error_id, &failed_title, &error.html(), cx),
                        }
                        workbench
                            .update(cx, |this, cx| {
                                this.log_view.update(cx, |log, cx| log.refresh(cx));
                                this.commit_view.update(cx, |view, cx| view.refresh(cx));
                            })
                            .ok();
                    })
                    .ok();
                })
                .detach();
            },
            cx,
        );
    }

    /// `GitMergeCommitAction`: commits the merge in progress in the background, reporting a
    /// failure (`executeMergeCommit`), then reloads the views.
    fn merge_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = jolt_git::Repository::discover(&self.root)
            .filter(|repository| repository.state() == jolt_git::RepositoryState::Merging && !repository.has_conflicts())
        else {
            return;
        };
        let task = cx.background_spawn(async move { repository.merge_commit() });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                if let Err(error) = result {
                    notify_error(window, "git.merge.commit.error", "Merge commit failed", &error.html(), cx);
                }
                this.log_view.update(cx, |log, cx| log.refresh(cx));
                this.commit_view.update(cx, |view, cx| view.refresh(cx));
            })
            .ok();
        })
        .detach();
    }

    /// `GitCreateNewBranchAction`: the Create New Branch dialog from `HEAD`, the current branch's
    /// name in it (`createOrCheckoutNewBranch`), then the branch created or checked out.
    fn create_new_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = jolt_git::Repository::discover(&self.root) else { return };
        let initial = repository.current_branch().unwrap_or_default();
        self.new_branch_from(repository, "HEAD".into(), "Create New Branch".into(), initial, window, cx);
    }

    /// `GitBranchesAction`: the Branches popup, centered in the window.
    fn show_branches_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = jolt_git::Repository::discover(&self.root) else { return };
        crate::branches_popup::BranchesPopup::show(repository, self.root.clone(), cx.weak_entity(), None, window, cx);
    }

    /// `ExpandableComboAction`: the Branches popup under the toolbar's widget (`showUnderneathOf`,
    /// its content lined up with the widget's).
    /// A main toolbar widget was clicked: its popup, under it.
    fn toolbar_widget_clicked(
        &mut self,
        widget: main_toolbar::ToolbarWidget,
        bounds: gpui::Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use main_toolbar::ToolbarWidget;
        match widget {
            // `GitToolbarWidgetAction`: the Branches popup.
            ToolbarWidget::Vcs => self.show_branches_popup_under(bounds, window, cx),
            ToolbarWidget::Settings => self.show_settings_entry_point(bounds, window, cx),
            ToolbarWidget::RunConfiguration => self.show_run_configurations(bounds, window, cx),
            ToolbarWidget::RunMore => self.show_run_more(bounds, window, cx),
            ToolbarWidget::Project => self.show_project_widget(bounds, window, cx),
            // `SearchEverywhereAction`: the popup on its All tab.
            ToolbarWidget::SearchEverywhere => self.show_search_everywhere("AllTab", window, cx),
        }
    }

    /// `ProjectToolbarWidgetAction`'s popup under the widget, its content lined up with the
    /// widget's (`showUnderneathOf` with the combo's alignment).
    fn show_project_widget(&mut self, bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let open: Vec<PathBuf> = cx
            .try_global::<crate::OpenProjects>()
            .map(|projects| projects.0.iter().map(|project| project.root.clone()).collect())
            .unwrap_or_default();
        let entries = crate::project_widget::entries(&open, window, cx);
        let origin = window.bounds().origin + gpui::point(bounds.left() + main_toolbar::popup_x_offset(cx.theme()), bounds.bottom());
        let popup = jolt_ui::list_popup::PopupWindow::open(
            None,
            entries,
            Default::default(),
            origin,
            window,
            move |id, cx| {
                if id.as_ref() == "OpenFile" {
                    crate::open_project_with_chooser(cx);
                } else if let Some(path) = id.strip_prefix(crate::project_widget::PROJECT_ROW) {
                    crate::open_or_activate(PathBuf::from(path), cx);
                }
            },
            cx,
        );
        self.toolbar_popup = Some(popup);
    }

    /// `ShowQuickDocInfoAction` at the selected editor's caret.
    fn show_documentation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editors = self.editors.read(cx);
        let Some(editor) = editors.active_path().and_then(|path| editors.cached_editor(&self.root.join(path))) else { return };
        self.quick_documentation = crate::documentation_popup::show(&editor, self.root.clone(), window, cx);
    }

    /// `ShowImplementationsAction` and `ShowTypeDefinitionAction` at the selected editor's caret.
    fn show_definition(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let editors = self.editors.read(cx);
        let Some(path) = editors.active_path().map(|path| self.root.join(path)) else { return };
        let Some(editor) = editors.cached_editor(&path) else { return };
        let (servers, editors) = (self.language_servers.clone(), self.editors.downgrade());
        let asked = crate::quick_definition::show(id, &editor, path, self.root.clone(), &servers, editors, window, cx);
        self.quick_definition = Some(asked);
    }

    /// `ViewStructureAction` for the selected editor.
    fn show_file_structure(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.editors.read(cx).active_path().map(|path| self.root.join(path)) else { return };
        let client = self.language_servers.read(cx).clients_of(&path).find(|client| client.finds_file_symbols()).cloned();
        if let Some(client) = client {
            crate::file_structure_popup::show(path, &client, &self.editors, self.root.clone(), window, cx);
        }
    }

    /// `ShowRecentFilesAction`, `ShowRecentlyEditedFilesAction` and `ShowSwitcherForwardAction`.
    fn show_switcher(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        use crate::switcher::{self, ToolItem};
        // The keys held show the Switcher until they are let go; chosen in a menu it stays.
        let held = Some(gpui::Modifiers { shift: false, function: false, ..jolt_ui::popup_window::held_modifiers(window, cx) });
        let held = held.filter(|held| id == "Switcher" && held.modified());
        let forward = !jolt_ui::popup_window::held_modifiers(window, cx).shift;
        if let Some(shown) = self.switcher.clone() {
            return shown.update(cx, |shown, cx| match shown.is_recent() {
                true => shown.toggle_only_edited(cx),
                false => shown.go(forward, cx),
            });
        }
        let problems = self.language_servers.read(cx).project_errors();
        let mut items = self.editors.read(cx).switcher_items(id != "Switcher", &problems, cx);
        let action_id = |id: &str| format!("Activate{}ToolWindow", id.replace(' ', ""));
        items.tools = self
            .tool_windows
            .iter()
            .filter(|tw| tw.on_stripe && self.available(tw))
            .map(|tw| ToolItem {
                id: tw.id,
                title: tw.title.clone(),
                icon: tw.small_icon,
                shortcut: jolt_ui::popup_menu::ActionShortcuts::text(&action_id(tw.id), cx),
                mnemonic: None,
            })
            .collect();
        // `ActivateToolWindowAction.getMnemonicForToolWindow`: the digit of its shortcut.
        let digit = |id: &str| {
            let stroke = |key: char| gpui::Keystroke {
                modifiers: if cfg!(target_os = "macos") { gpui::Modifiers::command() } else { gpui::Modifiers::alt() },
                key: key.to_string(),
                key_char: None,
            };
            let action = action_id(id);
            ('0'..='9').find(|&key| jolt_ui::popup_menu::ActionKeystrokes::matches(&action, &stroke(key), cx))
        };
        switcher::assign_mnemonics(&mut items.tools, digit);
        let popup = switcher::show(self.root.clone(), items, id == "RecentChangedFiles", held, forward, window, cx);
        cx.subscribe_in(&popup, window, |this, _, event, window, cx| this.switcher_chose(event, window, cx)).detach();
        self.switcher = Some(popup);
    }

    fn show_recent_locations(&mut self, only_edited: bool, window: &mut Window, cx: &mut Context<Self>) {
        use crate::recent_locations::{self, RecentLocationsEvent};
        if self.recent_locations.is_some() {
            return;
        }
        let (area, servers) = (self.editors.downgrade(), self.language_servers.downgrade());
        let popup = recent_locations::show(self.root.clone(), area, servers, only_edited, window, cx);
        cx.subscribe_in(&popup, window, |this, _, event, window, cx| match event {
            RecentLocationsEvent::Closed => {
                // Kept until what was chosen, which it tells next, has arrived.
                let popup = this.recent_locations.take();
                cx.defer(move |_| drop(popup));
            }
            RecentLocationsEvent::Go(places) => {
                let places = places.clone();
                this.editors.update(cx, |editors, cx| editors.go_to_places(places, window, cx));
            }
        })
        .detach();
        self.recent_locations = Some(popup);
    }

    fn switcher_chose(&mut self, event: &crate::switcher::SwitcherEvent, window: &mut Window, cx: &mut Context<Self>) {
        use crate::switcher::SwitcherEvent;
        match event {
            SwitcherEvent::Closed => {
                // Kept until what was chosen, which it tells next, has arrived.
                let popup = self.switcher.take();
                cx.defer(move |_| drop(popup));
            }
            SwitcherEvent::Open(paths, open) => {
                let (paths, open) = (paths.clone(), *open);
                self.editors.update(cx, |editors, cx| editors.open_from_switcher(paths, open, window, cx));
            }
            SwitcherEvent::ShowTool(id) => self.show_tool_window(id, window, cx),
            SwitcherEvent::HideTool(id) => {
                if self.tool_windows.iter().any(|tw| tw.id == *id && tw.visible) {
                    self.hide_tool_window(id, window, cx);
                }
            }
            SwitcherEvent::CloseFile(path, edited) => {
                self.editors.update(cx, |editors, cx| editors.close_recent(path, *edited, window, cx));
            }
            SwitcherEvent::Locations(edited) => self.show_recent_locations(*edited, window, cx),
            SwitcherEvent::FindFile(text) => {
                self.search_everywhere_for("FileSearchEverywhereContributor", Some(text.clone()), window, cx);
            }
        }
    }

    pub(crate) fn show_search_everywhere(&mut self, tab: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.search_everywhere_for(tab, None, window, cx);
    }

    /// Shows Search Everywhere with `text`, or with the editor's selection.
    fn search_everywhere_for(&mut self, tab: &str, text: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        let on_choice: crate::search_everywhere::OnChoice = std::rc::Rc::new(move |choice, cx| {
            cx.update_window(handle, |_, window, cx| {
                workbench.update(cx, |this, cx| this.search_everywhere_chose(choice, window, cx)).ok();
            })
            .ok();
        });
        self.update_search_context(window, cx);
        let (source, model, initial) = self.editors.read(cx).search_everywhere(cx);
        let area = self.editors.downgrade();
        let servers = self.language_servers.downgrade();
        crate::search_everywhere::show(tab, text.or(initial), source, servers, model, area, on_choice, window, cx);
    }

    fn side_button_pressed(&mut self, event: &gpui::MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let actions = jolt_ui::popup_menu::ActionClicks::actions(event.modifiers, event.button, event.click_count as u8, cx);
        if let Some(id) = actions.into_iter().next() {
            window.dispatch_action(Box::new(jolt_ui::PerformAction { id: id.into() }), cx);
        }
    }

    /// Has Search Everywhere's actions see this window as it is now.
    fn update_search_context(&self, window: &Window, cx: &mut Context<Self>) {
        let context = crate::main_menu::SearchContext {
            editor: self.editors.read(cx).edit_menu_state(window, cx),
            project_view: self.project_view.read(cx).toggles(cx),
        };
        crate::main_menu::set_search_context(context, cx);
    }

    fn search_everywhere_chose(&mut self, choice: crate::search_everywhere::Choice, window: &mut Window, cx: &mut Context<Self>) {
        use crate::search_everywhere::{Choice, Place};
        match choice {
            Choice::Open { path, place, split } => self.editors.update(cx, |editors, cx| {
                let offset = match place {
                    Place::AsItWas => None,
                    Place::Offset(offset) => Some(offset),
                    Place::Line(line, column) => editors.document_editor(&path, None, window, cx).map(|editor| {
                        let document = editor.read(cx).document().clone();
                        let line = line.min(document.line_count().saturating_sub(1));
                        document.char_index(line, column.min(document.line_len(line)))
                    }),
                    Place::Position(position) => editors
                        .document_editor(&path, None, window, cx)
                        .and_then(|editor| jolt_lsp::to_offset(editor.read(cx).document().rope(), position)),
                };
                match offset {
                    _ if split => editors.open_in_right_split(path, offset, window, cx),
                    Some(offset) => editors.navigate_to(path, offset, true, window, cx),
                    None => editors.open(path, window, cx),
                }
            }),
            Choice::Select(folder) => self.select_in_project(&folder, window, cx),
            Choice::AssignShortcut(id) => jolt_settings::keymap::assign_shortcut(&id, window, cx),
            Choice::Perform(id) => {
                window.dispatch_action(Box::new(jolt_ui::PerformAction { id }), cx);
                // The popup stays open for a toggle, and shows its new state: that after the action,
                // which is dispatched deferred, and after what observes its change.
                cx.defer_in(window, |_, window, cx| {
                    cx.defer_in(window, |this, window, cx| this.update_search_context(window, cx));
                });
            }
            Choice::FindInFiles(query) => self.editors.update(cx, |editors, cx| editors.find_text(query, window, cx)),
            // `UsageViewPresentation.isOpenInNewTab` is on.
            Choice::ShowResults(results) => {
                self.usage_views.update(cx, |views, cx| views.find(crate::usage_view::UsageSearch::Everywhere(results), true, window, cx))
            }
            Choice::Options(model) => self.editors.update(cx, |editors, _| editors.take_find_options(&model)),
        }
        cx.notify();
    }

    /// `PsiDirectory.navigate`: selects the folder in the Project tool window.
    fn select_in_project(&mut self, folder: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.show_tool_window("Project", window, cx);
        self.project_view.update(cx, |view, cx| view.select(folder, cx));
    }

    /// Where a popup under a toolbar button shows, on the screen
    /// (`AbstractPopup.defaultPointUnderneathOf`: 2 to the right of its bottom left; buttons don't
    /// align their popups by content).
    fn under_button(bounds: gpui::Bounds<Pixels>, window: &Window) -> gpui::Point<Pixels> {
        const DEFAULT_OFFSET_X: f32 = 2.;
        window.bounds().origin + gpui::point(bounds.left() + px(DEFAULT_OFFSET_X), bounds.bottom())
    }

    /// `SettingsEntryPointAction`: its update actions, the settings entry point's group, then the
    /// main toolbar's customization; Settings and Theme run so far.
    fn show_settings_entry_point(&mut self, bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use jolt_ui::popup_menu::{ActionGroups, MenuEntry, MenuItem};
        let mut entries = ActionGroups::entries("UpdateEntryPointGroup", cx);
        entries.push(MenuEntry::Separator);
        let mut settings = ActionGroups::entries("SettingsEntryPointGroup", cx);
        for entry in &mut settings {
            let MenuEntry::Item(item) = entry else { continue };
            match item.id.as_ref() {
                // `ShowSettingsAction`: `CommonBundle.settingsAction` and `AllIcons.General.Settings`.
                "ShowSettings" => {
                    item.text = "Settings".into();
                    item.icon = jolt_icons::action_icon("AllIcons.General.Settings")
                        .map_or(jolt_ui::popup_menu::MenuIcon::None, |path| jolt_ui::popup_menu::MenuIcon::Path(path.into()));
                }
                // `RunAnythingAction.computeModifierShortcutText`: its double Ctrl gesture.
                "RunAnything" => item.shortcut = Some("\u{2303}\u{2303}".into()),
                _ => {}
            }
            // `SettingsEntryPointGroup.postProcessVisibleChildren`: an ellipsis after each text.
            if !(item.text.ends_with("...") || item.text.ends_with('\u{2026}')) {
                item.text = format!("{}\u{2026}", item.text).into();
            }
        }
        entries.extend(settings);
        entries.push(MenuEntry::Separator);
        // `CustomizeMainToolbarGroup`, a popup group (`group.CustomizeMainToolbarGroup.text`).
        let customize = ActionGroups::entries("CustomizeMainToolbarGroup", cx);
        entries.push(MenuEntry::Item(MenuItem {
            submenu: Some(customize),
            ..MenuItem::new("CustomizeMainToolbarGroup", "Customize Main Toolbar")
        }));
        // `SmartUpdateAction` hides itself without an update to make, and Backup and Sync needs a
        // JetBrains account service, which Jolt leaves out.
        entries.retain(
            |entry| !matches!(entry, MenuEntry::Item(item) if matches!(item.id.as_ref(), "smart.update" | "SettingsSyncStatusAction")),
        );
        for entry in &mut entries {
            if let MenuEntry::Item(item) = entry {
                // `QuickChangeLookAndFeel.isEnabled`: not while the theme follows the OS.
                item.set_enabled(match item.id.as_ref() {
                    "ShowSettings" => true,
                    "ChangeLaf" => !jolt_settings::ThemeSync::get(cx).enabled,
                    _ => false,
                });
                // The rest (Keymap, View Mode, Plugins, Run Anything and the others) aren't ported.
                item.unported = !matches!(item.id.as_ref(), "ShowSettings" | "ChangeLaf");
            }
        }
        let entries = jolt_ui::list_popup::trim_separators(jolt_ui::list_popup::from_menu(entries));
        let project = (self.toolbar.project_name.clone(), self.root.clone());
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        let popup = jolt_ui::list_popup::PopupWindow::open(
            None,
            entries,
            Default::default(),
            Self::under_button(bounds, window),
            window,
            move |id, cx| match id.as_ref() {
                "ShowSettings" => jolt_settings::open(Some(project), cx),
                "ChangeLaf" => {
                    cx.update_window(handle, |_, window, cx| {
                        workbench.update(cx, |this, cx| this.show_theme_switcher(window, cx)).ok();
                    })
                    .ok();
                }
                _ => {}
            },
            cx,
        );
        self.toolbar_popup = Some(popup);
    }

    /// The run widget's popups' least width (`MINIMAL_POPUP_WIDTH`, `setMinimumSize`).
    fn run_widget_popup_style() -> jolt_ui::list_popup::ListStyle {
        const MINIMAL_POPUP_WIDTH: f32 = 310.;
        jolt_ui::list_popup::ListStyle { min_width: MINIMAL_POPUP_WIDTH, ..Default::default() }
    }

    /// `RunConfigurationsActionGroup` with no configurations: Current File, then Edit
    /// Configurations (not ported yet, so disabled).
    fn show_run_configurations(&mut self, bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use jolt_ui::list_popup::{ListEntry, ListItem};
        let entries = vec![
            // Running isn't ported.
            ListEntry::Item(ListItem { unported: true, ..ListItem::new("RunConfiguration.CurrentFile", "Current File") }),
            ListEntry::Separator,
            ListEntry::Item(ListItem {
                enabled: false,
                unported: true,
                ..ListItem::new("editRunConfigurations", "Edit Configurations\u{2026}")
            }),
        ];
        let popup = jolt_ui::list_popup::PopupWindow::open(
            None,
            entries,
            Self::run_widget_popup_style(),
            Self::under_button(bounds, window),
            window,
            |_, _| {},
            cx,
        );
        self.toolbar_popup = Some(popup);
    }

    /// The run widget's More Actions with none to show: `ActionStepBuilder.buildGroup`'s filler
    /// (`Utils.EMPTY_MENU_FILLER`, "Nothing here"), an item that does nothing.
    fn show_run_more(&mut self, bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let entries = jolt_ui::list_popup::empty_menu();
        let popup = jolt_ui::list_popup::PopupWindow::open(
            None,
            entries,
            Self::run_widget_popup_style(),
            Self::under_button(bounds, window),
            window,
            |_, _| {},
            cx,
        );
        self.toolbar_popup = Some(popup);
    }

    /// `QuickChangeLookAndFeel`: the shown themes in their groups, numbered, the current one
    /// selected, centered in the window (`showCenteredInCurrentWindow`). Moving the selection
    /// switches to its theme half a second later (`ide.instant.theme.switch`); choosing keeps it,
    /// and closing the popup otherwise goes back to the theme it opened with.
    fn show_theme_switcher(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use jolt_ui::list_popup::{ListEntry, ListItem, ListPopup, ListStyle, PopupWindow};
        /// `QuickChangeLookAndFeelService.switchAlarm`'s delay.
        const SWITCH_DELAY: std::time::Duration = std::time::Duration::from_millis(500);
        let initial = cx.theme().id().to_owned();
        let mut entries = Vec::new();
        for group in jolt_theme::shown_themes(jolt_theme::Os::current()) {
            if !entries.is_empty() {
                entries.push(ListEntry::Separator);
            }
            entries.extend(group.into_iter().map(|theme| ListEntry::Item(ListItem::new(theme.id, theme.name))));
        }
        // `ShowPluginsWithSearchOptionAction` ("laf.action.install.theme"): no plugins to get yet.
        entries.push(ListEntry::Separator);
        entries.push(ListEntry::Item(ListItem {
            enabled: false,
            unported: true,
            ..ListItem::new("InstallTheme", "Get More Themes\u{2026}")
        }));
        let generation = std::rc::Rc::new(std::cell::Cell::new(0u64));
        let pending = generation.clone();
        let popup = cx.new(|cx| {
            ListPopup::new(Some("Theme".into()), entries, cx)
                .with_style(ListStyle { numbering: true, ..Default::default() })
                .with_selected(&initial)
                .with_on_select(move |id, cx| {
                    let id = id.to_string();
                    let ticket = pending.get() + 1;
                    pending.set(ticket);
                    let pending = pending.clone();
                    cx.spawn(async move |cx| {
                        cx.background_executor().timer(SWITCH_DELAY).await;
                        cx.update(|cx| {
                            if pending.get() == ticket && cx.theme().id() != id {
                                switch_theme(&id, cx);
                            }
                        })
                    })
                    .detach();
                })
        });
        // `AbstractPopup.getCenterOf` with `getPreferredContentSize`: the content measured with the
        // popup's border, which the platform's rounded frame replaces once it shows, centered in
        // whole pixels (`StartupUiUtil.getCenterPoint`).
        let size = popup.read(cx).size_for_window(window, cx);
        // `PopupBorder`: `JBUI.CurrentTheme.Popup.borderWidth`.
        let border = cx.theme().int("Popup.borderWidth", 1) as f32;
        let frame = window.bounds();
        let center = |frame: f32, content: f32| ((frame as i32 - (content + 2. * border) as i32) / 2) as f32;
        let origin = frame.origin
            + gpui::point(px(center(f32::from(frame.size.width), size.width)), px(center(f32::from(frame.size.height), size.height)));
        let popup = PopupWindow::open_popup(
            popup,
            origin,
            window,
            move |chosen, cx| {
                // No switch still waiting goes ahead.
                generation.set(generation.get() + 1);
                let theme = chosen.map_or(initial, |id| id.to_string());
                if cx.theme().id() != theme {
                    switch_theme(&theme, cx);
                }
            },
            cx,
        );
        self.toolbar_popup = Some(popup);
    }

    fn show_branches_popup_under(&mut self, widget: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = jolt_git::Repository::discover(&self.root) else { return };
        let position = gpui::point(widget.left() + main_toolbar::popup_x_offset(cx.theme()), widget.bottom());
        crate::branches_popup::BranchesPopup::show(repository, self.root.clone(), cx.weak_entity(), Some(position), window, cx);
    }

    /// `GitConfigureRemotesAction`: the Git Remotes dialog, whose only button is OK.
    fn configure_remotes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = jolt_git::Repository::discover(&self.root) else { return };
        let workbench = cx.weak_entity();
        let on_changed: std::rc::Rc<dyn Fn(&mut App)> = std::rc::Rc::new(move |cx| {
            workbench.update(cx, |this, cx| this.refresh_vcs(cx)).ok();
        });
        let project_window = window.window_handle();
        let content = cx.new(|cx| crate::remotes_dialog::RemotesDialog::new(&repository, project_window, on_changed, window, cx));
        let content_size = content.read(cx).preferred_size(cx);
        let focus = content.read(cx).focus(cx);
        let options = jolt_ui::dialog::DialogOptions {
            content_border: true,
            south_additional: None,
            do_not_ask: None,
            left_buttons: Vec::new(),
            pack: None,
            title: "Git Remotes".into(),
            content: content.into(),
            content_size,
            // The decorator around the table's scroll pane, at their minimum.
            content_min_size: Some(jolt_ui::toolbar_decorator::ToolbarDecorator::minimum_size(
                jolt_ui::table::Table::scroll_pane_minimum_size(),
            )),
            buttons: vec![jolt_ui::dialog::DialogButton::default("OK")],
            help: false,
            focus: Some(focus),
            error: None,
            before_close: None,
        };
        jolt_ui::dialog::DialogWrapper::open(options, window, |_, _| {}, cx);
    }

    /// `GitResetHead`: the Reset Head dialog, then `git reset`, a failure reported; the views read
    /// the repository again.
    fn reset_head(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = jolt_git::Repository::discover(&self.root) else { return };
        let content = cx.new(|cx| crate::reset_dialog::ResetDialog::new(&repository, cx));
        let content_size = content.read(cx).preferred_size(window, cx);
        let focus = content.read(cx).focus(cx);
        let result = content.clone();
        let options = jolt_ui::dialog::DialogOptions {
            content_border: true,
            south_additional: None,
            do_not_ask: None,
            left_buttons: Vec::new(),
            pack: None,
            title: "Reset Head".into(),
            content: content.into(),
            content_size,
            content_min_size: None,
            // `validateFields` sets its error and enables Reset again at once: Reset stays enabled.
            buttons: vec![jolt_ui::dialog::DialogButton::new("Cancel"), jolt_ui::dialog::DialogButton::default("Reset")],
            help: true,
            focus: Some(focus),
            error: None,
            before_close: None,
        };
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |closed, cx| {
                if closed != jolt_ui::dialog::DialogResult::Button(1) {
                    return;
                }
                let (mode, commit) = result.read(cx).request(cx);
                let task = {
                    let repository = repository.clone();
                    cx.background_spawn(async move { repository.reset_head(mode, &commit) })
                };
                cx.spawn(async move |cx| {
                    let result = task.await;
                    cx.update(|cx| {
                        if let Err(error) = result {
                            cx.update_window(handle, |_, window, cx| {
                                notify_error(window, "git.reset.failed", "Resetting HEAD\u{2026}", &error.html(), cx)
                            })
                            .ok();
                        }
                        workbench.update(cx, |this, cx| this.refresh_branch(cx)).ok();
                    });
                })
                .detach();
            },
            cx,
        );
    }

    /// `GitTag`: the Tag dialog, then `git tag` (`GitTagDialog.runAction`), reported as it reports.
    fn tag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = jolt_git::Repository::discover(&self.root) else { return };
        let content = cx.new(|cx| crate::tag_dialog::TagDialog::new(&repository, window, cx));
        let content_size = content.read(cx).preferred_size(window, cx);
        let focus = content.read(cx).focus(cx);
        let (error, enabled, result) = (content.downgrade(), content.downgrade(), content.clone());
        let options = jolt_ui::dialog::DialogOptions {
            content_border: true,
            south_additional: None,
            do_not_ask: None,
            left_buttons: Vec::new(),
            pack: None,
            title: "Tag".into(),
            content: content.into(),
            content_size,
            content_min_size: None,
            buttons: vec![
                jolt_ui::dialog::DialogButton::new("Cancel"),
                jolt_ui::dialog::DialogButton::default("Create Tag")
                    .enabled_when(move |cx| enabled.upgrade().is_some_and(|dialog| dialog.read(cx).status(cx).1)),
            ],
            help: true,
            focus: Some(focus),
            // `setErrorText`.
            error: Some(std::rc::Rc::new(move |cx| error.upgrade().and_then(|dialog| dialog.read(cx).status(cx).0))),
            before_close: None,
        };
        let handle = window.window_handle();
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |closed, cx| {
                if closed != jolt_ui::dialog::DialogResult::Button(1) {
                    return;
                }
                let request = result.read(cx).request(cx);
                let task = {
                    let repository = repository.clone();
                    let (name, force, object, message) = (request.name.clone(), request.force, request.object, request.message);
                    cx.background_spawn(async move { repository.create_tag(&name, force, &message, &object) })
                };
                let name = request.name;
                cx.spawn(async move |cx| {
                    let result = task.await;
                    cx.update(|cx| {
                        cx.update_window(handle, |_, window, cx| match result {
                            Ok(()) => notify_success(window, "git.tag.created", &name, &format!("Created tag {name} successfully."), cx),
                            Err(error) => notify_error(window, "git.tag.not.created", "Could not create tag", &error.html(), cx),
                        })
                        .ok();
                    });
                })
                .detach();
            },
            cx,
        );
    }

    /// `GitCheckoutFromInputAction`: the reference asked for (`GitRefDialog`), then checked out
    /// with HEAD detached.
    fn checkout_revision(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = jolt_git::Repository::discover(&self.root) else { return };
        let message = "Enter reference (branch, tag) name or commit hash:";
        let content = cx.new(|cx| crate::ref_dialog::RefDialog::new(message, window, cx));
        let content_size = content.read(cx).preferred_size(window, cx);
        let focus = content.read(cx).focus(cx);
        let result = content.clone();
        let options = jolt_ui::dialog::DialogOptions {
            content_border: true,
            south_additional: None,
            do_not_ask: None,
            left_buttons: Vec::new(),
            pack: None,
            title: "Checkout".into(),
            content: content.into(),
            content_size,
            content_min_size: None,
            buttons: vec![jolt_ui::dialog::DialogButton::new("Cancel"), jolt_ui::dialog::DialogButton::default("OK")],
            help: false,
            focus: Some(focus),
            error: None,
            before_close: None,
        };
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |closed, cx| {
                if closed != jolt_ui::dialog::DialogResult::Button(1) {
                    return;
                }
                let reference = result.read(cx).reference(cx);
                let action = crate::branch_actions::BranchAction::CheckoutDetached(reference);
                crate::branch_actions::run(repository.clone(), action, handle, workbench.clone(), cx);
            },
            cx,
        );
    }

    /// `GitRenameBranchAction`: the branch dialog in its rename mode, then the rename.
    pub(crate) fn rename_branch(
        &mut self,
        repository: jolt_git::Repository,
        branch: String,
        has_upstream: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let refs = repository.refs().unwrap_or_default();
        let mode = crate::new_branch_dialog::Mode::Rename { has_upstream };
        let content = cx.new(|cx| crate::new_branch_dialog::NewBranchDialog::new(&branch, &refs, mode, window, cx));
        let content_size = content.update(cx, |dialog, cx| dialog.preferred_size(window, cx));
        let focus = content.read(cx).focus(cx);
        let (valid, apply, result) = (content.downgrade(), content.clone(), content.clone());
        let options = jolt_ui::dialog::DialogOptions {
            content_border: true,
            south_additional: None,
            do_not_ask: None,
            left_buttons: Vec::new(),
            pack: None,
            title: format!("Rename Branch {branch}").into(),
            content: content.into(),
            content_size,
            content_min_size: None,
            buttons: vec![
                jolt_ui::dialog::DialogButton::new("Cancel"),
                jolt_ui::dialog::DialogButton::default("Rename").enabled_when(move |cx| {
                    valid.upgrade().is_some_and(|dialog| dialog.read(cx).validation(cx).is_none_or(|validation| validation.warning))
                }),
            ],
            help: false,
            focus: Some(focus),
            error: None,
            before_close: Some(std::rc::Rc::new(move |closed, _, cx| {
                closed != jolt_ui::dialog::DialogResult::Button(1) || apply.update(cx, |dialog, cx| dialog.apply(cx))
            })),
        };
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |closed, cx| {
                if closed != jolt_ui::dialog::DialogResult::Button(1) {
                    return;
                }
                let dialog = result.read(cx);
                let action = crate::branch_actions::BranchAction::Rename {
                    old: branch.clone(),
                    new: dialog.name(cx),
                    unset_upstream: dialog.unset_upstream(),
                };
                crate::branch_actions::run(repository.clone(), action, handle, workbench.clone(), cx);
            },
            cx,
        );
    }

    /// `createOrCheckoutNewBranch`: the Create New Branch dialog, then the branch made from
    /// `start` and checked out as the dialog chose.
    pub(crate) fn new_branch_from(
        &mut self,
        repository: jolt_git::Repository,
        start: String,
        title: SharedString,
        initial: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let refs = repository.refs().unwrap_or_default();
        let mode = crate::new_branch_dialog::Mode::Create;
        let content = cx.new(|cx| crate::new_branch_dialog::NewBranchDialog::new(&initial, &refs, mode, window, cx));
        let content_size = content.update(cx, |dialog, cx| dialog.preferred_size(window, cx));
        let focus = content.read(cx).focus(cx);
        let (valid, apply, result) = (content.downgrade(), content.clone(), content.clone());
        let options = jolt_ui::dialog::DialogOptions {
            content_border: true,
            south_additional: None,
            do_not_ask: None,
            left_buttons: Vec::new(),
            pack: None,
            title,
            content: content.into(),
            content_size,
            content_min_size: None,
            buttons: vec![
                jolt_ui::dialog::DialogButton::new("Cancel"),
                // `DialogWrapper.updateErrorInfo`: Create waits for an error to be fixed.
                jolt_ui::dialog::DialogButton::default("Create").enabled_when(move |cx| {
                    valid.upgrade().is_some_and(|dialog| dialog.read(cx).validation(cx).is_none_or(|validation| validation.warning))
                }),
            ],
            help: false,
            focus: Some(focus),
            error: None,
            before_close: Some(std::rc::Rc::new(move |closed, _, cx| {
                closed != jolt_ui::dialog::DialogResult::Button(1) || apply.update(cx, |dialog, cx| dialog.apply(cx))
            })),
        };
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |closed, cx| {
                if closed != jolt_ui::dialog::DialogResult::Button(1) {
                    return;
                }
                let dialog = result.read(cx);
                let (name, checkout, reset) = (dialog.name(cx), dialog.checkout(), dialog.overwrite());
                cx.update_window(handle, |_, window, cx| {
                    workbench.update(cx, |this, cx| this.branch_from(repository, refs, name, start, checkout, reset, window, cx)).ok();
                })
                .ok();
            },
            cx,
        );
    }

    /// `GitBranchCheckoutOperation.perform` from `start`: a branch of that name with commits
    /// `start` lacks is asked about first (`checkLocalHasMoreCommits`).
    #[allow(clippy::too_many_arguments)]
    fn branch_from(
        &mut self,
        repository: jolt_git::Repository,
        refs: Vec<jolt_git::Ref>,
        name: String,
        start: String,
        checkout: bool,
        reset: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start_point = start.as_str();
        let local = refs.iter().find(|r| r.kind == jolt_git::RefKind::LocalBranch && crate::new_branch_dialog::same_branch(&r.name, &name));
        let has_more = local.is_some_and(|local| repository.has_commits_beyond(start_point, &local.name));
        if !has_more {
            let operation = match (checkout, reset) {
                (true, _) => BranchOperation::CheckoutNew { reset },
                (false, force) => BranchOperation::Create { force },
            };
            self.run_branch_operation(repository, name, start, operation, window, cx);
            return;
        }
        // `performCheckout`/`performCreate`'s questions: Git's options, then IdeBundle's `&Cancel`;
        // with no icon, `AlertMessagesManager.getIcon` gives the information one.
        let (message, options, operations): (String, Vec<SharedString>, Vec<BranchOperation>) = match (checkout, reset) {
            (true, true) => (
                format!(
                    "Local branch '{name}' has commits that do not exist in '{start_point}'. Rebase '{name}' onto '{start_point}', or drop local commits?"
                ),
                vec!["Rebase onto Remote".into(), "Drop Local Commits".into(), "&Cancel".into()],
                vec![BranchOperation::Rebase, BranchOperation::CheckoutNew { reset: true }],
            ),
            (true, false) => (
                format!(
                    "Local branch '{name}' has commits that do not exist in '{start_point}'. Rebase '{name}' onto '{start_point}', or checkout '{name}'?"
                ),
                vec!["Rebase onto Remote".into(), "Checkout Local Branch".into(), "&Cancel".into()],
                vec![BranchOperation::Rebase, BranchOperation::CheckoutExisting],
            ),
            (false, true) => (
                format!("Local branch '{name}' has commits that do not exist in '{start_point}'. Do you want to drop local commits?"),
                vec!["Drop Local Commits".into(), "&Cancel".into()],
                vec![BranchOperation::Create { force: true }],
            ),
            (false, false) => (
                format!(
                    "Local branch '{name}' has commits that do not exist in '{start_point}'. Do you want to create a branch in other repositories?"
                ),
                vec!["Create".into(), "&Cancel".into()],
                vec![BranchOperation::Create { force: false }],
            ),
        };
        let alert = jolt_ui::alert_dialog::AlertOptions {
            do_not_ask: None,
            help: false,
            title: format!("Checkout {start_point}").into(),
            message: message.into(),
            options,
            default: 0,
            icon: jolt_ui::alert_dialog::AlertIcon::Information,
        };
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        jolt_ui::alert_dialog::AlertDialog::show(
            alert,
            window,
            move |choice, cx| {
                let Some(operation) = choice.and_then(|choice| operations.get(choice).copied()) else { return };
                cx.update_window(handle, |_, window, cx| {
                    workbench.update(cx, |this, cx| this.run_branch_operation(repository, name, start.clone(), operation, window, cx)).ok();
                })
                .ok();
            },
            cx,
        );
    }

    /// Runs a branch operation in the background (`GitBranchWorker`), then reports it as
    /// `GitBranchOperation` does and reloads the views.
    fn run_branch_operation(
        &mut self,
        repository: jolt_git::Repository,
        name: String,
        start: String,
        operation: BranchOperation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let task = {
            let (name, start) = (name.clone(), start.clone());
            cx.background_spawn(async move {
                match operation {
                    BranchOperation::CheckoutNew { reset } => repository.checkout_new_branch(&name, &start, reset),
                    BranchOperation::CheckoutExisting => repository.checkout(&name),
                    BranchOperation::Create { force } => repository.create_branch(&name, &start, force),
                    BranchOperation::Rebase => repository.rebase(&start, &name),
                }
            })
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                let code = |text: &str| format!("<code>{text}</code>");
                match (operation, result) {
                    // `GitCheckoutOperation.getSuccessMessage`.
                    (BranchOperation::CheckoutNew { .. }, Ok(())) => notify_success(
                        window,
                        "git.branch.operation.success",
                        "",
                        &format!("Checked out new branch {} from {}", code(&name), code(&start)),
                        cx,
                    ),
                    (BranchOperation::CheckoutExisting, Ok(())) => {
                        notify_success(window, "git.branch.operation.success", "", &format!("Checked out {}", code(&name)), cx)
                    }
                    // `GitCreateBranchOperation.getSuccessMessage`.
                    (BranchOperation::Create { .. }, Ok(())) => {
                        notify_success(window, "git.branch.operation.success", "", &format!("Branch {} was created", code(&name)), cx)
                    }
                    // `GitRebaseProcess.notifySuccess`: `notifyMinorInfo`, a frame balloon.
                    (BranchOperation::Rebase, Ok(())) => {
                        let mut notification = Notification::new(
                            crate::git_operations::VCS_NOTIFICATIONS,
                            "Rebase successful",
                            format!("Checked out {name} and rebased it on {start}"),
                            jolt_ui::notification_balloon::NotificationType::Information,
                        );
                        notification.display_id = Some("git.rebase.successful".into());
                        notify(window, notification, cx);
                    }
                    (BranchOperation::Create { .. }, Err(error)) => notify_error(
                        window,
                        "git.branch.operation.error",
                        &format!("Could not create new branch {name}"),
                        &error.html(),
                        cx,
                    ),
                    (BranchOperation::Rebase, Err(error)) => notify_error(window, "git.rebase.failed", "Rebase failed", &error.html(), cx),
                    (_, Err(error)) => {
                        notify_error(window, "git.branch.operation.error", &format!("Could not checkout {start}"), &error.html(), cx)
                    }
                }
                this.refresh_branch(cx);
            })
            .ok();
        })
        .detach();
    }

    /// `GitStash`: the Stash dialog, then `git stash push` in the background
    /// (`GitStashOperations.runStashInBackground`), reported and the views reloaded.
    fn stash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = jolt_git::Repository::discover(&self.root) else { return };
        let branch = repository.current_branch();
        let root = repository.root().to_path_buf();
        let content = cx.new(|cx| crate::stash_dialog::StashDialog::new(&root, branch, window, cx));
        let content_size = content.update(cx, |dialog, cx| dialog.preferred_size(window, cx));
        let focus = content.read(cx).focus(cx);
        let result = content.clone();
        let options = jolt_ui::dialog::DialogOptions {
            content_border: true,
            south_additional: None,
            do_not_ask: None,
            left_buttons: Vec::new(),
            pack: None,
            title: "Stash".into(),
            content: content.into(),
            content_size,
            content_min_size: None,
            buttons: vec![jolt_ui::dialog::DialogButton::new("Cancel"), jolt_ui::dialog::DialogButton::default("Create Stash")],
            help: true,
            focus: Some(focus),
            error: None,
            before_close: None,
        };
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |closed, cx| {
                if closed != jolt_ui::dialog::DialogResult::Button(1) {
                    return;
                }
                let dialog = result.read(cx);
                let (message, keep_index, include_untracked) = (dialog.message(cx), dialog.keep_index(), dialog.include_untracked());
                let root_name = repository.root().file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                let task = cx.background_spawn(async move { repository.stash_push(keep_index, include_untracked, &message) });
                cx.spawn(async move |cx| {
                    let result = task.await;
                    cx.update_window(handle, |_, window, cx| {
                        match result {
                            // `showSuccessNotification`: `notifyMinorInfo`, untitled.
                            Ok(()) => {
                                let mut notification = Notification::new(
                                    crate::git_operations::VCS_NOTIFICATIONS,
                                    "",
                                    "Files stashed successfully",
                                    jolt_ui::notification_balloon::NotificationType::Information,
                                );
                                notification.display_id = Some("git.stash.successful".into());
                                notify(window, notification, cx);
                            }
                            Err(error) => {
                                notify_error(window, "git.stash.failed", &format!("Failed to stash '{root_name}'"), &error.html(), cx)
                            }
                        }
                        workbench
                            .update(cx, |this, cx| {
                                this.log_view.update(cx, |log, cx| log.refresh(cx));
                                this.commit_view.update(cx, |view, cx| view.refresh(cx));
                            })
                            .ok();
                    })
                    .ok();
                })
                .detach();
            },
            cx,
        );
    }

    /// `VcsPushAction`: the Push dialog for the project's repository (`VcsPushDialog`); Push, or
    /// its Force Push option, pushes in the background (`GitPushOperation`) and reports the result
    /// (`GitPushResultNotification`).
    fn push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.push_branch(None, window, cx);
    }

    /// The Push dialog for `source`, or the current branch (`GitPushBranchAction`, `VcsPushAction`).
    pub(crate) fn push_branch(&mut self, source: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = jolt_git::Repository::discover(&self.root) else { return };
        // `DvcsUtil.getShortRepositoryName`: the root's path in the project, or its folder's name.
        let name = repository
            .root()
            .strip_prefix(&self.root)
            .ok()
            .filter(|path| !path.as_os_str().is_empty())
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| repository.root().file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default());
        let root = self.root.clone();
        let content = cx.new(|cx| crate::push_dialog::PushDialog::new(repository.clone(), root, source, window, cx));
        let content_size = content.read(cx).preferred_size();
        let options_width = content.read(cx).options_width(window, cx);
        let focus = content.read(cx).focus(cx);
        let (allowed, force_allowed, options) = (content.clone(), content.clone(), content.clone());
        let south_additional = jolt_ui::dialog::SouthAdditional {
            width: options_width,
            render: std::rc::Rc::new(move |_, cx| options.update(cx, |dialog, cx| dialog.render_options(cx))),
        };
        // `ComplexPushAction`: Push, with Force Push behind its arrow; on macOS the default action
        // goes last.
        let push = jolt_ui::dialog::DialogButton::default("Push")
            .enabled_when(move |cx| allowed.read(cx).can_push())
            .option("Force Push", move |cx| force_allowed.read(cx).can_force_push());
        let options = jolt_ui::dialog::DialogOptions {
            content_border: false,
            south_additional: Some(south_additional),
            do_not_ask: None,
            left_buttons: Vec::new(),
            pack: None,
            title: format!("Push Commits to {name}").into(),
            content: content.clone().into(),
            content_size,
            content_min_size: None,
            buttons: vec![jolt_ui::dialog::DialogButton::new("Cancel"), push],
            help: true,
            focus: Some(focus),
            error: None,
            before_close: None,
        };
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |closed, cx| {
                let force = match closed {
                    jolt_ui::dialog::DialogResult::Button(1) => false,
                    jolt_ui::dialog::DialogResult::Option(1, 0) => true,
                    _ => return,
                };
                let Some(request) = content.read(cx).request(cx) else { return };
                crate::push_operation::Push { repository, request: std::sync::Arc::new(request), force, window: handle, workbench }
                    .start(cx);
            },
            cx,
        );
    }

    /// `CommonUpdateProjectAction`: the Update Project dialog, unless it was told not to show, then
    /// the update with the method it picked.
    fn update_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = jolt_git::Repository::discover(&self.root) else { return };
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        let method = crate::update_process::UpdateMethod::saved(cx);
        if !crate::update_project::show_options(&self.root) {
            run_update(repository, method, handle, workbench, cx);
            return;
        }
        let content = cx.new(|_| crate::update_project::UpdateProjectDialog::new(method));
        let content_size = content.update(cx, |dialog, cx| dialog.preferred_size(window, cx));
        let checked = std::rc::Rc::new(std::cell::Cell::new(false));
        let options = jolt_ui::dialog::DialogOptions {
            content_border: true,
            south_additional: None,
            // `UpdateOptionsDialog.getDoNotShowMessage`.
            do_not_ask: Some(jolt_ui::dialog::DoNotAsk { text: "Don't show again".into(), checked: checked.clone() }),
            // `GitUpdateOptionsDialog.createLeftSideActions`, for a single repository.
            left_buttons: vec![jolt_ui::dialog::DialogButton::new("Reset to the Remote Branch")],
            pack: None,
            title: "Update Project".into(),
            content: content.clone().into(),
            content_size,
            content_min_size: None,
            buttons: vec![jolt_ui::dialog::DialogButton::new("Cancel"), jolt_ui::dialog::DialogButton::default("OK")],
            help: true,
            focus: None,
            error: None,
            before_close: None,
        };
        let root = self.root.clone();
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |closed, cx| match closed {
                // `UpdateOrStatusOptionsDialog.doOKAction`: the panel's method saved, and whether to
                // ask next time (`setToBeShown` on OK).
                jolt_ui::dialog::DialogResult::Button(1) => {
                    let method = content.read(cx).method();
                    method.save(cx);
                    if checked.get() {
                        crate::update_project::set_show_options(&root, false);
                    }
                    run_update(repository, method, handle, workbench, cx);
                }
                jolt_ui::dialog::DialogResult::Left(0) => reset_to_remote(repository, handle, workbench, cx),
                _ => {}
            },
            cx,
        );
    }

    /// `GitPull`: the Pull dialog (`GitPullDialog`), then the pull.
    fn pull(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = jolt_git::Repository::discover(&self.root) else { return };
        let current = repository.current_branch();
        let content = cx.new(|cx| crate::pull_dialog::PullDialog::new(&repository, self.root.clone(), window, cx));
        let content_size = content.read(cx).preferred_size(window, cx);
        content.update(cx, |dialog, cx| dialog.fill(content_size.width, window, cx));
        let focus = content.read(cx).focus(cx);
        let (link, packed, accept) = (content.clone(), content.clone(), content.clone());
        let options = jolt_ui::dialog::DialogOptions {
            content_border: true,
            south_additional: Some(jolt_ui::dialog::SouthAdditional {
                width: crate::pull_dialog::PullDialog::link_width(window, cx),
                render: std::rc::Rc::new(move |window, cx| link.update(cx, |dialog, cx| dialog.render_link(window, cx))),
            }),
            do_not_ask: None,
            left_buttons: Vec::new(),
            pack: Some(jolt_ui::dialog::Follow::Preferred(std::rc::Rc::new(move |cx| {
                gpui::size(content_size.width, packed.read(cx).preferred_height())
            }))),
            // `GitPullDialog.updateTitle`: the local branch it pulls to.
            title: current.map_or_else(|| "Pull".into(), |branch| format!("Pull to {branch}").into()),
            content: content.clone().into(),
            content_size,
            content_min_size: None,
            buttons: vec![jolt_ui::dialog::DialogButton::new("Cancel"), jolt_ui::dialog::DialogButton::default("Pull")],
            help: true,
            focus: Some(focus),
            error: None,
            before_close: Some(std::rc::Rc::new(move |closed, _, cx| {
                closed != jolt_ui::dialog::DialogResult::Button(1) || accept.update(cx, |dialog, cx| dialog.try_accept(cx))
            })),
        };
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |closed, cx| {
                if closed == jolt_ui::dialog::DialogResult::Button(1) {
                    let request = content.read(cx).request(cx);
                    run_pull(repository, request, handle, workbench, cx);
                }
            },
            cx,
        );
    }

    /// `GitMerge`: the Merge dialog (`GitMergeDialog`), then the merge.
    fn merge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = jolt_git::Repository::discover(&self.root) else { return };
        let current = repository.current_branch();
        let content = cx.new(|cx| crate::merge_dialog::MergeDialog::new(&repository, self.root.clone(), window, cx));
        let content_size = content.read(cx).preferred_size(cx);
        content.update(cx, |dialog, cx| dialog.fill(content_size.width, cx));
        let focus = content.read(cx).focus(cx);
        let (link, packed, accept) = (content.clone(), content.clone(), content.clone());
        let options = jolt_ui::dialog::DialogOptions {
            content_border: true,
            south_additional: Some(jolt_ui::dialog::SouthAdditional {
                width: crate::merge_dialog::MergeDialog::link_width(window, cx),
                render: std::rc::Rc::new(move |window, cx| link.update(cx, |dialog, cx| dialog.render_link(window, cx))),
            }),
            do_not_ask: None,
            left_buttons: Vec::new(),
            pack: Some(jolt_ui::dialog::Follow::Preferred(std::rc::Rc::new(move |cx| {
                gpui::size(content_size.width, packed.read(cx).preferred_height(cx))
            }))),
            // `updateDialogTitle`.
            title: current.map_or_else(|| "Merge Changes".into(), |branch| format!("Merge into {branch}").into()),
            content: content.clone().into(),
            content_size,
            content_min_size: None,
            buttons: vec![jolt_ui::dialog::DialogButton::new("Cancel"), jolt_ui::dialog::DialogButton::default("Merge")],
            help: true,
            focus: Some(focus),
            error: None,
            before_close: Some(std::rc::Rc::new(move |closed, _, cx| {
                closed != jolt_ui::dialog::DialogResult::Button(1) || accept.update(cx, |dialog, cx| dialog.try_accept(cx))
            })),
        };
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |closed, cx| {
                if closed == jolt_ui::dialog::DialogResult::Button(1) {
                    let request = content.read(cx).request(cx);
                    run_merge(repository, request, handle, workbench, cx);
                }
            },
            cx,
        );
    }

    /// `GitRebase`: the Rebase dialog, then the rebase (`GitRebaseUtils.rebase`).
    fn rebase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = jolt_git::Repository::discover(&self.root) else { return };
        let content = cx.new(|cx| crate::rebase_dialog::RebaseDialog::new(&repository, self.root.clone(), cx));
        let content_size = content.read(cx).preferred_size();
        let focus = content.read(cx).focus(cx);
        let (link, packed, accept, enabled) = (content.clone(), content.clone(), content.clone(), content.downgrade());
        let options = jolt_ui::dialog::DialogOptions {
            content_border: true,
            south_additional: Some(jolt_ui::dialog::SouthAdditional {
                width: crate::rebase_dialog::RebaseDialog::link_width(window, cx),
                render: std::rc::Rc::new(move |window, cx| link.update(cx, |dialog, cx| dialog.render_link(window, cx))),
            }),
            do_not_ask: None,
            left_buttons: Vec::new(),
            pack: Some(jolt_ui::dialog::Follow::Preferred(std::rc::Rc::new(move |cx| packed.read(cx).preferred_size()))),
            title: "Rebase".into(),
            content: content.clone().into(),
            content_size,
            content_min_size: None,
            buttons: vec![
                jolt_ui::dialog::DialogButton::new("Cancel"),
                // `updateOkActionEnabled`.
                jolt_ui::dialog::DialogButton::default("Rebase")
                    .enabled_when(move |cx| enabled.upgrade().is_some_and(|dialog| dialog.read(cx).can_rebase(cx))),
            ],
            help: true,
            focus: Some(focus),
            error: None,
            before_close: Some(std::rc::Rc::new(move |closed, _, cx| {
                closed != jolt_ui::dialog::DialogResult::Button(1) || accept.update(cx, |dialog, cx| dialog.try_accept(cx))
            })),
        };
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |closed, cx| {
                if closed == jolt_ui::dialog::DialogResult::Button(1) {
                    let request = content.read(cx).request(cx);
                    let step = crate::rebase_process::RebaseStep::Start { args: request.args, base: request.base, branch: request.branch };
                    crate::rebase_process::run(repository, step, handle, workbench, cx);
                }
            },
            cx,
        );
    }

    /// Other programs, or Jolt itself, changed files on the disk.
    fn files_changed(&mut self, changes: std::rc::Rc<crate::file_watcher::Changes>, window: &mut Window, cx: &mut Context<Self>) {
        if changes.is_empty() {
            return;
        }
        self.editors.update(cx, |editors, cx| editors.changed_on_disk(&changes, window, cx));
        self.project_view.update(cx, |view, cx| view.files_changed(&changes, cx));
        self.language_servers.update(cx, |servers, cx| servers.files_changed(changes.clone(), cx));
        if changes.repository {
            self.refresh_branch(cx);
            self.editors.update(cx, |editors, cx| editors.reload_line_status_bases(cx));
        } else {
            let exclusions = self.project_view.read(cx).exclusions();
            // Git doesn't look at what a build writes, as a rule.
            if changes.index || changes.files.iter().any(|file| !exclusions.is_excluded(&file.path, false)) {
                self.commit_view.update(cx, |view, cx| view.refresh(cx));
            }
        }
    }

    /// The Git views read the repository again, after an operation changed it.
    pub(crate) fn refresh_vcs(&mut self, cx: &mut Context<Self>) {
        self.log_view.update(cx, |log, cx| log.refresh(cx));
        self.commit_view.update(cx, |view, cx| view.refresh(cx));
        crate::main_menu::refresh(self.root.clone(), cx);
    }

    /// After a branch operation: the toolbar's branch, the log and the changes.
    pub(crate) fn refresh_branch(&mut self, cx: &mut Context<Self>) {
        self.toolbar.branch = jolt_git::Repository::discover(&self.root).and_then(|repository| repository.current_branch()).map(Into::into);
        self.refresh_vcs(cx);
        cx.notify();
    }

    /// Whether a fetch runs (`GitFetchSupport.isFetchRunning`).
    pub(crate) fn is_fetching(&self) -> bool {
        self.fetching
    }

    fn set_fetching(&mut self, fetching: bool, cx: &mut Context<Self>) {
        self.fetching = fetching;
        self.log_view.update(cx, |log, cx| log.set_fetching(fetching, cx));
        cx.notify();
    }

    fn tool_options(
        &mut self,
        tool: &'static str,
        kind: ToolMenu,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(items) = self.tool_options_entries(tool, kind, cx) else { return };
        self.header_menu_tool = Some(tool);
        jolt_ui::popup_menu::ContextMenu::show(
            self,
            |this| &mut this.context_menu,
            items,
            position,
            move |this, id, window, cx| this.tool_option_chosen(tool, &id, window, cx),
            window,
            cx,
        );
    }

    /// A tool window's menus, for the docked and the floating header alike: the gear's
    /// (`ToolWindowImpl.createPopupGroup(true)`), the header's and a content tab's
    /// (`ToolWindowContentUi.showContextMenu`: `ToolWindowContextMenu`, the tab's actions, then
    /// `createPopupGroup(false)`), and the stripe button's (`ToolWindowStripeButtonPopup`).
    pub(super) fn tool_options_entries(&self, tool: &'static str, kind: ToolMenu, cx: &App) -> Option<Vec<jolt_ui::popup_menu::MenuEntry>> {
        use jolt_ui::popup_menu::{ActionGroups, ActionShortcuts, MenuEntry, MenuIcon, MenuItem};
        let current = self.tool_windows.iter().find(|tw| tw.id == tool)?;
        let anchor = current.anchor;
        // `ToolWindowMoveAction`: each place with its icon, the current one disabled.
        let moves = [
            ("Left Top", Anchor::Left, false, jolt_ui::icons::actions::MOVE_TO_LEFT_TOP),
            ("Left Bottom", Anchor::Left, true, jolt_ui::icons::actions::MOVE_TO_LEFT_BOTTOM),
            ("Bottom Left", Anchor::Bottom, false, jolt_ui::icons::actions::MOVE_TO_BOTTOM_LEFT),
            ("Bottom Right", Anchor::Bottom, true, jolt_ui::icons::actions::MOVE_TO_BOTTOM_RIGHT),
            ("Right Bottom", Anchor::Right, true, jolt_ui::icons::actions::MOVE_TO_RIGHT_BOTTOM),
            ("Right Top", Anchor::Right, false, jolt_ui::icons::actions::MOVE_TO_RIGHT_TOP),
        ];
        let mut dock = MenuItem::new("ToolWindowMove", "Move to");
        dock.submenu = Some(
            moves
                .iter()
                .map(|&(label, side, split, path)| {
                    let mut item = MenuItem::new(label, label);
                    item.icon = MenuIcon::Path(path.into());
                    item.set_enabled(!(side == anchor && split == current.split));
                    MenuEntry::Item(item)
                })
                .collect(),
        );
        // `ToolWindowStripeButtonPopup`: Hide, Move to, Show Tool Window Names.
        if kind == ToolMenu::Stripe {
            return Some(vec![
                MenuEntry::Item(MenuItem::new("HideToolWindowStripeButton", "Hide")),
                MenuEntry::Separator,
                MenuEntry::Item(dock),
                MenuEntry::Separator,
                // `ToolWindowShowNamesAction`: the stripe buttons' names under their icons.
                MenuEntry::Item(MenuItem {
                    enabled: false,
                    unported: true,
                    icon: MenuIcon::Unchecked,
                    ..MenuItem::new("ToolWindowShowNamesAction", "Show Tool Window Names")
                }),
            ]);
        }
        // `ActionPlaces.TOOLWINDOW_POPUP`, `TOOLWINDOW_HEADER_EMPTY_SPACE_POPUP` and
        // `TOOLWINDOW_TAB_POPUP`: the texts the actions override there.
        let place = match kind {
            ToolMenu::Gear | ToolMenu::Stripe => "ToolwindowPopup",
            ToolMenu::Header => "ToolwindowHeaderEmptySpacePopup",
            ToolMenu::Tab(_) => "ToolwindowTabPopup",
        };
        let mut items = Vec::new();
        // A content tab's actions (`initContentActionGroup`): the Log tab can't close, and is
        // the only one.
        if let (layout::FIND, ToolMenu::Tab(index)) = (tool, kind) {
            items.extend(content_tabs::entries(self.usage_views.read(cx), index, cx));
        } else if let (layout::HIERARCHY, ToolMenu::Tab(index)) = (tool, kind) {
            items.extend(content_tabs::entries(self.hierarchy_views.read(cx), index, cx));
        } else if matches!(kind, ToolMenu::Tab(_)) {
            for (id, text) in [("TW.CloseAllTabs", "Close All Tabs"), ("TW.CloseOtherTabs", "Close Other Tabs")] {
                let mut item = MenuItem::new(id, text);
                item.set_enabled(false);
                items.push(MenuEntry::Item(item));
            }
            items.push(MenuEntry::Separator);
            for (id, text) in [("NextTab", "Select Next Tab"), ("PreviousTab", "Select Previous Tab")] {
                let mut item = MenuItem::new(id, text);
                item.shortcut = ActionShortcuts::text(id, cx);
                item.set_enabled(tool == layout::PROBLEMS);
                items.push(MenuEntry::Item(item));
            }
            items.push(MenuEntry::Separator);
        }
        // `GearActionGroup`: the tool window's own gear actions first (`additionalGearActions`).
        let staging = crate::VcsSettings::get(cx).staging_area;
        let present_gear = |item: &mut MenuItem| {
            match item.id.as_ref() {
                // `ShowOnDoubleClickToggleAction`: a changes tree's double click shows the diff, as
                // `VcsApplicationSettings.SHOW_EDITOR_PREVIEW_ON_DOUBLE_CLICK` does by default.
                "CommitView.ShowOnDoubleClick.EditorPreview" => item.icon = MenuIcon::Checked,
                "CommitView.ShowOnDoubleClick.Source" => item.icon = MenuIcon::Unchecked,
                // `GitStageEnableAction`/`GitStageDisableAction`: the changes' display.
                "Git.Stage.Enable" => item.icon = if staging { MenuIcon::Checked } else { MenuIcon::Unchecked },
                "Git.Stage.Disable" => item.icon = if staging { MenuIcon::Unchecked } else { MenuIcon::Checked },
                _ => {}
            }
            true
        };
        let additional = match tool {
            layout::PROJECT => self.project_view.read(cx).options(cx),
            layout::FIND => usages::usage_view_options(cx),
            layout::PROBLEMS => self.problems_view.read(cx).gear_entries(cx),
            layout::STRUCTURE => self.structure_view.read(cx).gear_entries(cx),
            "Commit" => jolt_ui::popup_menu::present(ActionGroups::entries_at("CommitView.GearActions", place, cx), &present_gear),
            VCS_TOOL_WINDOW => {
                jolt_ui::popup_menu::present(ActionGroups::entries_at("LocalChangesView.GearActions", place, cx), &present_gear)
            }
            _ => Vec::new(),
        };
        items.extend(additional);
        // `TW.ViewModeGroup` (`ToolWindowViewModeAction.ViewMode`), ActionsBundle `action.*Mode.text`:
        // Dock Pinned and Float work; the others are unported.
        let mut mode = MenuItem::new("ToolWindowViewMode", "View Mode");
        let floating = self.tool_windows.iter().any(|tw| tw.id == tool && tw.floating);
        mode.submenu = Some(
            [
                ("DockPinnedMode", "Dock Pinned", !floating, true),
                ("DockUnpinnedMode", "Dock Unpinned", false, false),
                ("UndockMode", "Undock", false, false),
                ("FloatMode", "Float", floating, true),
                ("WindowMode", "Window", false, false),
            ]
            .into_iter()
            .map(|(id, label, checked, ported)| {
                let mut item = MenuItem::new(id, label);
                item.icon = if checked { MenuIcon::Checked } else { MenuIcon::Unchecked };
                item.enabled = ported;
                item.unported = !ported;
                MenuEntry::Item(item)
            })
            .collect(),
        );
        // `GearActionGroup`: Speed Search after the tool window's own actions (ActionsBundle
        // `action.SpeedSearch.text`), unported here.
        // The Project view's options already hold it, working.
        let has_speed_search = items.iter().any(|entry| matches!(entry, MenuEntry::Item(item) if item.text.as_ref() == "Speed Search"));
        if !has_speed_search {
            if matches!(items.last(), Some(MenuEntry::Item(_))) {
                items.push(MenuEntry::Separator);
            }
            items.push(MenuEntry::Item(MenuItem {
                enabled: false,
                unported: true,
                shortcut: ActionShortcuts::text("SpeedSearch", cx),
                ..MenuItem::new("SpeedSearch", "Speed Search")
            }));
        }
        items.push(MenuEntry::Separator);
        // `ToggleContentUiTypeAction`, for a tool window that has had several tabs.
        let several = match tool {
            layout::PROBLEMS => true,
            layout::FIND => self.usage_views.read(cx).contents().tabs.len() > 1,
            layout::HIERARCHY => self.hierarchy_views.read(cx).contents().tabs.len() > 1,
            _ => false,
        };
        if several {
            let text = ActionTexts::text("ToggleContentUiTypeMode", None, cx).unwrap_or_default();
            let item = MenuItem::new("ToggleContentUiTypeMode", text);
            items.push(MenuEntry::Item(MenuItem { icon: MenuIcon::Unchecked, enabled: false, unported: true, ..item }));
        }
        items.push(MenuEntry::Item(mode));
        items.push(MenuEntry::Item(dock));
        // `ResizeActionGroup`: the four stretches and Maximize Tool Window.
        let mut resize = MenuItem::new("Resize", "Resize");
        let mut stretches: Vec<MenuEntry> = [
            ("ResizeToolWindowLeft", "Stretch to Left", false),
            ("ResizeToolWindowRight", "Stretch to Right", false),
            ("ResizeToolWindowUp", "Stretch to Top", true),
            ("ResizeToolWindowDown", "Stretch to Bottom", true),
        ]
        .into_iter()
        .map(|(id, label, vertical)| {
            let mut item = MenuItem::new(id, label);
            item.shortcut = ActionShortcuts::text(id, cx);
            item.set_enabled(vertical == (anchor == Anchor::Bottom));
            MenuEntry::Item(item)
        })
        .collect();
        stretches.push(MenuEntry::Item(MenuItem {
            enabled: false,
            unported: true,
            shortcut: ActionShortcuts::text("MaximizeToolWindow", cx),
            ..MenuItem::new("MaximizeToolWindow", "Maximize Tool Window")
        }));
        resize.submenu = Some(stretches);
        items.push(MenuEntry::Item(resize));
        items.push(MenuEntry::Separator);
        items.push(MenuEntry::Item(MenuItem::new("RemoveStripeButton", "Remove from Sidebar")));
        // `createPopupGroup(isGearPopup)`: Hide in the header's and tabs' menus, not the gear's.
        if kind != ToolMenu::Gear {
            items.push(MenuEntry::Separator);
            let mut hide = MenuItem::new("HideAction", "Hide");
            hide.shortcut = ActionShortcuts::text("HideActiveWindow", cx);
            items.push(MenuEntry::Item(hide));
        }
        // `ToolWindowImpl.HelpAction`: IntelliJ's web help, where the tool window has a help topic
        // (the Git, Problems and Structure tool windows have none).
        if !matches!(tool, VCS_TOOL_WINDOW | layout::PROBLEMS | layout::STRUCTURE) {
            items.push(MenuEntry::Separator);
            items.push(MenuEntry::Item(MenuItem { enabled: false, unported: true, ..MenuItem::new("HelpTopics", "Help") }));
        }
        Some(items)
    }

    /// The files with unsaved changes in the editors.
    pub(crate) fn log_view(&self) -> &Entity<GitLogView> {
        &self.log_view
    }

    pub(crate) fn save_when_idle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editors.update(cx, |editors, cx| editors.save_all(crate::editor_area::SaveReason::Idle, window, cx));
    }

    pub(crate) fn unsaved_files(&self, cx: &App) -> Vec<PathBuf> {
        self.editors.read(cx).unsaved_paths()
    }

    /// Runs a gear menu choice in the main window.
    pub(super) fn tool_option_chosen(&mut self, tool: &'static str, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        // From a floating tool window's header: the choice runs in the frame's window.
        if window.window_handle() != self.main_window {
            let (main, this, id) = (self.main_window, cx.entity(), id.to_owned());
            cx.defer(move |cx| {
                let _ = main.update(cx, |_, window, cx| this.update(cx, |this, cx| this.tool_option_chosen(tool, &id, window, cx)));
            });
            return;
        }
        let Some(current) = self.tool_windows.iter().find(|tw| tw.id == tool) else { return };
        let anchor = current.anchor;
        let moves = [
            ("Left Top", Anchor::Left, false),
            ("Left Bottom", Anchor::Left, true),
            ("Bottom Left", Anchor::Bottom, false),
            ("Bottom Right", Anchor::Bottom, true),
            ("Right Bottom", Anchor::Right, true),
            ("Right Top", Anchor::Right, false),
        ];
        if content_tabs::chosen(&self.usage_views, id, tool == layout::FIND, cx)
            || content_tabs::chosen(&self.hierarchy_views, id, tool == layout::HIERARCHY, cx)
        {
            return;
        }
        if tool == layout::FIND && self.usage_option_chosen(id, cx) {
            return;
        }
        if tool == layout::STRUCTURE && self.structure_view.update(cx, |view, cx| view.perform(id, window, cx)) {
            return;
        }
        if tool == layout::PROBLEMS {
            if matches!(id, "NextTab" | "PreviousTab") {
                return self.select_other_problems_tab(window, cx);
            }
            if self.problems_view.update(cx, |view, cx| view.perform(id, window, cx)) {
                return;
            }
        }
        if id == "FloatMode" {
            self.float_tool(tool, window, cx);
            return;
        }
        // `HideToolWindowStripeButton` and the header's `HideAction`.
        if id == "HideToolWindowStripeButton" || id == "HideAction" {
            self.hide_tool_window(tool, window, cx);
            return;
        }
        if id == "DockPinnedMode" {
            self.redock(tool, window, cx);
            return;
        }
        if let Some(&(_, side, split)) = moves.iter().find(|m| m.0 == id) {
            self.redock(tool, window, cx);
            self.hide_tool_window(tool, window, cx);
            if let Some(tw) = self.tool_windows.iter_mut().find(|tw| tw.id == tool) {
                tw.anchor = side;
                tw.split = split;
            }
            self.show_tool_window(tool, window, cx);
        } else if id == "ProjectView.CustomizeTrees" {
            jolt_settings::open_filtered(
                Some((self.toolbar.project_name.clone(), self.root.clone())),
                "preferences.lookFeel",
                "Tree Views",
                cx,
            )
        } else if id == "RemoveStripeButton" {
            self.redock(tool, window, cx);
            self.hide_tool_window(tool, window, cx);
            if let Some(tw) = self.tool_windows.iter_mut().find(|tw| tw.id == tool) {
                tw.on_stripe = false
            }
        } else if id.starts_with("ResizeToolWindow") {
            // WindowAction.getPreferredDelta uses a JLabel("W"). hScrollChars and vScrollChars both default to five.
            let theme = cx.theme();
            let delta = if anchor == Anchor::Bottom {
                jolt_ui::FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx).line_height()
            } else {
                jolt_ui::text_metrics::java_string_width("W", &jolt_ui::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size, window)
            };
            let grow = match anchor {
                Anchor::Left => id.ends_with("Right"),
                Anchor::Right => id.ends_with("Left"),
                Anchor::Bottom => id.ends_with("Up"),
            };
            let (left, right, bottom) = self.fitted_sizes(window, cx);
            let size = match anchor {
                Anchor::Left => left,
                Anchor::Right => right,
                Anchor::Bottom => bottom,
            };
            self.resize_docked(anchor, size + delta * if grow { 5. } else { -5. }, window, cx)
        } else {
            self.activate(tool, window, cx);
            self.project_view.update(cx, |view, cx| view.option(id, window, cx));
        }
    }

    fn project_panes(&mut self, bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::project_view::Pane;
        use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle};
        self.activate(layout::PROJECT, window, cx);
        let active = self.project_view.read(cx).pane().name();
        let entries = Pane::ALL.into_iter().map(|p| ListEntry::Item(ListItem::new(p.name(), p.name()))).collect();
        // ComboContentLayout.showContentPopup and ToolWindowContentUi.toggleContentPopup.
        jolt_ui::popup_menu::ContextMenu::show_list_styled(
            self,
            |this| &mut this.context_menu,
            entries,
            bounds.bottom_left(),
            ListStyle { initial: Some(active), min_width: f32::from(bounds.size.width), ..Default::default() },
            |this, id, window, cx| {
                if let Some(pane) = Pane::ALL.into_iter().find(|p| p.name() == id.as_ref()) {
                    let tabs = this.editors.read(cx).tab_paths();
                    this.project_view.update(cx, |view, cx| view.switch(pane, tabs, cx));
                    this.activate(layout::PROJECT, window, cx);
                }
            },
            window,
            cx,
        );
    }

    /// NewElementAction.ProjectViewPopupHandler uses the tree selection as its context.
    fn project_new(&mut self, bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.project_view.read(cx).selected(cx).unwrap_or(&self.root);
        // NewGroup needs the destination only. Avoid querying Git on the UI thread.
        let context = FileContext {
            path: path.to_owned(),
            is_directory: path.is_dir(),
            annotated: false,
            vcs: None,
            is_project_root: false,
            active_editor: None,
            selection: Vec::new(),
            exclusion: Default::default(),
        };
        let items = context_menus::new_items(&context, cx);
        self.activate(layout::PROJECT, window, cx);
        self.header_menu_tool = Some(layout::PROJECT);
        jolt_ui::popup_menu::ContextMenu::show_list_styled(
            self,
            |this| &mut this.context_menu,
            items,
            bounds.bottom_left(),
            jolt_ui::list_popup::ListStyle {
                search_hint: Some("Search file type"),
                empty_action: Some(("File type not found.", "NewFile", "Create new file with any extension")),
                ..Default::default()
            },
            move |this, id, window, cx| this.perform_on_file(&id, &context, window, cx),
            window,
            cx,
        );
    }

    /// What a file or folder's popup menu goes by.
    fn file_context(&self, path: PathBuf, cx: &App) -> FileContext {
        let annotated = self.editors.read(cx).is_annotated(&path, cx);
        let staging = crate::VcsSettings::get(cx).staging_area;
        let mut context = FileContext::read(&path, annotated, staging);
        context.is_project_root = path == self.root;
        let exclusions = crate::project_view::exclusions(&self.root);
        context.exclusion = context_menus::Exclusion {
            excluded: exclusions.is_excluded(&path, context.is_directory),
            cancel: exclusions.cancel(&path, context.is_directory),
        };
        context.active_editor = self.editors.read(cx).active_path().map(|path| self.root.join(path));
        context
    }

    /// The Project view's popup menu for a file or folder (`ProjectViewPopupMenu`), its actions run
    /// on that file.
    fn show_file_menu(&mut self, path: PathBuf, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let context = self.file_context(path, cx);
        let mut entries = context_menus::project_view_menu(&context, cx);
        self.present_fetch(&mut entries, cx);
        jolt_ui::popup_menu::ContextMenu::show(
            self,
            |this| &mut this.context_menu,
            entries,
            position,
            move |this, id, window, cx| this.perform_on_file(&id, &context, window, cx),
            window,
            cx,
        );
    }

    /// `StructureViewWrapperImpl.checkUpdate`: the Structure tool window is about the file selected in the Project
    /// view while that has the focus, else about the selected editor's; it stays as it is while it has the focus.
    fn update_structure_target(&mut self, window: &Window, cx: &mut Context<Self>) {
        let visible = self.tool_windows.iter().any(|tool| tool.id == layout::STRUCTURE && tool.visible);
        let view = self.structure_view.read(cx);
        if visible && view.is_visible() && view.focus_handle(cx).contains_focused(window, cx) {
            return;
        }
        let selection = if self.project_view.focus_handle(cx).contains_focused(window, cx) {
            self.project_view.read(cx).selection(cx)
        } else {
            Vec::new()
        };
        let path = match <[PathBuf; 1]>::try_from(selection) {
            Ok([path]) => Some(path),
            Err(_) => self.editors.read(cx).active_path().map(|path| self.root.join(path)),
        };
        self.structure_view.update(cx, |view, cx| view.set_target(visible, path.as_deref(), cx));
    }

    fn structure_view_event(
        &mut self,
        view: &Entity<crate::structure_view::StructureView>,
        event: &crate::structure_view::StructureViewEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::structure_view::StructureViewEvent;
        match event {
            StructureViewEvent::Open { path, offset, focus } => {
                self.editors.update(cx, |editors, cx| editors.navigate_to(path.clone(), *offset, *focus, window, cx))
            }
            StructureViewEvent::ContextMenu { path, position } => {
                let annotated = self.editors.read(cx).is_annotated(path, cx);
                let context = FileContext::read(path, annotated, crate::VcsSettings::get(cx).staging_area);
                let mut entries = context_menus::structure_view_menu(&context, view.read(cx).has_selection(cx), cx);
                self.present_fetch(&mut entries, cx);
                let view = view.clone();
                let choose = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
                    if !view.update(cx, |view, cx| view.perform(&id, window, cx)) {
                        this.perform_on_file(&id, &context, window, cx);
                    }
                };
                jolt_ui::popup_menu::ContextMenu::show(self, |this| &mut this.context_menu, entries, *position, choose, window, cx);
            }
        }
    }

    /// An editor tab's popup menu (`EditorTabPopupMenu`) for tab `index`.
    fn show_tab_menu(&mut self, index: usize, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(context) = self.editors.read(cx).tab_context(index, cx) else { return };
        let entries = context_menus::editor_tab_menu(&context, cx);
        jolt_ui::popup_menu::ContextMenu::show(
            self,
            |this| &mut this.context_menu,
            entries,
            position,
            move |this, id, window, cx| this.perform_on_tab(&id, &context, position, window, cx),
            window,
            cx,
        );
    }

    /// The editor tab menu's actions: the close actions (`CloseEditorsActionBase` and the others),
    /// then the file's own.
    fn perform_on_tab(
        &mut self,
        id: &str,
        context: &context_menus::TabContext,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let area = self.editors.read(cx);
        let Some((index, side)) = area.tab_location(&context.file.path) else { return };
        if self.editors.update(cx, |area, cx| area.tab_action(id, index, window, cx)) {
            return;
        }
        let changed = context.changed.clone();
        // The other close actions run in `EditorArea::tab_action` above.
        self.editors.update(cx, |editors, cx| match id {
            "CloseAllUnmodifiedEditors" => editors.close_where(side, |_, path| !changed.iter().any(|changed| changed == path), window, cx),
            "ReopenClosedTab" => editors.reopen_closed(window, cx),
            _ => {}
        });
        match id {
            "RenameFile" => self.show_rename(context.file.path.clone(), window, cx),
            "CopyReferencePopupGroup" => {
                let position = self.editors.read(cx).tab_popup_location(index, position);
                self.show_copy_reference(&context.file, position, window, cx)
            }
            id if id.starts_with("Close") || id == "ReopenClosedTab" => {}
            _ => self.perform_on_file(id, &context.file, window, cx),
        }
    }

    /// The changes tree's popup menu (`ChangesViewPopupMenu`) for its selection.
    fn show_changes_menu(&mut self, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((node, files)) = self.commit_view.read(cx).changes_selection(cx) else { return };
        // The selection's files (`VIRTUAL_FILE_ARRAY`): one file's own state for its Git actions,
        // more as the project's folder.
        let path = match files.as_slice() {
            [file] => file.clone(),
            _ => self.commit_view.read(cx).root().to_path_buf(),
        };
        let annotated = self.editors.read(cx).is_annotated(&path, cx);
        let staging = crate::VcsSettings::get(cx).staging_area;
        let mut file = FileContext::read(&path, annotated, staging);
        if let (ChangesNode::UnversionedGroup, Some(vcs)) = (&node, &mut file.vcs) {
            vcs.tracked = false;
            vcs.untracked = true;
        }
        file.selection = files.clone();
        let context = ChangesContext { node, files, file };
        let entries = context_menus::changes_view_menu(&context, cx);
        jolt_ui::popup_menu::ContextMenu::show(
            self,
            |this| &mut this.context_menu,
            entries,
            position,
            move |this, id, window, cx| match id.as_ref() {
                "ChangesView.Refresh" => this.commit_view.update(cx, |view, cx| view.refresh(cx)),
                "CopyReferencePopupGroup" => {
                    let position = this.commit_view.read(cx).changes_popup_location(cx).unwrap_or_default();
                    this.show_copy_reference(&context.file, position, window, cx);
                }
                // `RollbackAction`: the selected changes, checked in the Rollback Changes dialog.
                "ChangesView.Revert" => {
                    if let Some(vcs) = &context.file.vcs {
                        let root = vcs.repository.root().to_path_buf();
                        let paths = context.files.iter().filter_map(|file| file.strip_prefix(&root).ok().map(Path::to_path_buf)).collect();
                        this.show_rollback(vcs.repository.clone(), paths, window, cx);
                    }
                }
                // `ShowDiffAction` opens the diff preview (`DiffPreview.performDiffAction`),
                // `ShowStandaloneDiffAction` a tab of its own, from the first selected change.
                "Diff.ShowDiff" | "Diff.ShowStandaloneDiff" => {
                    let source = if id == "Diff.ShowDiff" { DiffSource::Commit } else { DiffSource::Chain };
                    let view = this.commit_view.read(cx);
                    let root = context.file.vcs.as_ref().map(|vcs| vcs.repository.root().to_path_buf());
                    let selected: Vec<PathBuf> = root
                        .map(|root| context.files.iter().filter_map(|file| file.strip_prefix(&root).ok().map(Path::to_path_buf)).collect())
                        .unwrap_or_default();
                    let (chain, index) = view.diff_chain(&selected);
                    if !chain.is_empty() {
                        this.editors.update(cx, |editors, cx| editors.show_change_diff(chain, index, source, window, cx));
                    }
                }
                // `ChangesViewPopupJumpToSourceAction`: the file in the editor.
                "ChangesView.EditSource" => {
                    if let [file] = context.files.as_slice() {
                        this.editors.update(cx, |editors, cx| editors.open(file.clone(), window, cx));
                    }
                }
                // `ScheduleForAdditionAction`: `git add` of the selected files.
                "ChangesView.AddUnversioned" => {
                    if let Some(vcs) = &context.file.vcs {
                        let root = vcs.repository.root().to_path_buf();
                        let paths: Vec<PathBuf> =
                            context.files.iter().filter_map(|file| file.strip_prefix(&root).ok().map(Path::to_path_buf)).collect();
                        if let Err(error) = vcs.repository.add(&paths) {
                            log::error!("cannot add files: {error}");
                        }
                        this.commit_view.update(cx, |view, cx| view.refresh(cx));
                    }
                }
                _ => this.perform_on_file(&id, &context.file, window, cx),
            },
            window,
            cx,
        );
    }

    /// The staging area tree's popup menu (`Git.Stage.Tree.Menu`) for its selection.
    fn show_stage_menu(&mut self, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::stage_tree::{Kind, Operation};
        let files = self.commit_view.read(cx).stage_selection(cx);
        if files.is_empty() {
            return;
        }
        let has = |kind: Kind| files.iter().any(|(k, ..)| *k == kind);
        let absolute: Vec<PathBuf> = files.iter().map(|(.., path)| self.commit_view.read(cx).absolute_path(path)).collect();
        let on_disk: Vec<PathBuf> = absolute.iter().filter(|path| path.exists()).cloned().collect();
        let context = StageContext {
            staged: has(Kind::Staged),
            unstaged: has(Kind::Unstaged),
            untracked: has(Kind::Untracked),
            conflicted: has(Kind::Conflicted),
            on_disk,
        };
        let entries = context_menus::stage_menu(&context, cx);
        jolt_ui::popup_menu::ContextMenu::show(
            self,
            |this| &mut this.context_menu,
            entries,
            position,
            move |this, id, window, cx| {
                // `StagingAreaOperation`s on the files of their kinds.
                let paths = |kinds: &[Kind]| -> Vec<PathBuf> {
                    files.iter().filter(|(kind, ..)| kinds.contains(kind)).map(|(.., path)| path.clone()).collect()
                };
                match id.as_ref() {
                    "Git.Stage.Add" => {
                        let paths = paths(&[Kind::Unstaged, Kind::Untracked]);
                        this.commit_view.update(cx, |view, cx| view.stage_operation(Operation::Add, paths, cx));
                    }
                    "Git.Stage.Reset" => {
                        let paths = paths(&[Kind::Staged]);
                        this.commit_view.update(cx, |view, cx| view.stage_operation(Operation::Reset, paths, cx));
                    }
                    // `GitRevertOperation` runs without asking.
                    "Git.Stage.Revert" => {
                        let paths = paths(&[Kind::Unstaged]);
                        this.commit_view.update(cx, |view, cx| view.stage_operation(Operation::Revert, paths, cx));
                    }
                    "EditSource" => {
                        if let [file] = context.on_disk.as_slice() {
                            this.editors.update(cx, |editors, cx| editors.open(file.clone(), window, cx));
                        }
                    }
                    // `GitStageShowDiffAction`: the first selected file's two-sided comparison, in
                    // the staging area's diff preview (`GitStageEditorDiffPreview`) or a tab of its own.
                    "Diff.ShowDiff" | "Diff.ShowStandaloneDiff" => {
                        let source = if id == "Diff.ShowDiff" { DiffSource::Commit } else { DiffSource::Chain };
                        let view = this.commit_view.read(cx);
                        let chain: Vec<_> =
                            files.iter().filter_map(|(kind, status, path)| view.stage_request(*kind, *status, path)).collect();
                        if !chain.is_empty() {
                            this.editors.update(cx, |editors, cx| editors.show_change_diff(chain, 0, source, window, cx));
                        }
                    }
                    _ => log::info!("action {id} is not ported yet"),
                }
            },
            window,
            cx,
        );
    }

    /// Runs a VCS action that needs no selection, from a menu, a popup or the keyboard; false for
    /// one it doesn't know.
    pub(crate) fn perform_vcs_action(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match id {
            // `ShowProcessWindowAction`.
            "ShowProcessWindow" => self.progress_panel.update(cx, |panel, cx| panel.toggle_popup(window, cx)),
            // `ShowTrustProjectDialogAction`: enabled in a project that isn't trusted.
            "ShowTrustProjectDialog" => {
                if !self.trusted {
                    crate::trusted_projects::confirm_loading(self.root.clone(), window, cx);
                }
            }
            "Git.Fetch" => self.fetch(window, cx),
            "Git.Merge.Abort" | "Git.CherryPick.Abort" | "Git.Revert.Abort" | "Git.Rebase.Abort" => self.abort_operation(id, window, cx),
            "Git.Merge.Commit" => self.merge_commit(window, cx),
            "Git.CreateNewBranch" => self.create_new_branch(window, cx),
            "Git.Stash" => self.stash(window, cx),
            "Git.Unstash" => self.unstash(window, cx),
            "Vcs.Push" => self.push(window, cx),
            "Vcs.UpdateProject" => self.update_project(window, cx),
            "Git.Pull" => self.pull(window, cx),
            "Git.Merge" => self.merge(window, cx),
            "Git.Branches" => self.show_branches_popup(window, cx),
            "Git.Rebase" => self.rebase(window, cx),
            "Git.Rebase.Continue" | "Git.Rebase.Skip" => {
                let Some(repository) = jolt_git::Repository::discover(&self.root) else { return true };
                let step = if id == "Git.Rebase.Skip" {
                    crate::rebase_process::RebaseStep::Skip
                } else {
                    crate::rebase_process::RebaseStep::Continue
                };
                crate::rebase_process::run(repository, step, window.window_handle(), cx.weak_entity(), cx);
            }
            "GitCheckoutFromInputAction" => self.checkout_revision(window, cx),
            "Git.Tag" => self.tag(window, cx),
            "Git.Reset" => self.reset_head(window, cx),
            "Git.Configure.Remotes" => self.configure_remotes(window, cx),
            // `VcsShowLogAction`: the tool window with the main log.
            "Vcs.Show.Log" => self.show_tool_window(VCS_TOOL_WINDOW, window, cx),
            // `GotoFileAction`: Search Everywhere on its Files tab; `SearchEverywhereAction` on All.
            "GotoFile" => self.show_search_everywhere("FileSearchEverywhereContributor", window, cx),
            // `GotoClassAction` and `GotoSymbolAction`: on the Classes and Symbols tabs.
            "GotoClass" => self.show_search_everywhere("ClassSearchEverywhereContributor", window, cx),
            "GotoSymbol" => self.show_search_everywhere("SymbolSearchEverywhereContributor", window, cx),
            "SearchEverywhere" => self.show_search_everywhere("AllTab", window, cx),
            "RecentFiles" | "RecentChangedFiles" | "Switcher" => self.show_switcher(id, window, cx),
            "RecentLocations" => self.show_recent_locations(false, window, cx),
            "ShowNavBar" => self.show_nav_bar(window, cx),
            crate::file_structure_popup::ACTION => self.show_file_structure(window, cx),
            crate::documentation_popup::ACTION => self.show_documentation(window, cx),
            crate::quick_definition::ACTION | crate::quick_definition::TYPE_ACTION => self.show_definition(id, window, cx),
            "CallHierarchy" | "TypeHierarchy" => return self.browse_hierarchy(id == "TypeHierarchy", window, cx),
            crate::refactor_this::ACTION => {
                let editors = self.editors.read(cx);
                let editor = editors.active_path().and_then(|path| editors.cached_editor(&self.root.join(path)));
                let Some(editor) = editor else { return false };
                self.editors.update(cx, |editors, cx| crate::refactor_this::show(editors, &editor, window, cx));
            }
            id @ (crate::surround_with::ACTION | crate::surround_with::TEMPLATES) => {
                let show =
                    if id == crate::surround_with::ACTION { crate::surround_with::show } else { crate::surround_with::show_templates };
                let Some(path) = self.editors.read(cx).active_path().map(|path| self.root.join(path)) else { return false };
                let Some(editor) = self.editors.read(cx).cached_editor(&path) else { return false };
                self.editors.update(cx, |editors, cx| show(editors, &editor, path, window, cx));
            }
            crate::unwrap::ACTION => {
                let editors = self.editors.read(cx);
                let editor = editors.active_path().and_then(|path| editors.cached_editor(&self.root.join(path)));
                let Some(editor) = editor else { return false };
                self.editors.update(cx, |editors, cx| crate::unwrap::show(editors, &editor, window, cx));
            }
            "CopyElement" | "Move" => {
                let Some(path) = self.editors.read(cx).active_path().map(|path| self.root.join(path)) else { return false };
                return self.file_operation(id, &path, window, cx);
            }
            // `TextSearchAction`: on its Text tab.
            "TextSearchAction" => self.show_search_everywhere("TextSearchContributor", window, cx),
            // `GotoActionAction`: Search Everywhere on its Actions tab.
            "GotoAction" => self.show_search_everywhere("ActionSearchEverywhereContributor", window, cx),
            // `ActivateToolWindowAction`: the tool window hidden while active, else shown and
            // activated, its button put on its stripe.
            id if id.starts_with("Activate") && id.ends_with("ToolWindow") => {
                let name = &id["Activate".len()..id.len() - "ToolWindow".len()];
                let Some(tw) = self.tool_windows.iter_mut().find(|tw| tw.id.replace(' ', "") == name) else { return false };
                tw.on_stripe = true;
                let id = tw.id;
                self.stripe_button_clicked(id, window, cx);
            }
            // `RefreshAction`: every file marked dirty, and the changes read again.
            "ChangesView.Refresh" => {
                self.commit_view.update(cx, |view, cx| view.refresh(cx));
                self.refresh_vcs(cx);
            }
            // `CommonCheckinProjectAction`: the commit tool window, shown and active.
            "CheckinProject" | "Git.Commit.Stage" => self.show_commit_tool_window(window, cx),
            _ => return false,
        }
        true
    }

    /// `MarkExcludeRootAction`: a line for each selected file in the nearest `.analysisignore`.
    fn mark_excluded(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.project_view.read(cx).selection(cx);
        let paths = if selection.iter().any(|selected| selected == path) { selection } else { vec![path.to_owned()] };
        for path in paths {
            let exclusions = crate::project_view::exclusions(&self.root);
            let Some((file, line)) = exclusions.line_for(&path, path.is_dir()) else {
                log::warn!("{} can't be named in {}", path.display(), crate::analysis_ignore::FILE_NAME);
                continue;
            };
            let edited =
                self.editors.update(cx, |editors, cx| editors.rewrite(&file, |text| exclusions.appended(&file, text, &line), window, cx));
            match edited {
                Ok(true) => {
                    let text = format!("Copied the default exclusions to {}.", crate::analysis_ignore::FILE_NAME);
                    notify(
                        window,
                        Notification::new("Analysis ignore", "", text, jolt_ui::notification_balloon::NotificationType::Information),
                        cx,
                    );
                }
                Ok(false) => {}
                Err(error) => log::error!("cannot write {}: {error}", file.display()),
            }
        }
        self.exclusions_changed(cx);
    }

    /// `UnmarkRootAction`: the module's folder is no longer excluded, or the line that excludes the
    /// file is shown, selected, to be edited.
    fn cancel_exclusion(&mut self, context: &FileContext, window: &mut Window, cx: &mut Context<Self>) {
        match &context.exclusion.cancel {
            Some(Cancel::Module) => {
                if let Err(error) = crate::project_view::remove_exclude_folder(&self.root, &context.path) {
                    log::error!("cannot include {}: {error}", context.path.display());
                }
                self.exclusions_changed(cx);
            }
            Some(Cancel::Line(file, source)) => {
                self.editors.update(cx, |editors, cx| editors.show_exclusion(file, source, window, cx));
            }
            Some(Cancel::Default(line)) => {
                let project = Some((self.toolbar.project_name.clone(), self.root.clone()));
                jolt_settings::open_default_exclusion(project, line.clone(), cx);
            }
            None => {}
        }
    }

    fn exclusions_changed(&mut self, cx: &mut Context<Self>) {
        self.project_view.update(cx, |view, cx| view.refresh(cx));
        self.commit_view.update(cx, |view, cx| view.refresh(cx));
    }

    /// Runs a file action from a popup menu.
    fn perform_on_file(&mut self, id: &str, context: &FileContext, window: &mut Window, cx: &mut Context<Self>) {
        if self.file_operation(id, &context.path, window, cx) || self.perform_vcs_action(id, window, cx) {
            return;
        }
        match id {
            "FindInPath" | "ReplaceInPath" => {
                self.editors.update(cx, |ed, cx| ed.find_in(Some(context.path.clone()), id == "ReplaceInPath", window, cx))
            }
            "OpenInRightSplit" => self.editors.update(cx, |area, cx| area.open_in_right_split(context.path.clone(), None, window, cx)),
            "MarkExcludeRoot" => self.mark_excluded(&context.path, window, cx),
            "UnmarkRoot" => self.cancel_exclusion(context, window, cx),
            // `RollbackAction`: the Rollback Changes dialog with the file's changes included.
            "ChangesView.Revert" => {
                if let Some(vcs) = &context.vcs {
                    let paths = if context.is_directory { Vec::new() } else { vec![vcs.relative.clone()] };
                    self.show_rollback(vcs.repository.clone(), paths, window, cx);
                }
            }
            // `CreateFileAction` and `CreateDirectoryOrPackageAction`: a name, then the new file
            // (opened) or folder, in the selected folder or the selected file's.
            "NewScratchFile" => match crate::editor_actions::create_scratch(Path::new("scratch.txt"), "") {
                Ok(path) => self.open_file(path, window, cx),
                Err(e) => log::error!("cannot create scratch file: {e}"),
            },
            "NewFile" | "NewDir" => {
                let directory = if context.is_directory {
                    context.path.clone()
                } else {
                    context.path.parent().map(Path::to_path_buf).unwrap_or_default()
                };
                let file = id == "NewFile";
                let check = directory.clone();
                let title = if file { "New File" } else { "New Directory" };
                // `CreateDirectoryOrPackagePopup` checks the name as it is typed.
                let popup = cx.new(|cx| {
                    jolt_ui::input_popup::InputPopup::new(title, !file, move |name| context_menus::check_new_name(name, &check, !file), cx)
                });
                jolt_ui::popup_menu::ContextMenu::show_input(
                    self,
                    |this| &mut this.context_menu,
                    popup,
                    move |this, name, window, cx| {
                        let path = normalize(&directory.join(name.as_ref()));
                        let result = if file {
                            path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::File::create_new(&path).map(|_| ()))
                        } else {
                            std::fs::create_dir_all(&path)
                        };
                        match result {
                            Ok(()) => {
                                this.project_view.update(cx, |view, cx| view.select(&path, cx));
                                if file {
                                    this.editors.update(cx, |editors, cx| editors.open(path, window, cx));
                                }
                            }
                            Err(error) => log::error!("cannot create {}: {error}", path.display()),
                        }
                    },
                    window,
                    cx,
                );
            }
            // `DeleteHandler`: the safe delete dialog, then the file to the trash.
            // From the Project view, every selected file when the menu's is among them.
            "$Delete" => {
                let selection = self.project_view.read(cx).selection(cx);
                let paths = if selection.contains(&context.path) { selection } else { vec![context.path.clone()] };
                self.confirm_delete(paths, window, cx)
            }
            "RenameElement" | "RenameFile" => self.show_rename(context.path.clone(), window, cx),
            // `SynchronizeCurrentFileAction.synchronizeFiles`: the folders listed again, the
            // editors of changed files read again, and the files' VCS state refreshed.
            "SynchronizeCurrentFile" => {
                let paths = vec![context.path.clone()];
                self.project_view.update(cx, |view, cx| view.refresh(cx));
                self.editors.update(cx, |editors, cx| {
                    editors.close_missing(cx);
                    editors.reload(&paths, window, cx);
                });
                self.commit_view.update(cx, |view, cx| view.refresh(cx));
            }
            "RevealIn" => context_menus::reveal(&context.path),
            // `CopyReferencePopup`: a list of what to copy, under the Project view's selection.
            "CopyReferencePopupGroup" => {
                let position = self.project_view.read(cx).popup_location(cx).unwrap_or_default();
                self.show_copy_reference(context, position, window, cx);
            }
            "OpenInAssociatedApplication" => context_menus::open_in_associated_application(&context.path),
            // `CompareWithTheSameVersionAction`: the file against its `HEAD` revision.
            "Compare.SameVersion" => {
                if let Some(vcs) = &context.vcs
                    && let Some(head) = vcs.repository.head()
                {
                    let request = crate::change_diff::ChangeRequest::same_version(vcs.repository.root(), &vcs.relative, &head);
                    self.editors.update(cx, |editors, cx| editors.show_change_diff(vec![request], 0, DiffSource::Chain, window, cx));
                }
            }
            // `AnnotateToggleAction` on a file: its editor opens and toggles the annotation.
            "Annotate" => {
                let path = context.path.clone();
                self.editors.update(cx, |editors, cx| {
                    editors.open(path, window, cx);
                    editors.toggle_annotation(cx);
                });
            }
            // `ScheduleForAdditionAction`: `git add`, then the Commit tool window reads the state.
            "Git.Add" => {
                if let Some(vcs) = &context.vcs {
                    if let Err(error) = vcs.repository.add(std::slice::from_ref(&vcs.relative)) {
                        log::error!("cannot add {}: {error}", context.path.display());
                    }
                    self.commit_view.update(cx, |view, cx| view.refresh(cx));
                }
            }
            _ => log::info!("action {id} is not ported yet"),
        }
        cx.notify();
    }

    /// `DeleteHandler.deletePsiElement`: asks with `SafeDeleteDialog`, then deletes the files and
    /// closes their editors.
    fn confirm_delete(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let content = crate::dialogs::SafeDeleteContent::new(&paths);
        let content_size = content.preferred_size(window, cx);
        let content = cx.new(|_| content);
        let workbench = cx.weak_entity();
        let options = jolt_ui::dialog::DialogOptions {
            content_border: true,
            south_additional: None,
            do_not_ask: None,
            left_buttons: Vec::new(),
            pack: None,
            title: "Delete".into(),
            content: content.into(),
            content_size,
            content_min_size: None,
            buttons: vec![jolt_ui::dialog::DialogButton::new("Cancel"), jolt_ui::dialog::DialogButton::default("OK")],
            help: true,
            focus: None,
            error: None,
            before_close: None,
        };
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |result, cx| {
                if result != jolt_ui::dialog::DialogResult::Button(1) {
                    return;
                }
                crate::dialogs::delete_files(&paths);
                workbench
                    .update(cx, |this, cx| {
                        this.project_view.update(cx, |view, cx| view.refresh(cx));
                        this.editors.update(cx, |editors, cx| editors.close_missing(cx));
                        this.commit_view.update(cx, |view, cx| view.refresh(cx));
                    })
                    .ok();
            },
            cx,
        );
    }

    /// `RenameElementAction` on a file or folder (`PsiElementRenameHandler`): the Rename dialog, then
    /// the rename. Preview needs the refactoring preview, which Jolt does not have yet.
    fn show_rename(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let content = cx.new(|cx| crate::rename_dialog::RenameDialog::new(&path, cx));
        let content_size = content.read(cx).preferred_size(window, cx);
        let focus = content.read(cx).name_focus(cx);
        let (check, valid, result) = (content.downgrade(), content.downgrade(), content.clone());
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        let options = jolt_ui::dialog::DialogOptions {
            content_border: true,
            south_additional: None,
            do_not_ask: None,
            left_buttons: Vec::new(),
            pack: None,
            title: "Rename".into(),
            content: content.into(),
            content_size,
            content_min_size: None,
            buttons: vec![
                jolt_ui::dialog::DialogButton::new("Cancel"),
                jolt_ui::dialog::DialogButton::new("Preview").enabled_when(|_| false).unported(),
                // `RefactoringDialog.validateButtons`.
                jolt_ui::dialog::DialogButton::default("Refactor")
                    .enabled_when(move |cx| valid.upgrade().is_some_and(|dialog| dialog.read(cx).error(cx).is_none())),
            ],
            help: true,
            focus: Some(focus),
            error: Some(std::rc::Rc::new(move |cx| check.upgrade().and_then(|dialog| dialog.read(cx).error(cx)))),
            // `RefactoringDialog.doRefactorAction`: the rename runs while the dialog is open, which
            // closes once it has gone ahead (`setPrepareSuccessfulSwingThreadCallback`).
            before_close: Some(std::rc::Rc::new(move |closed, dialog_window, cx| {
                if closed != jolt_ui::dialog::DialogResult::Button(2) || result.read(cx).is_unchanged(cx) {
                    return true;
                }
                let (old, name) = (result.read(cx).path().to_path_buf(), result.read(cx).new_name(cx));
                let dialog = dialog_window.window_handle();
                cx.update_window(handle, |_, window, cx| {
                    workbench.update(cx, |this, cx| this.rename(old, name, dialog, window, cx)).unwrap_or(true)
                })
                .unwrap_or(true)
            })),
        };
        jolt_ui::dialog::DialogWrapper::open(options, window, |_, _| {}, cx);
    }

    /// `RenameProcessor.preprocessUsages` for a file or folder, then the rename; whether the Rename
    /// dialog closes. A file in the way may be overwritten (`CopyFilesOrDirectoriesHandler.checkFileExist`),
    /// the dialog closing after either answer; a folder in the way stops it with the dialog open
    /// (`PsiDirectoryImpl.checkSetName`).
    fn rename(&mut self, old: PathBuf, name: String, dialog: gpui::AnyWindowHandle, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let new = old.with_file_name(&name);
        if !new.exists() || is_same_file(&old, &new) {
            self.rename_now(old, new, false, window, cx);
            return true;
        }
        if old.is_dir() {
            crate::dialogs::show_refactoring_error("Rename", format!("Directory '{}' already exists.", new.display()), window, cx);
            return false;
        }
        let directory = old.parent().map(|parent| parent.display().to_string()).unwrap_or_default();
        let options = jolt_ui::alert_dialog::AlertOptions {
            do_not_ask: None,
            help: false,
            title: "Rename".into(),
            message: format!("File '{name}' already exists in directory '{directory}'").into(),
            options: vec!["Overwrite".into(), "Skip".into()],
            default: 0,
            icon: jolt_ui::alert_dialog::AlertIcon::Question,
        };
        let (workbench, owner) = (cx.weak_entity(), window.window_handle());
        jolt_ui::alert_dialog::AlertDialog::show(
            options,
            window,
            move |choice, cx| {
                // Cancelled is skipped (`SkipOverwriteChoice.askUser`).
                if choice == Some(0) {
                    cx.update_window(owner, |_, window, cx| {
                        workbench.update(cx, |this, cx| this.rename_now(old, new, true, window, cx)).ok();
                    })
                    .ok();
                }
                cx.update_window(dialog, |_, window, _| window.remove_window()).ok();
            },
            cx,
        );
        false
    }

    /// `RenameProcessor` for a file or folder: renamed on disk, the move recorded in Git
    /// (`GitVFSListener`), and the views following it.
    fn rename_now(&mut self, old: PathBuf, new: PathBuf, overwrite: bool, window: &mut Window, cx: &mut Context<Self>) {
        let name = |path: &Path| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        // `UsageViewUtil.getType`.
        let kind = if old.is_dir() { "directory" } else { "file" };
        // RefactoringBundle `renaming.0.1.to.2`.
        let command = format!("Renaming {kind} {} to {}", name(&old), name(&new));
        self.relocate(old, new, overwrite, command, window, cx);
    }

    /// Renames or moves a file or folder, and with it what refers to it as the language servers know it
    /// (`LspWillRenameFilesHandler`), all as one step to undo.
    pub(super) fn relocate(
        &mut self,
        old: PathBuf,
        new: PathBuf,
        overwrite: bool,
        command: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (old_path, new_path) = (old.clone(), new.clone());
        let finish = move |this: &mut Self, references: Vec<jolt_lsp::FileChange>, window: &mut Window, cx: &mut Context<Self>| {
            let rename = || jolt_lsp::FileChange::Rename { old: old.clone(), new: new.clone(), overwrite, ignore_if_exists: false };
            let is_inside = old.starts_with(&this.root) && new.starts_with(&this.root);
            let made = this.editors.update(cx, |editors, cx| {
                if !is_inside {
                    return editors.rename_file(&old, &new, cx).map_err(|error| error.to_string());
                }
                let with_references = references.iter().cloned().chain([rename()]).collect();
                match editors.make_changes(&command, true, with_references, window, cx) {
                    // The file is to be renamed all the same.
                    Err(error) if !references.is_empty() => {
                        log::error!("cannot change what refers to {}: {error}", old.display());
                        editors.make_changes(&command, true, vec![rename()], window, cx)
                    }
                    made => made,
                }
            });
            if let Err(error) = made {
                log::error!("cannot move {} to {}: {error}", old.display(), new.display());
                return notify_error(window, "file.operation", "File operation failed", &error, cx);
            }
            this.project_view.update(cx, |view, cx| {
                view.refresh(cx);
                view.select(&new, cx);
            });
            this.commit_view.update(cx, |view, cx| view.refresh(cx));
        };
        let asked = self.language_servers.update(cx, |servers, cx| {
            let answer = servers.will_rename(&old_path, &new_path, cx)?;
            // LspBundle `lsp.will.rename.files.progress.title`.
            Some(servers.wait_for("Collecting references\u{2026}", answer, cx))
        });
        let Some(asked) = asked else { return finish(self, Vec::new(), window, cx) };
        cx.spawn_in(window, async move |this, cx| {
            // Without them if that is cancelled (`lsp.will.rename.files.skip`).
            let references = asked.await.unwrap_or_default();
            this.update_in(cx, |this, window, cx| finish(this, references, window, cx)).ok();
        })
        .detach();
    }

    /// `RollbackChangesDialog.rollbackChanges`: the repository's changes, `include` (paths from its
    /// root) checked; Rollback rolls the checked ones back.
    fn show_rollback(&mut self, repository: jolt_git::Repository, include: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let content = cx.new(|cx| crate::rollback_dialog::RollbackDialog::new(repository, &root, &include, cx));
        let focus = content.read(cx).tree_focus(cx);
        let enabled = content.downgrade();
        let result_content = content.clone();
        let workbench = cx.weak_entity();
        let options = jolt_ui::dialog::DialogOptions {
            content_border: true,
            south_additional: None,
            do_not_ask: None,
            left_buttons: Vec::new(),
            pack: None,
            title: "Rollback Changes".into(),
            content: content.into(),
            content_size: crate::rollback_dialog::RollbackDialog::preferred_size(),
            content_min_size: None,
            buttons: vec![
                jolt_ui::dialog::DialogButton::new("Close"),
                jolt_ui::dialog::DialogButton::default("Rollback")
                    .enabled_when(move |cx| enabled.upgrade().is_some_and(|content| content.read(cx).has_included())),
            ],
            help: false,
            focus: Some(focus),
            error: None,
            before_close: None,
        };
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |result, cx| {
                if result != jolt_ui::dialog::DialogResult::Button(1) {
                    return;
                }
                if let Err(error) = result_content.read(cx).rollback() {
                    log::error!("cannot roll back: {error}");
                }
                workbench
                    .update(cx, |this, cx| {
                        this.commit_view.update(cx, |view, cx| view.refresh(cx));
                        this.project_view.update(cx, |view, cx| view.refresh(cx));
                    })
                    .ok();
            },
            cx,
        );
    }

    /// `GitUnstash`: the Unstash Changes dialog (`GitUnstashDialog`); Apply Stash, Pop Stash or
    /// Branch runs `GitStashOperations.unstash`.
    fn unstash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use crate::unstash_dialog::{UnstashDialog, UnstashRequest};
        let Some(repository) = jolt_git::Repository::discover(&self.root) else { return };
        let content = cx.new(|cx| UnstashDialog::new(&repository, cx));
        cx.subscribe_in(&content, window, |_, dialog, request: &UnstashRequest, window, cx| {
            let repository = dialog.read(cx).repository().clone();
            let dialog = dialog.downgrade();
            let refresh = move |cx: &mut App| {
                dialog.update(cx, |dialog, cx| dialog.refresh_stash_list(cx)).ok();
            };
            let ask = |title: String, message: String, icon| jolt_ui::alert_dialog::AlertOptions {
                title: title.into(),
                message: message.into(),
                // `MessageDialogBuilder.yesNo`: CommonBundle's `&Yes` and `&No`.
                options: vec!["&Yes".into(), "&No".into()],
                default: 0,
                icon,
                do_not_ask: None,
                help: false,
            };
            match request {
                // `GitStashOperations.viewStash`: the stash's changes against its first parent.
                UnstashRequest::View(stash) => {
                    let root = repository.root().to_path_buf();
                    let parent = repository.resolve(&format!("{}^1", stash.hash));
                    let chain = repository
                        .commit_changes(&stash.hash)
                        .unwrap_or_default()
                        .iter()
                        .map(|change| crate::change_diff::ChangeRequest::committed(&root, change, &stash.hash, parent.as_deref()))
                        .collect();
                    crate::diff_window::open(chain, 0, cx);
                }
                // `dropStashWithConfirmation`: GitBundle `unstash.drop.confirmation.*`.
                UnstashRequest::Drop(stash) => {
                    let options = ask(
                        format!("Remove Stash {}?", stash.stash),
                        format!("Do you want to remove {}?\n\"{}\"", stash.stash, stash.message),
                        jolt_ui::alert_dialog::AlertIcon::Question,
                    );
                    let name = stash.stash.clone();
                    jolt_ui::alert_dialog::AlertDialog::show(
                        options,
                        window,
                        move |choice, cx| {
                            if choice == Some(0) {
                                if let Err(error) = repository.stash_drop(&name) {
                                    log::error!("cannot drop {name}: {error}");
                                }
                                refresh(cx);
                            }
                        },
                        cx,
                    );
                }
                // `clearStashesWithConfirmation`: GitBundle `unstash.clear.confirmation.*`.
                UnstashRequest::Clear => {
                    let options = ask(
                        "Remove All Stashes?".into(),
                        "Remove all stashes? This cannot be undone.".into(),
                        jolt_ui::alert_dialog::AlertIcon::Warning,
                    );
                    jolt_ui::alert_dialog::AlertDialog::show(
                        options,
                        window,
                        move |choice, cx| {
                            if choice == Some(0) {
                                if let Err(error) = repository.stash_clear() {
                                    log::error!("cannot clear stashes: {error}");
                                }
                                refresh(cx);
                            }
                        },
                        cx,
                    );
                }
            }
        })
        .detach();
        let focus = content.read(cx).focus(cx);
        let size = content.read(cx).preferred_size(window, cx);
        let min_size = content.read(cx).minimum_size(window, cx);
        let text = content.downgrade();
        let enabled = content.downgrade();
        let error = content.downgrade();
        let result_content = content.clone();
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        let options = jolt_ui::dialog::DialogOptions {
            // `DialogWrapper`'s default content pane border, which `GitUnstashDialog` keeps.
            content_border: true,
            south_additional: None,
            do_not_ask: None,
            left_buttons: Vec::new(),
            pack: None,
            // GitBundle `unstash.title`.
            title: "Unstash Changes".into(),
            content: content.into(),
            content_size: size,
            content_min_size: Some(min_size),
            buttons: vec![
                // `CommonBundle.getCloseButtonText`.
                jolt_ui::dialog::DialogButton::new("Close"),
                jolt_ui::dialog::DialogButton::default("Apply Stash")
                    .label_when(move |cx| text.upgrade().map_or_else(|| "Apply Stash".into(), |content| content.read(cx).ok_text(cx)))
                    .enabled_when(move |cx| enabled.upgrade().is_some_and(|content| content.read(cx).can_apply(cx))),
            ],
            // `getHelpId`: `reference.VersionControl.Git.Unstash`.
            help: true,
            focus: Some(focus),
            error: Some(std::rc::Rc::new(move |cx| error.upgrade().and_then(|content| content.read(cx).error(cx)))),
            before_close: None,
        };
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |result, cx| {
                if result != jolt_ui::dialog::DialogResult::Button(1) {
                    return;
                }
                let dialog = result_content.read(cx);
                let Some(stash) = dialog.selected_stash(cx) else { return };
                let repository = dialog.repository().clone();
                let branch = dialog.branch_text(cx);
                let (pop, reinstate) = (dialog.pop(), dialog.reinstate_index());
                // `GitStashOperations.unstash`: `git stash branch`, or apply or pop.
                let result = if branch.is_empty() {
                    repository.unstash(Some(&stash.stash), pop, reinstate)
                } else {
                    repository.stash_branch(&branch, &stash.stash).map_err(|error| jolt_git::StashPopFailure::Error(error.0))
                };
                handle
                    .update(cx, |_, window, cx| match result {
                        // GitBundle `unstash.stash.applied`.
                        Ok(()) => notify_success(window, "git.unstash.patch.applied", "", "Stash successfully applied", cx),
                        // GitBundle `unstash.dialog.unresolved.conflict.warning.notification.*`:
                        // the merge dialog isn't ported, so the conflicts stay.
                        Err(jolt_git::StashPopFailure::Conflicts) => notify_error(
                            window,
                            "git.unstash.unresolved.conflicts",
                            "Conflicts were not resolved during unstash",
                            "Unstash is not complete, you have unresolved merges in your working tree.",
                            cx,
                        ),
                        // GitBundle `notification.title.unstash.failed.index.conflict`.
                        Err(jolt_git::StashPopFailure::IndexConflict(message)) => {
                            notify_error(window, "git.unstash.failed", "Unstash failed due to an index conflict", &message, cx)
                        }
                        // GitBundle `notification.title.unstash.failed`.
                        Err(jolt_git::StashPopFailure::Error(message)) => {
                            notify_error(window, "git.unstash.failed", "Unstash failed", &message, cx)
                        }
                        Err(_) => notify_error(
                            window,
                            "git.unstash.failed",
                            "Unstash failed",
                            "Your local changes would be overwritten by unstash.",
                            cx,
                        ),
                    })
                    .ok();
                workbench
                    .update(cx, |this, cx| {
                        this.commit_view.update(cx, |view, cx| view.refresh(cx));
                        this.project_view.update(cx, |view, cx| view.refresh(cx));
                    })
                    .ok();
            },
            cx,
        );
    }

    /// The commits table's popup menu (`Vcs.Log.ContextMenu`) for the selected commits: copying
    /// their hashes, going to a single commit's parent or child, cherry-picking and reverting
    /// them; the rest disabled. Actions that take one commit are disabled for several, and the
    /// checkout group hides.
    fn show_log_menu(&mut self, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let (commits, editable, rebase_onto) = {
            let log = self.log_view.read(cx);
            (log.action_commits(), log.commits_editable(), log.rebase_onto_text())
        };
        let Some(commit) = commits.first().cloned() else { return };
        let single = commits.len() == 1;
        // `VcsCherryPickAction` and `GitRevertAction` don't take merge commits.
        let merge = commits.iter().any(|commit| commit.parents.len() > 1);
        let branches = self.log_view.read(cx).checkout_branches(&commit.hash);
        let short = commit.hash.chars().take(8).collect::<String>();
        let count = commits.len();
        let entries = jolt_ui::popup_menu::present(
            jolt_ui::popup_menu::ActionGroups::entries_at("Vcs.Log.ContextMenu", "Vcs.Log.ContextMenu", cx),
            &|item| {
                use jolt_ui::popup_menu::{MenuEntry, MenuItem};
                match item.id.as_ref() {
                    // `GitCheckoutActionGroup`, for one commit: the commit's other local branches
                    // and the revision, in a submenu when there are branches, else the revision
                    // alone (Checkout Revision, `GitCheckoutRevisionAction`'s own text).
                    "Git.CheckoutGroup" if !single => return false,
                    "Git.CheckoutGroup" => {
                        if branches.is_empty() {
                            *item =
                                MenuItem { enabled: false, unported: true, ..MenuItem::new("Git.CheckoutRevision", "Checkout Revision") };
                        } else {
                            let mut children: Vec<MenuEntry> = branches
                                .iter()
                                .map(|branch| {
                                    MenuEntry::Item(MenuItem {
                                        enabled: false,
                                        unported: true,
                                        ..MenuItem::new("GitCheckoutAction", branch.clone())
                                    })
                                })
                                .collect();
                            children.push(MenuEntry::Item(MenuItem {
                                enabled: false,
                                unported: true,
                                ..MenuItem::new("Git.CheckoutRevision", format!("Revision '{short}'"))
                            }));
                            item.text = "Checkout".into();
                            item.submenu = Some(children);
                        }
                    }
                    "Git.CheckoutRevision" | "GitCheckoutAction" => {}
                    // `GitSingleCommitEditingAction`s (`Prohibited` unless one commit is selected)
                    // and Compare with Local (`ShowDiffAfterWithLocalAction`'s log provider) hide
                    // for several commits.
                    "Vcs.ShowDiffWithLocal"
                    | "Git.Uncommit"
                    | "Git.Reword.Commit"
                    | "Git.Fixup.To.Commit"
                    | "Git.Squash.Into.Commit"
                    | "Git.Interactive.Rebase"
                        if !single =>
                    {
                        return false;
                    }
                    // `VcsLogCompareRevisionsAction`: two commits.
                    "Vcs.Log.CompareRevisions" => return count == 2,
                    // `GitSquashLogAction`: hidden for one commit once the commits can be edited.
                    "Git.Squash.Commits" => return !(editable && single),
                    // `GitDropLogAction`: `rebase.log.drop.action.custom.text` once the commits can
                    // be edited, else the action's own text.
                    "Git.Drop.Commits" if editable && single => item.text = "Drop Commit".into(),
                    "Vcs.CopyRevisionNumberAction" => item.set_enabled(true),
                    "Vcs.Log.GoToParent" | "Vcs.Log.GoToChild" => item.set_enabled(single),
                    // `VcsCherryPickAction.update`: the Git cherry-picker's title (DvcsBundle
                    // `cherry.pick.action.text`).
                    "Vcs.CherryPick" => {
                        item.text = "Cherry-Pick".into();
                        item.set_enabled(!merge);
                    }
                    // GitBundle `action.Git.Revert.In.Log.template.text`.
                    "Git.Revert.In.Log" => {
                        item.text = if single { "Revert Commit" } else { "Revert Commits" }.into();
                        item.set_enabled(!merge);
                    }
                    _ => {}
                }
                true
            },
        );
        // `Git.BranchOperationGroup` (`GitLogBranchOperationsActionGroup`), before New Branch:
        // only its rebase onto the commit, for a commit without other branches.
        let mut entries = entries;
        if let Some(text) = rebase_onto {
            use jolt_ui::popup_menu::{MenuEntry, MenuItem};
            let at = entries
                .iter()
                .position(|entry| matches!(entry, MenuEntry::Item(item) if item.id == "Git.CreateNewBranch.FromCommit"))
                .unwrap_or(entries.len());
            entries.insert(
                at,
                MenuEntry::Item(MenuItem { enabled: false, unported: true, ..MenuItem::new("GitRebaseOntoCommitAction", text) }),
            );
        }
        jolt_ui::popup_menu::ContextMenu::show(
            self,
            |this| &mut this.context_menu,
            entries,
            position,
            move |this, id, window, cx| match id.as_ref() {
                // `CopyRevisionNumberAction`: the full hashes from the oldest, a space between them.
                "Vcs.CopyRevisionNumberAction" => {
                    let hashes: Vec<&str> = commits.iter().rev().map(|commit| commit.hash.as_str()).collect();
                    jolt_ui::clipboard::write(hashes.join(" "), cx)
                }
                "Vcs.Log.GoToParent" | "Vcs.Log.GoToChild" => {
                    let parent = id == "Vcs.Log.GoToParent";
                    this.log_view.update(cx, |log, cx| log.go_to_relative(parent, cx));
                }
                "Vcs.CherryPick" => this.apply_commits(true, window, cx),
                "Git.Revert.In.Log" => this.apply_commits(false, window, cx),
                _ => log::info!("action {id} is not ported yet"),
            },
            window,
            cx,
        );
    }

    /// `GitApplyChangesProcess` for the selected commits, one at a time: cherry-picks from the
    /// oldest (`VcsCherryPickManager` reverses the selection), each one's suffix as
    /// `GitCherryPicker.shouldAddSuffix` decides, or reverts from the newest (`GitRevertProcess`);
    /// until one stops on conflicts or fails, then the notification of how it went, with the
    /// commits done before it (`getSuccessfulCommitDetailsIfAny`).
    fn apply_commits(&mut self, cherry_pick: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut commits = self.log_view.read(cx).action_commits();
        if commits.is_empty() || commits.iter().any(|commit| commit.parents.len() > 1) {
            return;
        }
        if cherry_pick {
            commits.reverse();
        }
        let Some(repository) = jolt_git::Repository::discover(&self.root) else { return };
        let suffix = cx.try_global::<jolt_settings::GitOptions>().is_some_and(|options| options.cherry_pick_suffix);
        // GitBundle `cherry.pick.name` and `revert.operation.name`, capitalized in the titles
        // (`apply.changes.operation.*`).
        let (operation, name) = if cherry_pick { ("cherry-pick", "Cherry-pick") } else { ("revert", "Revert") };
        let id = if cherry_pick { "git.cherry.pick" } else { "git.revert" };
        // `commitDetails`: the short hash and the subject.
        let details = |commit: &jolt_git::Commit| format!("{} {}", crate::change_diff::short_hash(&commit.hash), commit.subject);
        let mut done: Vec<String> = Vec::new();
        for commit in &commits {
            let result = if cherry_pick {
                repository.cherry_pick(&commit.hash, suffix && repository.is_published(&commit.hash))
            } else {
                repository.revert_commit(&commit.hash)
            };
            let description = details(commit);
            // GitBundle `apply.changes.operation.successful.for.commits`, under the rule
            // (`UIUtil.HR`, a line break here).
            let earlier = if done.is_empty() {
                String::new()
            } else {
                let noun = if done.len() == 1 { "commit" } else { "commits" };
                format!("\nHowever, {operation} succeeded for the following {noun}:\n{}", done.join("\n"))
            };
            let failure = match result {
                Ok(()) => {
                    done.push(description);
                    continue;
                }
                // The merge dialog isn't ported: the conflicts stay for the Commit window and Abort.
                Err(jolt_git::UpdateFailure::Conflicts) => (
                    format!("{name} was performed with conflicts"),
                    format!("{description}\nThere are unresolved conflicts in the working tree.{earlier}"),
                ),
                Err(jolt_git::UpdateFailure::LocalChangesOverwritten(files)) => (
                    format!("{name} failed"),
                    format!("Your local changes would be overwritten by {operation}:\n{}{earlier}", files.join("\n")),
                ),
                Err(jolt_git::UpdateFailure::UntrackedOverwritten) => {
                    (format!("{name} failed"), format!("Untracked working tree files would be overwritten.{earlier}"))
                }
                Err(jolt_git::UpdateFailure::Error(message)) => (format!("{name} failed"), format!("{message}{earlier}")),
            };
            notify_error(window, id, &failure.0, &failure.1, cx);
            self.log_view.update(cx, |log, cx| log.refresh(cx));
            self.commit_view.update(cx, |view, cx| view.refresh(cx));
            return;
        }
        notify_success(window, id, &format!("{name} successful"), &done.join("\n"), cx);
        self.log_view.update(cx, |log, cx| log.refresh(cx));
        self.commit_view.update(cx, |view, cx| view.refresh(cx));
    }

    /// `CopyReferencePopup`: the list of what to copy for a file, at `position`.
    fn show_copy_reference(&mut self, context: &FileContext, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let files = if context.selection.is_empty() { std::slice::from_ref(&context.path) } else { &context.selection };
        context_menus::show_copy_reference(self, |this| &mut this.context_menu, files, self.root.clone(), position, window, cx);
    }

    /// Opens `path` in the editor area.
    pub fn open_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.editors.update(cx, |editors, cx| editors.open(path, window, cx));
        cx.notify();
    }

    fn focus_handle_of(&self, id: &str, cx: &App) -> Option<FocusHandle> {
        if id == layout::PROJECT {
            Some(self.project_view.focus_handle(cx))
        } else if id == "Commit" {
            Some(self.commit_view.focus_handle(cx))
        } else if id == layout::FIND {
            self.usage_views.read(cx).focus_handle(cx)
        } else if id == layout::HIERARCHY {
            self.hierarchy_views.read(cx).focus_handle(cx)
        } else if id == layout::PROBLEMS {
            Some(self.problems_view.focus_handle(cx))
        } else if id == layout::STRUCTURE {
            Some(self.structure_view.focus_handle(cx))
        } else {
            self.focus_handles.get(id).cloned()
        }
    }

    /// Whether the tool window `id` holds the focus: it is the active tool window.
    fn is_active(&self, id: &str, window: &Window, cx: &App) -> bool {
        self.focus_handle_of(id, cx).is_some_and(|handle| handle.contains_focused(window, cx))
    }

    fn activate(&self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(handle) = self.focus_handle_of(id, cx) {
            handle.focus(window, cx);
        }
    }

    /// A stripe button click: shows and activates a hidden tool window (hiding the one sharing its
    /// place), activates a visible one, and hides the active one, returning focus to the editor.
    fn stripe_button_clicked(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.tool_windows.iter().find(|tw| tw.id == id && self.available(tw)).cloned() else { return };
        // A floating tool window shows in its window, leaving the docked ones as they are.
        if let Some(float) = self.floating.get(id).copied() {
            if float.update(cx, |_, w, _| w.is_window_active()).unwrap_or(false) {
                self.hide_tool_window(id, window, cx);
            } else {
                let _ = float.update(cx, |_, w, _| w.activate_window());
            }
            return;
        }
        if !target.floating && target.visible && self.is_active(id, window, cx) {
            self.hide_tool_window(id, window, cx);
            return;
        }
        if self.make_visible(id, window, cx) {
            self.activate(id, window, cx);
        }
        cx.notify();
    }

    /// `ToolWindowManager.showToolWindow`: the tool window shown, hiding the one in its place,
    /// without taking the focus. False when it floats, its window opened instead.
    pub(super) fn make_visible(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(target) = self.tool_windows.iter().find(|tw| tw.id == id && self.available(tw)).cloned() else { return false };
        if id == "Commit" && !target.visible {
            self.commit_view.update(cx, |view, cx| view.refresh(cx));
        }
        if id == "Version Control" && !target.visible {
            self.log_view.update(cx, |view, cx| view.refresh(cx));
        }
        if target.floating {
            if let Some(tw) = self.tool_windows.iter_mut().find(|tw| tw.id == id) {
                tw.visible = true;
            }
            self.open_floating(id, window, cx);
            cx.notify();
            return false;
        }
        if !target.visible {
            // `ToolWindowPane.setWeight`: the area takes its weight of the frame's size.
            let viewport = window.viewport_size();
            match target.anchor {
                Anchor::Left => self.left_width = (viewport.width * self.left_weight).floor(),
                Anchor::Right => self.right_width = (viewport.width * self.right_weight).floor(),
                Anchor::Bottom => self.bottom_height = (viewport.height * self.bottom_weight).floor(),
            }
        }
        for tw in &mut self.tool_windows {
            if tw.id == id {
                tw.visible = true;
            } else if tw.anchor == target.anchor && tw.split == target.split && !tw.floating {
                tw.visible = false;
            }
        }
        cx.notify();
        true
    }

    /// `ToolWindow.activate`: shows the tool window if hidden and activates it, never hiding it.
    fn show_tool_window(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(float) = self.floating.get(id) {
            let _ = float.update(cx, |_, w, _| w.activate_window());
            return;
        }
        if self.tool_windows.iter().any(|tw| tw.id == id && tw.visible) {
            self.activate(id, window, cx);
            cx.notify();
        } else {
            self.stripe_button_clicked(id, window, cx);
        }
    }

    fn show_commit_tool_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_tool_window("Commit", window, cx);
    }

    pub(super) fn hide_tool_window(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        // From a floating tool window's header: it runs in the frame's window.
        if window.window_handle() != self.main_window {
            let (main, this) = (self.main_window, cx.entity());
            cx.defer(move |cx| {
                let _ = main.update(cx, |_, window, cx| this.update(cx, |this, cx| this.hide_tool_window(id, window, cx)));
            });
            return;
        }
        // A floating tool window closes its window and stays floating, to float again when shown.
        let float = self.floating.get(id).copied();
        let was_active = match float {
            Some(float) => float.update(cx, |_, w, _| w.is_window_active()).unwrap_or(false),
            None => self.is_active(id, window, cx),
        };
        self.close_floating(id, cx);
        if let Some(tw) = self.tool_windows.iter_mut().find(|tw| tw.id == id) {
            tw.visible = false;
        }
        if was_active {
            if float.is_some() {
                window.activate_window();
            }
            self.editors.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    /// Whether the tool window exists in this project: Git's only in a trusted one
    /// (`VcsToolWindowFactory.canBeAvailableInProject`).
    pub(super) fn available(&self, tool: &ToolWindowInfo) -> bool {
        self.trusted || !matches!(tool.id, "Commit" | VCS_TOOL_WINDOW)
    }

    /// The project was trusted, or no longer is (`TrustedProjectsListener`): the banner goes, and
    /// Git starts or stops (`NewMappings`).
    fn trust_changed(&mut self, cx: &mut Context<Self>) {
        let trusted = jolt_settings::trusted_projects::is_trusted(&self.root);
        if self.trusted == trusted {
            return;
        }
        self.trusted = trusted;
        self.refresh_branch(cx);
        self.editors.update(cx, |editors, cx| {
            editors.reload_line_status_bases(cx);
            cx.notify();
        });
        self.project_view.update(cx, |view, cx| view.refresh(cx));
        self.language_servers.update(cx, |servers, cx| servers.sync(cx));
        cx.notify();
    }

    fn visible(&self, anchor: Anchor) -> Vec<&ToolWindowInfo> {
        let mut visible: Vec<&ToolWindowInfo> =
            self.tool_windows.iter().filter(|tw| tw.anchor == anchor && tw.visible && !tw.floating && self.available(tw)).collect();
        visible.sort_by_key(|tw| tw.split);
        visible
    }

    fn render_stripe(&self, side: Anchor, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let left = side == Anchor::Left;
        // The left stripe also holds the bottom tool windows; split bottom ones go right.
        let (top_anchor, bottom_split) = if left { (Anchor::Left, false) } else { (Anchor::Right, true) };
        // The dragged tool window leaves its stripe while it moves (`startDrag`).
        let dragged = self.stripe_drag.as_ref().map(|drag| drag.id);
        let target = self.stripe_drag.as_ref().and_then(|drag| drag.target);
        let on_stripe = |tw: &&ToolWindowInfo| tw.on_stripe && self.available(tw) && Some(tw.id) != dragged;
        let dropping_here = target.is_some_and(|t| t.anchor == top_anchor);
        let top: Vec<_> = self.tool_windows.iter().filter(|tw| tw.anchor == top_anchor && !tw.split).filter(on_stripe).collect();
        let top_split: Vec<_> = self.tool_windows.iter().filter(|tw| tw.anchor == top_anchor && tw.split).filter(on_stripe).collect();
        // The bottom group stacks up from the bottom edge: the first tool window is lowest.
        let bottom: Vec<_> =
            self.tool_windows.iter().filter(|tw| tw.anchor == Anchor::Bottom && tw.split == bottom_split).filter(on_stripe).rev().collect();
        // `MoreSquareStripeButton.isAvailable`: while some tool window has no stripe button.
        let more = left && self.tool_windows.iter().any(|tw| !tw.on_stripe);

        let cell = tool_window::stripe::button_size(theme);
        let mut stripe = div()
            // The stripe's border toward the content: 1px, transparent in Islands; the right
            // stripe's is at its left (`ToolWindowRightToolbar`'s `customLineLeft`).
            .w(cell.width + px(1.))
            .when(!left, |d| d.pl(px(1.)))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .when(!theme.is_islands(), |d| d.bg(tool_window::stripe::background(theme)))
            // `ToolWindowToolbar`'s top wrapper: a line along its top in the main toolbar's border
            // color (transparent in Islands) over the top buttons.
            .child(div().w(cell.width).h(px(1.)).flex_none().bg(main_toolbar_theme::border_color(theme)))
            .children(self.stripe_group_elements(top, (top_anchor, false), target, left, window, cx))
            // `getButtonsToLayOut`: during a drag the separator shows even without split buttons,
            // in its drag-and-drop color, with the empty half's placeholder below it.
            // (`processDrop`: the stripe the drop goes to).
            .when(!top_split.is_empty() || dropping_here, |d| d.child(stripe_separator(theme, left, dropping_here && top_split.is_empty())))
            .when(dropping_here && top_split.is_empty() && target.is_none_or(|t| (t.anchor, t.split) != (top_anchor, true)), |d| {
                d.child(stripe_drag::split_placeholder(theme))
            })
            .children(self.stripe_group_elements(top_split, (top_anchor, true), target, left, window, cx));
        if more {
            // `ShowMoreToolWindowsAction`: lists those without a stripe button, beside the stripe
            // level with the button.
            let bounds = self.stripe_bounds.clone();
            // `MoreSquareStripeButton.updateToolTipText`: beside the button, at once.
            let help = HelpTooltip::new(
                ActionTexts::message("messages.UIBundle", "tool.window.new.stripe.more.title", &[], cx).unwrap_or_default(),
            )
            .location(if left { jolt_ui::help_tooltip::Alignment::Right } else { jolt_ui::help_tooltip::Alignment::Left })
            .initial_delay(std::time::Duration::ZERO)
            .hide_delay(std::time::Duration::ZERO);
            stripe = stripe.child(
                help.wrap(
                    stripe_cell(theme, left)
                        .id("stripe-more-cell")
                        .relative()
                        .child(
                            gpui::canvas(move |cell, _, _| _ = bounds.borrow_mut().insert(MORE_TOOL_WINDOWS, cell), |_, _, _, _| {})
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full(),
                        )
                        .child(
                            ActionButton::new("stripe-more", general::MORE_HORIZONTAL_20)
                                .size(stripe_button_size(theme, left))
                                .icon_size(tool_window::stripe::icon_size(theme))
                                .radius(tool_window::stripe::button_radius(theme))
                                .hover_background(tool_window::stripe::button_hover_background(theme))
                                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.show_more_tool_windows(window, cx))),
                        ),
                    "stripe-more-cell",
                ),
            );
        }
        // The bottom group stacks up from the bottom: its visual order is the reverse of its own.
        let bottom = self.stripe_group_elements(bottom, (Anchor::Bottom, bottom_split), target, left, window, cx);
        let columns = self.stripe_bounds.clone();
        let column_id = if left { stripe_drag::LEFT_COLUMN } else { stripe_drag::RIGHT_COLUMN };
        stripe
            .relative()
            // The column's bounds, for the drop zones (`StripeV2.containsPoint`).
            .child(
                gpui::canvas(move |bounds, _, _| _ = columns.borrow_mut().insert(column_id, bounds), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .child(div().flex_1())
            .children(bottom)
    }

    /// A stripe group's buttons top to bottom, with the dragged button's slot when the drop goes
    /// there (`AbstractDroppableStripe.layoutDragButton`).
    fn stripe_group_elements(
        &self,
        group: Vec<&ToolWindowInfo>,
        (anchor, split): (Anchor, bool),
        target: Option<stripe_drag::DropTarget>,
        left: bool,
        window: &Window,
        cx: &Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let theme = cx.theme();
        let mut elements: Vec<gpui::AnyElement> = group.into_iter().map(|tw| self.stripe_button(tw, left, window, cx)).collect();
        if let Some(target) = target.filter(|t| t.anchor == anchor && t.split == split) {
            let slot = stripe_drag::drop_slot(theme, left);
            // A slot of the empty split half shows the placeholder over it.
            let slot = if split && anchor != Anchor::Bottom && elements.is_empty() {
                slot.relative().child(stripe_drag::split_placeholder(theme).absolute().top_0().left_0())
            } else {
                slot
            };
            elements.insert(target.slot.min(elements.len()), slot.into_any_element());
        }
        elements
    }

    /// `ShowMoreToolWindowsAction`: the tool windows without a stripe button
    /// (`ToolWindowsGroup.getToolWindowActions` skipping those shown), by their ⌘ digit and then
    /// their id, at least 300 wide, at the stripe's right edge level with the More button.
    /// Choosing one shows it, which puts its button on its stripe.
    fn show_more_tool_windows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use jolt_ui::list_popup::{ListEntry, ListItem, ListStyle, PopupWindow};
        const MIN_POPUP_WIDTH: f32 = 300.;
        let Some(button) = self.stripe_bounds.borrow().get(MORE_TOOL_WINDOWS).copied() else { return };
        // `ActivateToolWindowAction.Manager.getActionIdForToolWindow`: spaces left out.
        let action_id = |id: &str| format!("Activate{}ToolWindow", id.replace(' ', ""));
        let mut windows: Vec<(&'static str, SharedString, &'static str, Option<SharedString>)> = self
            .tool_windows
            .iter()
            .filter(|tw| !tw.on_stripe && self.available(tw))
            // These aren't available before they have a tab.
            .filter(|tw| tw.id != layout::FIND || !self.usage_views.read(cx).contents().tabs.is_empty())
            .filter(|tw| tw.id != layout::HIERARCHY || !self.hierarchy_views.read(cx).contents().tabs.is_empty())
            .map(|tw| (tw.id, tw.title.clone(), tw.small_icon, jolt_ui::popup_menu::ActionShortcuts::text(&action_id(tw.id), cx)))
            .collect();
        // `comparingMnemonic`: the ⌘ digit's, then the id ignoring case.
        let mnemonic = |shortcut: &Option<SharedString>| {
            shortcut.as_ref().and_then(|text| text.strip_prefix('\u{2318}')).and_then(|digit| digit.parse::<u32>().ok()).unwrap_or(u32::MAX)
        };
        windows.sort_by(|a, b| mnemonic(&a.3).cmp(&mnemonic(&b.3)).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
        let entries = windows
            .into_iter()
            .map(|(id, title, icon, shortcut)| ListEntry::Item(ListItem { icon: Some(icon.into()), shortcut, ..ListItem::new(id, title) }))
            .collect();
        let origin = window.bounds().origin + gpui::point(button.left() + button.size.width + px(1.), button.top());
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        let popup = PopupWindow::open(
            None,
            entries,
            ListStyle { min_width: MIN_POPUP_WIDTH, ..Default::default() },
            origin,
            window,
            move |id, cx| {
                cx.update_window(handle, |_, window, cx| {
                    workbench
                        .update(cx, |this, cx| {
                            if let Some(tw) = this.tool_windows.iter_mut().find(|tw| tw.id == id.as_ref()) {
                                tw.on_stripe = true;
                                let id = tw.id;
                                this.show_tool_window(id, window, cx);
                            }
                        })
                        .ok();
                })
                .ok();
            },
            cx,
        );
        self.toolbar_popup = Some(popup);
    }

    /// A tool window's stripe button (`SquareStripeButtonLook`): selected while the tool window is
    /// active, pushed while it is visible without focus.
    /// A stripe button, marked as unported while its tool window has no content.
    fn stripe_button(&self, tw: &ToolWindowInfo, left: bool, window: &Window, cx: &Context<Self>) -> gpui::AnyElement {
        let unported = !crate::tool_window::has_content(tw.id);
        jolt_ui::unported::wrap(self.stripe_button_inner(tw, left, window, cx), unported)
    }

    fn stripe_button_inner(&self, tw: &ToolWindowInfo, left: bool, window: &Window, cx: &Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let id = tw.id;
        let active = tw.visible && self.is_active(id, window, cx);
        let bounds = self.stripe_bounds.clone();
        let (workbench, drag_icon) = (cx.weak_entity(), tw.icon);
        // `SquareStripeButton.updateToolTipText`: the title and the activation action's shortcut
        // (`ActivateToolWindowAction.getActionIdForToolWindow`), beside the button (the whole
        // cell) on the stripe's inner side, shown and hidden at once.
        let help = jolt_ui::help_tooltip::HelpTooltip::new(tw.title.clone())
            .shortcut(jolt_ui::popup_menu::ActionShortcuts::text(&format!("Activate{}ToolWindow", id.replace(' ', "")), cx))
            .location(if left { jolt_ui::help_tooltip::Alignment::Right } else { jolt_ui::help_tooltip::Alignment::Left })
            .initial_delay(std::time::Duration::ZERO)
            .hide_delay(std::time::Duration::ZERO);
        let cell_id = SharedString::from(format!("drag-{id}"));
        let cell = stripe_cell(theme, left)
            .id(cell_id.clone())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, _| this.stripe_press = Some(event.position)),
            )
            // `ToolWindowDragHelper.startDrag`: the button's image where the button was, the point
            // pressed under the pointer. gpui starts the drag a few pixels on, from where it is then.
            .on_drag(docking::ToolDrag(id), move |_, offset, window, cx| {
                let grab = workbench
                    .update(cx, |this, cx| {
                        let cell = this.stripe_bounds.borrow().get(id).copied();
                        let grab = match (this.stripe_press, cell) {
                            (Some(press), Some(cell)) => press - cell.origin,
                            _ => offset,
                        };
                        this.start_stripe_drag(id, grab, cx);
                        grab
                    })
                    .unwrap_or(offset);
                // `initialOffset`: from the image, which is the button inside its icon padding.
                let padding = tool_window::stripe::icon_padding(cx.theme(), left);
                stripe_drag::StripeDragImage::start(drag_icon, left, grab - gpui::point(padding.left, padding.top), offset, window, cx)
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    this.tool_options(id, ToolMenu::Stripe, event.position, window, cx)
                }),
            )
            .relative()
            // Where the button is, for the balloons that point at it.
            .child(
                gpui::canvas(
                    move |cell, _, _| {
                        bounds.borrow_mut().insert(id, cell);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .child(
                ActionButton::new(SharedString::from(format!("stripe-{id}")), tw.icon)
                    .draggable()
                    // `ProblemsViewIconUpdater`: a badge while there are errors in the project.
                    .badge(
                        (id == layout::PROBLEMS && self.problems_view.read(cx).count(crate::problems_view::Tab::ProjectErrors) > 0).then(
                            || {
                                // `JBUI.CurrentTheme.IconBadge.ERROR`.
                                theme.color_or("IconBadge.errorBackground", if theme.is_dark() { 0xDB5C5C } else { 0xE55765 })
                            },
                        ),
                    )
                    .size(stripe_button_size(theme, left))
                    .icon_size(tool_window::stripe::icon_size(theme))
                    .radius(tool_window::stripe::button_radius(theme))
                    .hover_background(tool_window::stripe::button_hover_background(theme))
                    .selected(
                        active,
                        tool_window::stripe::button_selected_background(theme),
                        tool_window::stripe::button_selected_foreground(theme),
                    )
                    .pushed(
                        tw.visible,
                        tool_window::stripe::button_pushed_background(theme),
                        tool_window::stripe::button_pushed_border(theme),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.stripe_button_clicked(id, window, cx))),
            );
        help.wrap(cell, cell_id)
    }

    /// A tool window: header with title and actions over its content.
    pub(super) fn render_tool_window(&self, tw: &ToolWindowInfo, window: &Window, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let active = self.is_active(tw.id, window, cx);
        let group = SharedString::from(format!("tool-window-{}", tw.id));
        let label_insets = tool_window::header_label_insets(theme);
        let header_height = tool_window::header_height(theme);
        let button_size = px(jolt_ui::action_toolbar::BUTTON_HEIGHT);
        let id = tw.id;
        let is_project = id == layout::PROJECT;
        // `InternalDecoratorImpl.updateActiveAndHoverState`: the header's toolbar and the tab
        // toolbar show while the tool window is active or under the mouse, and always while it is
        // narrower than 120 pixels (`showsHeaderIconsAlways`).
        let popup_showing = self.header_menu_tool == Some(id) && self.context_menu.is_open();
        let icons_visible =
            active || self.hovered_tool_window == Some(id) || popup_showing || self.decorator_width(tw.anchor, window, cx) < px(120.);

        // `ToolWindowHeader`, a `BorderLayout`: the toolbar at the east keeps its preferred width
        // against the right edge, overflowing past the left one when the header is narrower; the
        // title and the content tabs take what is left, clipped to it, down to nothing.
        // `ToolWindowHeader.paintComponent` in the New UI: a line along the header's last row for a
        // tool window at the bottom, one whose content starts with a toolbar, or one scrolled
        // away from its top.
        let bottom_line = tw.anchor == Anchor::Bottom || tw.top_toolbar || (is_project && self.project_view.read(cx).is_scrolled(cx));
        // In a floating window the header is the window's title bar row on macOS
        // (`mergeToolWindowHeaderIntoMacTitleBar`): it leaves the window buttons their gap and
        // moves the window, a double click zooming it.
        let in_float = window.window_handle() != self.main_window;
        let merged = in_float && cfg!(target_os = "macos");
        let header = div()
            .id(SharedString::from(format!("drag-header-{id}")))
            // The header drags too (`isHeaderDraggingEnabled`), with the stripe button's image a
            // quarter of its size from the pointer (`startDrag`'s `initialOffset`).
            .when(!in_float, |header| {
                let (workbench, drag_icon, cell) = (cx.weak_entity(), tw.icon, tool_window::stripe::button_size(theme));
                let left = tw.anchor != Anchor::Right && !(tw.anchor == Anchor::Bottom && tw.split);
                header.on_drag(docking::ToolDrag(id), move |_, offset, window, cx| {
                    let padding = tool_window::stripe::icon_padding(cx.theme(), left);
                    let grab = gpui::point(
                        padding.left + ((cell.width - padding.left - padding.right) / 4.).floor(),
                        padding.top + ((cell.height - padding.top - padding.bottom) / 4.).floor(),
                    );
                    workbench.update(cx, |this, cx| this.start_stripe_drag(id, grab, cx)).ok();
                    let padding = tool_window::stripe::icon_padding(cx.theme(), left);
                    stripe_drag::StripeDragImage::start(drag_icon, left, grab - gpui::point(padding.left, padding.top), offset, window, cx)
                })
            })
            // `ToolWindowContentUi`'s `PopupHandler` on the header's empty space and title.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.tool_options(id, ToolMenu::Header, event.position, window, cx)
                }),
            )
            .when(merged, |header| {
                // `EmptyBorder(0, leadingInset - headerX, 0, 0)`: with Islands the header starts
                // after its holder's inset.
                let header_x = if theme.is_islands() { islands::tool_window_insets(theme).left } else { px(0.) };
                header.pl((px(crate::main_toolbar::MAC_WINDOW_BUTTONS_GAP) - header_x).max(px(0.))).on_mouse_down(
                    MouseButton::Left,
                    |event: &gpui::MouseDownEvent, window, _| {
                        if event.click_count == 2 {
                            window.titlebar_double_click();
                        } else {
                            window.start_window_move();
                        }
                    },
                )
            })
            .h(header_height)
            .flex_none()
            .relative()
            .flex()
            .items_center()
            .justify_end()
            .overflow_hidden()
            .when(bottom_line, |header| {
                header.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(1.))
                        .bg(theme.color_chain(&["ToolWindow.Header.borderColor", "EditorTabs.borderColor"], 0x26282C)),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    // `TabContentLayout`'s id label, between `headerLabelLeftRightInsets`.
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .pl(label_insets.left)
                            .pr(label_insets.right)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tool_window::header_foreground(theme))
                            .whitespace_nowrap()
                            .child(if is_project { SharedString::from(self.project_view.read(cx).pane().name()) } else { tw.title.clone() })
                            .when(is_project, |d| {
                                jolt_ui::on_press_with_bounds(
                                    d.h_full().child(icon(general::CHEVRON_DOWN)),
                                    cx.listener(|this, bounds, window, cx| this.project_panes(*bounds, window, cx)),
                                )
                            }),
                    )
                    // The Git tool window's content tabs (`ContentTabLabel`), the Log tab alone, then
                    // its tab toolbar (`Vcs.Log.ToolWindow.TabActions`): open another log tab, and the
                    // drop-down of the other tab actions.
                    .when(id == "Version Control", |header| {
                        header
                            .child(
                                div()
                                    .flex_none()
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    // A content tab's `PopupHandler`: its own menu.
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                                            cx.stop_propagation();
                                            this.tool_options(id, ToolMenu::Tab(0), event.position, window, cx)
                                        }),
                                    )
                                    .child(
                                        ContentTab::new("vcs-tab-log", self.log_view.read(cx).display_name()).selected(true).active(active),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .when(!icons_visible, |d| d.hidden())
                                    .self_start()
                                    .mt(((header_height - button_size) / 2.).floor())
                                    .flex()
                                    .child(
                                        ActionButton::new("vcs-add-tab", general::ADD)
                                            // `OpenAnotherLogTabAction`: the log's VCS by name.
                                            .help(HelpTooltip::new(
                                                ActionTexts::message(
                                                    "messages.VcsLogBundle",
                                                    "vcs.log.action.open.new.tab.with.log",
                                                    &["Git"],
                                                    cx,
                                                )
                                                .unwrap_or_default(),
                                            ))
                                            .unported(),
                                    )
                                    .child(ActionButton::new("vcs-tabs", general::CHEVRON_DOWN_LARGE).unported()),
                            )
                    })
                    .when(id == layout::FIND, |header| header.child(self.content_tabs(layout::FIND, &self.usage_views, active, cx)))
                    .when(id == layout::HIERARCHY, |header| {
                        header.child(self.content_tabs(layout::HIERARCHY, &self.hierarchy_views, active, cx))
                    })
                    .when(id == layout::PROBLEMS, |header| header.child(self.problems_tabs(active, cx))),
            )
            // The header toolbar shows while the tool window is active or under the mouse. Swing
            // places it at a whole pixel: (header height - button size) / 2, rounded down.
            .child(
                div()
                    .flex_none()
                    .self_start()
                    .mt(((header_height - button_size) / 2.).floor())
                    .pl(tool_window::header_toolbar_insets(theme).left)
                    .pr(tool_window::header_toolbar_insets(theme).right)
                    .flex()
                    .items_center()
                    // A hidden toolbar leaves the layout, giving the title the whole header.
                    .when(!icons_visible, |d| d.hidden())
                    .when(is_project, |d| {
                        d.child(jolt_ui::with_bounds(
                            div().flex_none().child(
                                ActionButton::new("project-new", general::ADD)
                                    // `NewElementAction.update` in the Project view.
                                    .help(
                                        HelpTooltip::new(
                                            ActionTexts::message("messages.ActionsBundle", "action.NewElement.ProjectView.text", &[], cx)
                                                .unwrap_or_default(),
                                        )
                                        .shortcut(ActionShortcuts::text("NewElement", cx)),
                                    )
                                    .dropdown(true),
                            ),
                            cx.listener(|this, bounds, window, cx| this.project_new(*bounds, window, cx)),
                        ))
                        .child(toolbar_separator(theme))
                        .child(
                            ActionButton::new("project-locate", general::LOCATE)
                                .help(select_opened_file_tooltip(cx))
                                .disabled(self.editors.read(cx).active_path().is_none())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    if let Some(path) = this.editors.read(cx).active_path().map(|path| this.root.join(path)) {
                                        this.project_view.update(cx, |view, cx| view.select(&path, cx));
                                        this.activate(layout::PROJECT, window, cx);
                                    }
                                })),
                        )
                        .child(
                            ActionButton::new("project-expand", general::EXPAND_ALL)
                                // `ExpandRecursivelyAction`'s button: Expand All's shortcut under
                                // the title.
                                .help({
                                    let tooltip = HelpTooltip::for_action("ExpandRecursively", Some(TOOLWINDOW_TITLE), cx);
                                    match ActionShortcuts::text("ProjectViewExpandAll", cx) {
                                        Some(all) => tooltip.description(
                                            ActionTexts::message(
                                                "messages.ActionsBundle",
                                                "action.ExpandRecursively.shortcutHint",
                                                &[&all],
                                                cx,
                                            )
                                            .unwrap_or_default(),
                                        ),
                                        None => tooltip,
                                    }
                                })
                                .disabled(self.project_view.read(cx).selected(cx).is_none())
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.activate(layout::PROJECT, window, cx);
                                    this.project_view.update(cx, |view, cx| view.expand_selected(cx))
                                })),
                        )
                        .child(
                            ActionButton::new("project-collapse", general::COLLAPSE_ALL)
                                .help(HelpTooltip::for_action("CollapseAll", Some(TOOLWINDOW_TITLE), cx))
                                .disabled(self.project_view.read(cx).is_empty(cx))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.activate(layout::PROJECT, window, cx);
                                    this.project_view.update(cx, |view, cx| view.collapse(cx))
                                })),
                        )
                    })
                    .children((id == layout::FIND).then(|| self.hidden_tabs_button(id, &self.usage_views, cx)).flatten())
                    .children((id == layout::HIERARCHY).then(|| self.hidden_tabs_button(id, &self.hierarchy_views, cx)).flatten())
                    .when(id == layout::PROBLEMS && !self.problems_tab_strip.hidden().is_empty(), |toolbar| {
                        toolbar.child(
                            ActionButton::new("problems-tab-list", general::CHEVRON_DOWN_LARGE)
                                .action("TabList", Some(TOOLWINDOW_TITLE))
                                .on_click(cx.listener(|this, _, window, cx| this.show_hidden_problems_tabs(window, cx))),
                        )
                    })
                    // `updateHeaderActions`: sorting, filters and groups, of which a server's symbols have none.
                    .when(id == layout::STRUCTURE && self.structure_view.read(cx).has_structure(), |toolbar| {
                        toolbar.child(
                            ActionButton::new("structure-view-options", "expui/general/show.svg")
                                .tooltip(ActionTexts::message("messages.IdeBundle", "group.view.options", &[], cx).unwrap_or_default())
                                .dropdown(true)
                                .disabled(true),
                        )
                    })
                    // `ToolWindowHeader`'s common actions: `DockToolWindowAction` while floating.
                    .when(tw.floating, |toolbar| {
                        toolbar.child(
                            ActionButton::new(SharedString::from(format!("{id}-dock")), general::OPEN_IN_TOOL_WINDOW)
                                .tooltip(
                                    ActionTexts::message("messages.ActionsBundle", "action.DockToolWindow.text", &[], cx)
                                        .unwrap_or_default(),
                                )
                                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                    this.tool_option_chosen(id, "DockPinnedMode", window, cx)
                                })),
                        )
                    })
                    .child({
                        let button =
                            ActionButton::new(SharedString::from(format!("{id}-options")), general::MORE_VERTICAL).tooltip("Options");
                        button.on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            this.tool_options(id, ToolMenu::Gear, event.position(), window, cx)
                        }))
                    })
                    .child(
                        ActionButton::new(SharedString::from(format!("{id}-hide")), general::HIDE)
                            // `ToolWindowHeader.HideAction`, with `HideActiveWindow`'s shortcuts.
                            .help(
                                HelpTooltip::new(
                                    ActionTexts::message("messages.UIBundle", "tool.window.hide.action.name", &[], cx).unwrap_or_default(),
                                )
                                .shortcut(ActionShortcuts::text("HideActiveWindow", cx)),
                            )
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.hide_tool_window(id, window, cx))),
                    ),
            );

        let content = if is_project {
            self.project_view.clone().into_any_element()
        } else if id == "Commit" {
            self.commit_view.clone().into_any_element()
        } else if id == layout::FIND {
            self.usage_views.clone().into_any_element()
        } else if id == layout::HIERARCHY {
            self.hierarchy_views.clone().into_any_element()
        } else if id == layout::PROBLEMS {
            self.problems_view.clone().into_any_element()
        } else if id == layout::STRUCTURE {
            self.structure_view.clone().into_any_element()
        } else if id == "Version Control" {
            let mut content = div().size_full();
            if let Some(handle) = self.focus_handles.get(id) {
                content = content.track_focus(handle);
            }
            content.child(self.log_view.clone()).into_any_element()
        } else {
            let mut content = div().size_full();
            if let Some(handle) = self.focus_handles.get(id) {
                content = content.track_focus(handle);
            }
            content
                .flex()
                .items_center()
                .justify_center()
                .text_color(window_theme::info_foreground(theme))
                .child(tw.empty_text.clone())
                .into_any_element()
        };

        div()
            .id(group.clone())
            .group(group)
            .size_full()
            .flex()
            .flex_col()
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                let now = if *hovered { Some(id) } else { this.hovered_tool_window.filter(|hovered| *hovered != id) };
                if now != this.hovered_tool_window {
                    this.hovered_tool_window = now;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    if !this.is_active(id, window, cx) {
                        this.activate(id, window, cx);
                    }
                }),
            )
            .when(!in_float, |decorator| {
                let sizes = self.docked_sizes.clone();
                decorator.child(
                    gpui::canvas(move |bounds, _, _| _ = sizes.borrow_mut().insert(id, bounds.size), |_, _, _, _| {})
                        .absolute()
                        .size_full(),
                )
            })
            .child(header)
            .child(div().flex_1().min_h_0().child(content))
            .into_any_element()
    }

    /// The docked sizes as laid out (`ThreeComponentsSplitter.doLayout`): when the window is too small
    /// to leave the editor `ide.mainSplitter.min.size`, the side panes give up the lack in proportion
    /// to their sizes, down to that minimum each. The stored sizes stay, for when it grows again.
    fn fitted_sizes(&self, window: &Window, cx: &Context<Self>) -> (Pixels, Pixels, Pixels) {
        let theme = cx.theme();
        let viewport = window.viewport_size();
        let stripe = tool_window::stripe::button_size(theme).width + px(1.);
        let left = if self.visible(Anchor::Left).is_empty() { px(0.) } else { self.left_width };
        let right = if self.visible(Anchor::Right).is_empty() { px(0.) } else { self.right_width };
        let bottom = if self.visible(Anchor::Bottom).is_empty() { px(0.) } else { self.bottom_height };
        let width = viewport.width - stripe * 2.;
        let height = viewport.height - main_toolbar_theme::height(theme) - status_bar_theme::height(theme);
        let (left, right) = fit_splitter(left, right, width);
        let (_, bottom) = fit_splitter(px(0.), bottom, height);
        (left, right, bottom)
    }

    /// The width of the tool windows docked at `anchor` (their decorators'): the side panes' fitted
    /// widths, and the frame between the stripes for those at the bottom.
    fn decorator_width(&self, anchor: Anchor, window: &Window, cx: &Context<Self>) -> Pixels {
        let (left, right, _) = self.fitted_sizes(window, cx);
        match anchor {
            Anchor::Left => left,
            Anchor::Right => right,
            Anchor::Bottom => window.viewport_size().width - (tool_window::stripe::button_size(cx.theme()).width + px(1.)) * 2.,
        }
    }

    /// The tool windows docked at `anchor`, stacked when one is split.
    fn render_docked(&self, anchor: Anchor, window: &Window, cx: &Context<Self>) -> Option<Div> {
        let visible = self.visible(anchor);
        if visible.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let (left_width, right_width, bottom_height) = self.fitted_sizes(window, cx);
        let mut column = div().flex().flex_col().flex_none();
        column = match anchor {
            Anchor::Left => column.w(left_width).h_full(),
            Anchor::Right => column.w(right_width).h_full(),
            Anchor::Bottom => column.h(bottom_height).w_full(),
        };
        let islands: Vec<AnyElement> = visible
            .into_iter()
            .map(|tw| {
                let (record, id) = (self.island_bounds.clone(), tw.id);
                island(theme, tool_window::background(theme), self.render_tool_window(tw, window, cx))
                    .flex_1()
                    .min_h_0()
                    .child(
                        gpui::canvas(move |bounds, _, _| _ = record.borrow_mut().insert(id, bounds), |_, _, _, _| {})
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full(),
                    )
                    .into_any_element()
            })
            .collect();
        Some(column.children(islands))
    }

    /// Resizes the docked area whose divider is dragged, keeping room for the editor.
    fn drag_divider(&mut self, event: &DragMoveEvent<DraggedDivider>, window: &mut Window, cx: &mut Context<Self>) {
        let anchor = event.drag(cx).0;
        let theme = cx.theme();
        let position = event.event.position;
        let viewport = window.viewport_size();
        let stripe = tool_window::stripe::button_size(theme).width;
        let size = match anchor {
            Anchor::Left => position.x - stripe,
            Anchor::Right => viewport.width - stripe - position.x,
            Anchor::Bottom => viewport.height - status_bar_theme::height(theme) - position.y,
        };
        self.resize_docked(anchor, size, window, cx)
    }

    fn resize_docked(&mut self, anchor: Anchor, size: Pixels, window: &Window, cx: &mut Context<Self>) {
        let theme = cx.theme();
        let viewport = window.viewport_size();
        let stripe = tool_window::stripe::button_size(theme).width;
        let min = px(120.);
        match anchor {
            Anchor::Left => {
                let max = viewport.width - stripe * 2. - self.right_width - px(200.);
                self.left_width = size.min(max).max(min);
            }
            Anchor::Right => {
                let max = viewport.width - stripe * 2. - self.left_width - px(200.);
                self.right_width = size.min(max).max(min);
            }
            Anchor::Bottom => {
                let max = viewport.height - status_bar_theme::height(theme) - px(200.);
                self.bottom_height = size.min(max).max(min);
            }
        }
        self.left_weight = self.left_width / viewport.width;
        self.right_weight = self.right_width / viewport.width;
        self.bottom_weight = self.bottom_height / viewport.height;
        cx.notify();
    }

    fn render_status_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        // The editor widgets: caret position, line separator, encoding, indent.
        let mut widgets = self.editors.read(cx).status_widgets(None, cx);
        // After the position, before the line separator.
        let services = self.language_services_widget(cx).map(status_bar::Widget::LanguageServices);
        widgets.splice(widgets.len().min(1)..widgets.len().min(1), services);
        div()
            .w_full()
            .flex_none()
            // `IdeStatusBarImpl`'s `PopupHandler`: `StatusBarWidgetsActionGroup` at `STATUS_BAR_PLACE`.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    let entries = status_bar_menu(cx);
                    jolt_ui::popup_menu::ContextMenu::show(
                        this,
                        |this| &mut this.context_menu,
                        entries,
                        event.position,
                        |_, id, _, cx| {
                            choose_nav_bar_option(&id, cx);
                        },
                        window,
                        cx,
                    );
                }),
            )
            .child(status_bar::render(self.bottom_nav_bar(cx), widgets, &self.editors, Some(self.progress_panel.clone()), window, cx))
    }
}

/// The log's changes browser popup (`VcsLogChangesBrowser`: its Show Diff, then
/// `Vcs.Log.ChangesBrowser.Popup`), for the selected changes; none of it works yet.
fn log_changes_menu(selected: bool, cx: &App) -> Vec<jolt_ui::popup_menu::MenuEntry> {
    use jolt_ui::popup_menu::{ActionGroups, ActionShortcuts, MenuEntry, MenuItem};
    let mut entries = vec![MenuEntry::Item(MenuItem {
        enabled: false,
        unported: true,
        shortcut: ActionShortcuts::text("Diff.ShowDiff", cx),
        ..MenuItem::new("Diff.ShowDiff", "Show Diff")
    })];
    entries.extend(jolt_ui::popup_menu::present(
        ActionGroups::entries_at("Vcs.Log.ChangesBrowser.Popup", "Vcs.Log.ChangesBrowser.Popup", cx),
        &|item| match item.id.as_ref() {
            // `ShowChangesFromParentsAction`: a toggle, off by default.
            "Vcs.Log.ShowChangesFromParents" => {
                item.icon = jolt_ui::popup_menu::MenuIcon::Unchecked;
                true
            }
            // `OpenRepositoryVersionAction`'s text (VcsBundle `open.repository.version.text`).
            "Vcs.OpenRepositoryVersion" => {
                item.text = "Open Repository Version".into();
                true
            }
            // Shown for selected changes only, as the reference build shows them.
            "Vcs.EditSource"
            | "Git.InMemory.Extract.Selected.Changes"
            | "Git.Drop.Selected.Changes"
            | "Vcs.GetVersion"
            | "Vcs.ShowHistoryForRevision" => selected,
            _ => true,
        },
    ));
    entries
}

/// The main toolbar's popup menu (`CustomizationUtil.installToolbarCustomizationHandler` with
/// `ToolbarPopupActions.MainToolbarNewUI`): Customize Toolbar…, the quick actions to add
/// (`ToolbarAddQuickActionInfo`s: `MainToolbarQuickActions.kt` and Git's `GitQuickActions.kt`, by
/// their groups' order), the project color (`ChangeProjectColorActionGroup`, the current one
/// marked), the project icon and the gradient (`UseProjectColorsCheckboxAction`). None work yet.
fn main_toolbar_menu(color_index: usize) -> Vec<jolt_ui::popup_menu::MenuEntry> {
    use jolt_ui::popup_menu::{MenuEntry, MenuIcon, MenuItem};
    let unported = |id: &str, text: &str| MenuEntry::Item(MenuItem { enabled: false, unported: true, ..MenuItem::new(id, text) });
    let icon = |reference: &str| jolt_icons::action_icon(reference).map_or(MenuIcon::None, |path| MenuIcon::Path(path.into()));
    let mut quick = MenuItem::new("MainToolbarQuickActions", "Add Action to Main Toolbar");
    quick.submenu = Some(
        [
            ("Back / Forward", "AllIcons.Actions.Back"),
            ("Update Project / Push", "AllIcons.Actions.CheckOut"),
            ("Commit\u{2026}", "AllIcons.Actions.Commit"),
            ("Show History\u{2026}", "AllIcons.Vcs.History"),
            ("Rollback\u{2026}", "AllIcons.Diff.Revert"),
            ("Build", "AllIcons.Actions.Compile"),
            ("Save All", "AllIcons.Actions.MenuSaveall"),
        ]
        .into_iter()
        .map(|(text, reference)| {
            MenuEntry::Item(MenuItem {
                enabled: false,
                unported: true,
                icon: icon(reference),
                ..MenuItem::new("ToolbarAddQuickActionsAction", text)
            })
        })
        .collect(),
    );
    // `ChangeProjectColorActionGroup.getChildren`: the palette's names in its order, by index.
    let mut colors: Vec<MenuEntry> =
        [("Amber", 0), ("Rust", 1), ("Olive", 2), ("Grass", 8), ("Ocean", 7), ("Sky", 3), ("Cobalt", 4), ("Violet", 6), ("Plum", 5)]
            .into_iter()
            .map(|(name, index)| {
                // `action.ChangeProjectColorAction.Current.title`.
                let text = if index + 1 == color_index { format!("{name} (Current)") } else { name.to_owned() };
                unported("ChangeProjectColorAction", &text)
            })
            .collect();
    colors.push(MenuEntry::Separator);
    colors.push(unported("ChooseCustomProjectColorAction", "Custom Color\u{2026}"));
    let mut color = MenuItem::new("ChangeProjectColorActionGroup", "Change Project Color");
    color.submenu = Some(colors);
    vec![
        unported("CustomizeMainToolbarAction", "Customize Toolbar\u{2026}"),
        MenuEntry::Item(quick),
        MenuEntry::Separator,
        MenuEntry::Item(color),
        unported("WelcomeScreen.ChangeProjectIcon", "Set Custom Project Icon\u{2026}"),
        MenuEntry::Item(MenuItem {
            icon: MenuIcon::Checked,
            ..MenuItem { enabled: false, unported: true, ..MenuItem::new("ColoredHeaderAction", "Show Project Gradient") }
        }),
    ]
}

/// `StatusBarWidgetsActionGroup` (`ViewStatusBarWidgetsGroup`) at the status bar: Status Text,
/// the navigation bar's place (`NavbarLocationGroup`, the New UI's), then a toggle for each
/// configurable widget in the order their factories register (`StatusBarWidgetsManager`), checked
/// while it shows. A dev build's Dev Build Info isn't a release's. The widgets' don't work yet.
fn status_bar_menu(cx: &App) -> Vec<jolt_ui::popup_menu::MenuEntry> {
    use jolt_ui::popup_menu::{MenuEntry, MenuIcon, MenuItem};
    let toggle = |id: &str, text: &str, checked: bool| {
        MenuEntry::Item(MenuItem {
            enabled: false,
            unported: true,
            icon: if checked { MenuIcon::Checked } else { MenuIcon::Unchecked },
            ..MenuItem::new(id, text)
        })
    };
    let option = |id: &str, text: &str| {
        let icon = if nav_bar_option(id, cx).unwrap_or(false) { MenuIcon::Checked } else { MenuIcon::Unchecked };
        MenuEntry::Item(MenuItem { icon, ..MenuItem::new(id, text) })
    };
    let mut navigation_bar = MenuItem::new("NavbarLocationGroup", "Navigation Bar");
    navigation_bar.submenu = Some(vec![
        option("NavBarLocationTop", "Top"),
        option("NavBarLocationBottom", "In Status Bar"),
        option("NavBarLocationHide", "Don't Show"),
        MenuEntry::Separator,
        option("ShowMembersInNavigationBar", "Show Members"),
    ]);
    vec![
        toggle("StatusTextModeAction", "Status Text", false),
        MenuEntry::Item(navigation_bar),
        MenuEntry::Separator,
        toggle("StatusBarWidgets.Toggle.VfsRefresh", "File System Sync", false),
        toggle("StatusBarWidgets.Toggle.Position", "Line:Column Number", true),
        toggle("StatusBarWidgets.Toggle.LanguageServiceStatusBarWidget", "Language Services", true),
        toggle("StatusBarWidgets.Toggle.LineSeparator", "Line Separator", true),
        toggle("StatusBarWidgets.Toggle.Encoding", "File Encoding", true),
        toggle("StatusBarWidgets.Toggle.PowerSaveMode", "Power Save Mode", false),
        toggle("StatusBarWidgets.Toggle.CodeStyleStatusBarWidget", "Indentation", true),
        toggle("StatusBarWidgets.Toggle.git", "Git Branch", false),
        toggle("StatusBarWidgets.Toggle.ReadOnlyAttribute", "Read-Only Attribute", true),
        toggle("StatusBarWidgets.Toggle.Memory", "Memory Indicator", false),
    ]
}

/// The divider being dragged, by the docked area it resizes.
#[derive(Clone, Copy)]
struct DraggedDivider(Anchor);

/// gpui draws a view under the cursor while dragging; dividers show nothing.
struct DividerDrag;

impl Render for DividerDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// The handle between a docked area and the editor: it lies over the gap between the two islands
/// (`ManyIslandDivider`), so it takes no space of its own.
fn divider(anchor: Anchor, gap: Pixels) -> impl IntoElement {
    let handle = div()
        .id(SharedString::from(format!("divider-{anchor:?}")))
        .absolute()
        .on_drag(DraggedDivider(anchor), |_, _, _, cx| cx.new(|_| DividerDrag));
    if anchor == Anchor::Bottom {
        div().h(px(0.)).w_full().flex_none().relative().child(handle.left_0().top(-gap).h(gap * 2.).w_full().cursor_row_resize())
    } else {
        div().w(px(0.)).h_full().flex_none().relative().child(handle.top_0().left(-gap).w(gap * 2.).h_full().cursor_col_resize())
    }
}

/// The cell of a stripe button, with the stripe's padding around the button.
fn stripe_cell(theme: &Theme, left: bool) -> Div {
    let cell = tool_window::stripe::button_size(theme);
    let padding = tool_window::stripe::icon_padding(theme, left);
    div().w(cell.width).h(cell.height).flex_none().pt(padding.top).pl(padding.left).pb(padding.bottom).pr(padding.right)
}

/// `StripeButtonSeparator`, between a stripe's buttons and those of its split half: 11 pixels high,
/// with a 24 pixel line at half its height, centered between the buttons' icon paddings.
/// During a drop it takes `ToolWindow.Stripe.DragAndDrop.separatorColor` when the drop added it
/// (`dndState`, `stripeSeparatorColor`).
fn stripe_separator(theme: &Theme, left: bool, drop_added: bool) -> Div {
    const HEIGHT: f32 = 11.;
    const LINE_WIDTH: f32 = 24.;
    let cell = tool_window::stripe::button_size(theme);
    let padding = tool_window::stripe::icon_padding(theme, left);
    let area = f32::from(cell.width - padding.left - padding.right);
    let x = f32::from(padding.left) + ((area - LINE_WIDTH) / 2.).floor();
    div().w(cell.width).h(px(HEIGHT)).flex_none().relative().child(
        div().absolute().left(px(x)).top(px((HEIGHT / 2.).floor())).w(px(LINE_WIDTH)).h(px(1.)).bg(if drop_added {
            theme.color_or("ToolWindow.Stripe.DragAndDrop.separatorColor", 0x548AF7)
        } else {
            tool_window::stripe::separator(theme)
        }),
    )
}

fn stripe_button_size(theme: &Theme, left: bool) -> Pixels {
    let cell = tool_window::stripe::button_size(theme);
    let padding = tool_window::stripe::icon_padding(theme, left);
    (cell.width - padding.left - padding.right).min(cell.height - padding.top - padding.bottom)
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // `ProblemsView.createListener`: docked at a side, its parts are above each other.
        let at_side = self.tool_windows.iter().any(|tool| tool.id == layout::PROBLEMS && tool.anchor != Anchor::Bottom);
        self.problems_view.update(cx, |view, cx| view.set_vertical(at_side, cx));
        self.update_structure_target(window, cx);
        self.update_nav_bar(window, cx);
        let project_visible = self.tool_windows.iter().any(|tw| tw.id == layout::PROJECT && tw.visible);
        self.editors.update(cx, |editors, cx| editors.set_project_view_visible(project_visible, cx));
        let active_file = self.editors.read(cx).active_path().map(Path::to_path_buf);
        self.commit_view.update(cx, |view, cx| view.set_last_active_file(active_file, cx));
        // `ProjectFrameHelper.updateTitle`: the project's title, then the selected tab's, joined
        // by an en dash (`appendTitlePart`). `EditorsSplitters` updates it as another tab is
        // selected (`currentCompositeFlow`), so a diff preview showing another file keeps it.
        let tab = self.editors.read(cx).active_tab().map(Path::to_path_buf);
        if self.frame_title.as_ref().is_none_or(|(shown, _)| *shown != tab) {
            let mut title = self.toolbar.project_name.to_string();
            if let Some(file) = self.editors.read(cx).file_title(cx).filter(|file| !file.trim().is_empty()) {
                title = if title.trim().is_empty() { file } else { format!("{title} \u{2013} {file}") };
            }
            if self.frame_title.as_ref().is_none_or(|(_, shown)| *shown != title) {
                window.set_window_title(&title);
            }
            self.frame_title = Some((tab, title));
        }
        // A drag gpui ended without a drop here (`processDragCancel`).
        if self.stripe_drag.is_some() && !cx.has_active_drag() {
            self.stripe_drag = None;
        }
        let blocker = jolt_ui::dialog::input_blocker(window, cx);
        let status_bar = self.render_status_bar(window, cx);
        let cx: &Context<Self> = cx;
        let theme = cx.theme();
        let background = window_theme::background(theme);
        let font_family = theme.ui_font_family.clone();
        let font_size = theme.ui_font_size;
        let foreground = window_theme::foreground(theme);

        let workbench = cx.weak_entity();
        let on_widget: main_toolbar::WidgetClick = std::rc::Rc::new(move |widget, bounds, window, cx| {
            workbench.update(cx, |this, cx| this.toolbar_widget_clicked(widget, bounds, window, cx)).ok();
        });
        let toolbar = main_toolbar::render(&self.toolbar, on_widget, window, cx);
        let left = self.render_docked(Anchor::Left, window, cx);
        let right = self.render_docked(Anchor::Right, window, cx);
        let bottom = self.render_docked(Anchor::Bottom, window, cx);
        let gradient = if theme.is_islands() { main_toolbar::project_gradient(&self.toolbar, theme) } else { None };
        // The island paints the editor's background: gpui clips children to a rectangle, so a
        // background painted inside would cover the island's corners.
        // Stretched by its row: a full height plus the island's margins would overflow the row and
        // push the bottom corners under the status bar.
        let record = self.island_bounds.clone();
        let editor = editor_island(cx.theme(), jolt_ui::current_theme::editor_tabs::background(cx.theme()), self.editors.clone())
            .flex_1()
            .min_w_0()
            .child(
                gpui::canvas(move |bounds, _, _| _ = record.borrow_mut().insert(stripe_drag::EDITOR, bounds), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            );
        let gap = islands::margin(cx.theme());
        let left_divider = left.is_some().then(|| divider(Anchor::Left, gap));
        let right_divider = right.is_some().then(|| divider(Anchor::Right, gap));
        let bottom_divider = bottom.is_some().then(|| divider(Anchor::Bottom, gap));

        div()
            .id("workbench")
            .size_full()
            .flex()
            .flex_col()
            .bg(background)
            .on_drag_move(cx.listener(Self::drag_divider))
            // `ToolWindowDragHelper`: a tool window dragged by its stripe button or header, dropped
            // anywhere in the frame, or outside it.
            .on_drag_move(cx.listener(|this, event: &gpui::DragMoveEvent<docking::ToolDrag>, window, cx| {
                let id = event.drag(cx).0;
                this.stripe_drag_moved(id, event.event.position, window, cx)
            }))
            .on_drop(cx.listener(|this, _: &docking::ToolDrag, window, cx| this.stripe_drag_dropped(None, window, cx)))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseUpEvent, window, cx| this.stripe_drag_dropped(Some(event.position), window, cx)),
            )
            // `IdeMouseEventDispatcher`: the keymap's actions for the buttons that go back and forward.
            .on_mouse_down(MouseButton::Navigate(gpui::NavigationDirection::Back), cx.listener(Self::side_button_pressed))
            .on_mouse_down(MouseButton::Navigate(gpui::NavigationDirection::Forward), cx.listener(Self::side_button_pressed))
            // The mouse starts the balloons' timers (`BalloonImpl`'s AWT event listener).
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, window, cx| {
                if event.pressed_button.is_some() {
                    crate::autosave::user_activity(cx);
                }
                this.notifications.update(cx, |balloons, cx| balloons.input_event(window, cx));
            }))
            .capture_any_mouse_up(|_, _, cx| crate::autosave::user_activity(cx))
            .capture_any_mouse_down(cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                crate::autosave::user_activity(cx);
                this.notifications.update(cx, |balloons, cx| balloons.input_event(window, cx));
                this.tool_window_balloon
                    .update(cx, |balloon, cx| balloon.mouse_down(event.position, event.button, event.modifiers.shift, cx));
            }))
            // `ModifierKeyDoubleClickHandler`: double Shift opens Search Everywhere.
            .on_modifiers_changed(cx.listener(|this, event: &gpui::ModifiersChangedEvent, window, cx| {
                if this.double_shift.modifiers_changed(event.modifiers) {
                    this.show_search_everywhere("AllTab", window, cx);
                }
            }))
            .capture_key_down(cx.listener(|this, _: &gpui::KeyDownEvent, _, _| this.double_shift.key_pressed()))
            .on_action(cx.listener(|this, action: &jolt_ui::PerformAction, window, cx| {
                // `BalloonImpl`'s `hideOnAction`.
                this.tool_window_balloon.update(cx, |balloon, cx| balloon.hide(cx));
                let in_project_view = this.project_view.focus_handle(cx).contains_focused(window, cx);
                let selected = if in_project_view {
                    this.project_view.read(cx).selected(cx).map(Path::to_owned)
                } else {
                    this.nav_bar_selection(window, cx)
                };
                if let Some(path) = selected {
                    if this.file_operation(&action.id, &path, window, cx) {
                        return;
                    }
                    // `DeleteAction` and `RenameElementAction` from the keyboard, as from the
                    // popup menu: the safe delete dialog, or the rename popup.
                    match action.id.as_ref() {
                        "$Delete" => {
                            let paths = if in_project_view { this.project_view.read(cx).selection(cx) } else { Vec::new() };
                            return this.confirm_delete(if paths.is_empty() { vec![path] } else { paths }, window, cx);
                        }
                        "RenameElement" => return this.show_rename(path, window, cx),
                        _ => {}
                    }
                }
                if let step @ ("NextTab" | "PreviousTab") = action.id.as_ref()
                    && this.is_active(layout::FIND, window, cx)
                {
                    return this.usage_views.update(cx, |views, cx| views.select_beside(step == "NextTab", cx));
                }
                if let step @ ("NextTab" | "PreviousTab") = action.id.as_ref()
                    && this.is_active(layout::HIERARCHY, window, cx)
                {
                    return this.hierarchy_views.update(cx, |views, cx| views.select_beside(step == "NextTab", cx));
                }
                if matches!(action.id.as_ref(), "NextTab" | "PreviousTab") && this.is_active(layout::PROBLEMS, window, cx) {
                    return this.select_other_problems_tab(window, cx);
                }
                // `OccurenceNavigatorActionBase.getNavigator`: from outside a tool window, the one
                // shown last that steps through occurrences.
                if matches!(action.id.as_ref(), "NextOccurence" | "PreviousOccurence")
                    && this.tool_windows.iter().any(|tw| tw.id == layout::FIND && tw.visible)
                    && let Some(view) = this.usage_views.read(cx).contents().selected().map(|tab| tab.view.clone())
                    && view.update(cx, |view, cx| view.perform(&action.id, window, cx))
                {
                    return;
                }
                if matches!(action.id.as_ref(), "NextOccurence" | "PreviousOccurence")
                    && this.tool_windows.iter().any(|tw| tw.id == layout::HIERARCHY && tw.visible)
                    && let Some(view) = this.hierarchy_views.read(cx).contents().selected().map(|tab| tab.view.clone())
                    && view.update(cx, |view, cx| view.perform(&action.id, window, cx))
                {
                    return;
                }
                match action.id.as_ref() {
                    "FindInPath" | "ReplaceInPath" => {
                        let focused = this.project_view.focus_handle(cx).contains_focused(window, cx);
                        let context = focused.then(|| this.project_view.read(cx).selected(cx).map(std::path::Path::to_path_buf)).flatten();
                        this.editors.update(cx, |ed, cx| ed.find_in(context, action.id == "ReplaceInPath", window, cx));
                    }
                    // `SynchronizeAction`: saves every document, then refreshes the files.
                    "Synchronize" => {
                        this.editors.update(cx, |ed, cx| ed.save_all(crate::editor_area::SaveReason::Asked, window, cx));
                        this.project_view.update(cx, |view, cx| view.refresh(cx));
                        this.editors.update(cx, |ed, cx| ed.synchronize(window, cx));
                        this.refresh_vcs(cx);
                    }
                    "ChangeFileEncodingAction" => {
                        this.editors.update(cx, |ed, cx| ed.format_menu(false, window.mouse_position(), window, cx))
                    }
                    id if this.project_view.read(cx).toggles(cx).iter().any(|(option, _)| *option == id) => {
                        this.project_view.update(cx, |view, cx| view.option(id, window, cx))
                    }
                    "Git.Fetch" => {
                        if this.log_view.read(cx).has_remotes() {
                            this.fetch(window, cx);
                        }
                    }
                    id => {
                        if !this
                            .editors
                            .update(cx, |area, cx| area.navigation_action(id, window, cx) || area.active_tab_action(id, window, cx))
                            && !this.perform_vcs_action(id, window, cx)
                        {
                            cx.propagate();
                        }
                    }
                }
            }))
            .child(self.tool_window_balloon.clone())
            .children(gradient)
            .font_family(font_family)
            .font_features(jolt_ui::fonts::ui_font_features())
            .text_size(font_size)
            .text_color(foreground)
            // `MyActionToolbarImpl.installPopupHandler`: the customization menu on every part of
            // the main toolbar.
            .child(
                div()
                    .flex_none()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                            let entries = main_toolbar_menu(this.toolbar.color_index());
                            jolt_ui::popup_menu::ContextMenu::show(
                                this,
                                |this| &mut this.context_menu,
                                entries,
                                event.position,
                                |_, id, _, _| log::info!("action {id} is not ported yet"),
                                window,
                                cx,
                            );
                        }),
                    )
                    .child(toolbar),
            )
            .children(self.top_nav_bar(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(self.render_stripe(Anchor::Left, window, cx))
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .flex_1()
                                    .min_h_0()
                                    .children(left)
                                    .children(left_divider)
                                    .child(editor)
                                    .children(right_divider)
                                    .children(right),
                            )
                            .children(bottom_divider)
                            .children(bottom)
                            // The balloons, at the bottom right of the tool window pane.
                            .child(self.notifications.clone()),
                    )
                    .child(self.render_stripe(Anchor::Right, window, cx)),
            )
            .child(status_bar)
            .children(self.render_stripe_drag_overlay(cx))
            .children(self.context_menu.render(window))
            .children(blocker)
    }
}

/// Which of a tool window's menus to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ToolMenu {
    /// The header's gear (Options) button.
    Gear,
    /// A right click on the header's title or empty space.
    Header,
    /// A right click on the content tab with this index.
    Tab(usize),
    /// A right click on the stripe button.
    Stripe,
}

/// What a branch operation does (`GitBranchCheckoutOperation`'s choices).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BranchOperation {
    /// `git checkout -b`, or `-B` to reset a branch of that name.
    CheckoutNew { reset: bool },
    /// The existing branch checked out as it is (`CheckoutConflictResolution.USE_LOCAL`).
    CheckoutExisting,
    /// `git branch`, forced to overwrite.
    Create { force: bool },
    /// The branch rebased onto the start point (`CheckoutConflictResolution.REBASE`).
    Rebase,
}

/// The Settings page of notifications (`NotificationsConfigurable`).
const NOTIFICATIONS_PAGE: &str = "reference.settings.ide.settings.notifications";
/// The project property listing the notifications not to show in the project again
/// (`DoNotAskProjectManager`).
const DO_NOT_ASK_PROPERTY: &str = "notifications.doNotAsk";

fn project_do_not_ask(root: &Path) -> Vec<String> {
    jolt_settings::ProjectProperties::get(root, DO_NOT_ASK_PROPERTY)
        .and_then(|value| value.as_array().map(|ids| ids.iter().filter_map(|id| id.as_str().map(str::to_owned)).collect()))
        .unwrap_or_default()
}

/// The stripe buttons' bounds in the window, by tool window.
type StripeBounds = std::rc::Rc<std::cell::RefCell<HashMap<&'static str, gpui::Bounds<Pixels>>>>;

/// What a project window shows notifications in.
#[derive(Clone)]
struct WindowNotifications {
    balloons: gpui::WeakEntity<NotificationBalloons>,
    root: PathBuf,
    tool_window_balloon: gpui::WeakEntity<ToolWindowBalloon>,
    stripe_bounds: StripeBounds,
}

/// The notifications of each project window, for notifications from anywhere in the window.
#[derive(Default)]
struct WindowBalloons(HashMap<gpui::WindowId, WindowNotifications>);

impl gpui::Global for WindowBalloons {}

/// `Notification.notify(project)`: shows the notification in the window's balloons, unless the
/// user chose not to see it again (`Notification.canShowFor`).
/// `GitUpdateExecutionProcess.launchUpdate`: the update in the background, its notifications, and
/// the summary of what it brought (`VcsUpdateTask.handleResult`).
pub(crate) fn run_update(
    repository: jolt_git::Repository,
    method: crate::update_process::UpdateMethod,
    handle: gpui::AnyWindowHandle,
    workbench: gpui::WeakEntity<Workbench>,
    cx: &mut App,
) {
    run_update_from(repository, method, None, handle, workbench, cx);
}

/// The update from `upstream` rather than the branch's own, as a pull with `--rebase` asks.
fn run_update_from(
    repository: jolt_git::Repository,
    method: crate::update_process::UpdateMethod,
    upstream: Option<(String, String)>,
    handle: gpui::AnyWindowHandle,
    workbench: gpui::WeakEntity<Workbench>,
    cx: &mut App,
) {
    let tags = jolt_git::FetchTagsMode::from_index(crate::update_process::git_options(cx).fetch_tags);
    let check_tracked = upstream.is_none();
    let task = cx.background_spawn(async move {
        let outcome = crate::update_process::update_from(&repository, method, tags, check_tracked, upstream);
        // `GitUpdateInfoAsLog`: the commits between the merge bases, and the files since the first.
        let (files, commits) = outcome
            .range
            .as_ref()
            .map(|(start, end)| (repository.updated_files(start), repository.count_commits(&format!("{start}..{end}")).unwrap_or(0)))
            .unwrap_or((0, 0));
        (outcome, files, commits)
    });
    cx.spawn(async move |cx| {
        let (outcome, files, commits) = task.await;
        cx.update(|cx| {
            cx.update_window(handle, |_, window, cx| {
                let result = outcome.result;
                for notice in outcome.notifications {
                    notify(window, notice.notification(), cx);
                }
                notify(window, crate::update_project::finished_notification(result, files, commits), cx);
            })
            .ok();
            workbench.update(cx, |this, cx| this.refresh_vcs(cx)).ok();
        });
    })
    .detach();
}

/// `GitPull.perform`: with `--rebase` the update rebasing onto the chosen branch; else `git pull`
/// (`GitMergeAction.perform`), reported as the update reports what it brought, or what stopped it
/// (`handleResult`).
pub(crate) fn run_pull(
    repository: jolt_git::Repository,
    request: crate::pull_dialog::PullRequest,
    handle: gpui::AnyWindowHandle,
    workbench: gpui::WeakEntity<Workbench>,
    cx: &mut App,
) {
    use crate::pull_dialog::PullOption;
    let upstream = format!("{}/{}", request.remote, request.branch);
    if request.options.contains(&PullOption::Rebase) {
        let method = crate::update_process::UpdateMethod::Rebase;
        run_update_from(repository, method, Some((request.remote.clone(), upstream)), handle, workbench, cx);
        return;
    }
    // `getOverwrittenByMergeMessage`: what the save policy would do with the changes.
    let save = if crate::update_process::git_options(cx).save_with_stash { "stash" } else { "shelve" };
    let task = cx.background_spawn(async move {
        let upstream_ref = format!("refs/remotes/{upstream}");
        // `GitUpdatedRanges`: the current branch's merge base with the pulled one, before and after.
        let start = repository.merge_base("HEAD", &upstream_ref);
        use crate::git_options::GitOption as _;
        let flags: Vec<&str> = request.options.iter().map(|option| option.flag()).collect();
        let result = repository.pull(&request.remote, &request.branch, &flags);
        let end = repository.merge_base("HEAD", &upstream_ref);
        let (files, commits) = start
            .as_ref()
            .zip(end.as_ref())
            .map(|(start, end)| (repository.updated_files(start), repository.count_commits(&format!("{start}..{end}")).unwrap_or(0)))
            .unwrap_or((0, 0));
        (result, files, commits, !request.options.contains(&PullOption::NoCommit))
    });
    cx.spawn(async move |cx| {
        let (result, files, commits, commit_after_merge) = task.await;
        cx.update(|cx| report_merge(result, files, commits, commit_after_merge, "Pull", save, handle, workbench, cx));
    })
    .detach();
}

/// `GitMergeAction.handleResult` for Pull and Merge (`operation`): what the merge brought, or what
/// stopped it, and the views refreshed.
#[allow(clippy::too_many_arguments)]
fn report_merge(
    result: Result<(), jolt_git::UpdateFailure>,
    files: usize,
    commits: usize,
    commit_after_merge: bool,
    operation: &'static str,
    save: &'static str,
    handle: gpui::AnyWindowHandle,
    workbench: gpui::WeakEntity<Workbench>,
    cx: &mut App,
) {
    cx.update_window(handle, |_, window, cx| {
        use jolt_git::UpdateFailure;
        use jolt_ui::notification_balloon::{NotificationType, escape_html};
        let important = |display_id: &str, title: String, content: String| {
            let mut notification = Notification::new("Vcs Important Notifications", title, content, NotificationType::Error);
            notification.display_id = Some(display_id.to_owned().into());
            notification.sticky = true;
            notification
        };
        let failed_id = if operation == "Pull" { "git.pull.failed" } else { "git.merge.failed" };
        match result {
            Ok(()) | Err(UpdateFailure::Conflicts) => {
                if matches!(result, Err(UpdateFailure::Conflicts)) {
                    // The Conflicts dialog isn't ported: the conflicts stay unresolved
                    // (`GitConflictResolver.notifyUnresolvedRemain`, untitled by default).
                    let mut notification = Notification::new(
                        "Vcs Important Notifications",
                        "",
                        "There are pending unresolved conflicts.",
                        NotificationType::Warning,
                    );
                    notification.display_id = Some("git.cannot.resolve.conflict".into());
                    notification.sticky = true;
                    notify(window, notification, cx);
                }
                if commit_after_merge {
                    let result = crate::update_process::UpdateResult::Success;
                    notify(window, crate::update_project::finished_notification(result, files, commits), cx);
                }
            }
            // `LocalChangesWouldBeOverwrittenHelper.showErrorNotification`.
            Err(UpdateFailure::LocalChangesOverwritten(_)) => notify(
                window,
                important(
                    failed_id,
                    format!("Git {operation} Failed"),
                    format!("Your local changes will be overwritten by merge.\nCommit, {save}, or revert them to proceed."),
                ),
                cx,
            ),
            Err(UpdateFailure::UntrackedOverwritten) => notify(
                window,
                important(
                    "git.untracked.files.overwritten",
                    format!("Untracked Files Prevent {operation}"),
                    format!("Move or commit them before {}", operation.to_lowercase()),
                ),
                cx,
            ),
            // `merge.action.operation.failed`.
            Err(UpdateFailure::Error(error)) => {
                notify(window, important(failed_id, format!("Git {operation} failed"), escape_html(&error)), cx)
            }
        }
    })
    .ok();
    workbench.update(cx, |this, cx| this.refresh_vcs(cx)).ok();
}

/// `GitMerge`: `git merge` with the dialog's options, the commit message after `-m`, and the
/// branch, reported as a pull is.
fn run_merge(
    repository: jolt_git::Repository,
    request: crate::merge_dialog::MergeRequest,
    handle: gpui::AnyWindowHandle,
    workbench: gpui::WeakEntity<Workbench>,
    cx: &mut App,
) {
    use crate::git_options::GitOption as _;
    use crate::merge_dialog::MergeOption;
    let save = if crate::update_process::git_options(cx).save_with_stash { "stash" } else { "shelve" };
    let remote_ref =
        repository
            .refs()
            .unwrap_or_default()
            .iter()
            .find(|r| r.name == request.branch)
            .map(|r| {
                if r.kind == jolt_git::RefKind::RemoteBranch {
                    format!("refs/remotes/{}", r.name)
                } else {
                    format!("refs/heads/{}", r.name)
                }
            })
            .unwrap_or_else(|| request.branch.clone());
    let task = cx.background_spawn(async move {
        let mut args: Vec<String> = Vec::new();
        for option in &request.options {
            if *option == MergeOption::CommitMessage {
                if !request.message.is_empty() {
                    args.push(option.flag().to_owned());
                    args.push(request.message.clone());
                }
            } else {
                args.push(option.flag().to_owned());
            }
        }
        // `GitUpdatedRanges`: the merge base with the merged branch, before and after.
        let start = repository.merge_base("HEAD", &remote_ref);
        let result = repository.merge_branch(&request.branch, &args);
        let end = repository.merge_base("HEAD", &remote_ref);
        let (files, commits) = start
            .as_ref()
            .zip(end.as_ref())
            .map(|(start, end)| (repository.updated_files(start), repository.count_commits(&format!("{start}..{end}")).unwrap_or(0)))
            .unwrap_or((0, 0));
        (result, files, commits, !request.options.contains(&MergeOption::NoCommit))
    });
    cx.spawn(async move |cx| {
        let (result, files, commits, commit_after_merge) = task.await;
        cx.update(|cx| report_merge(result, files, commits, commit_after_merge, "Merge", save, handle, workbench, cx));
    })
    .detach();
}

/// `GitUpdateOptionsDialog.ResetToRemoteBranchAction`: with the current branch's upstream, asks
/// before resetting the branch to it, then updates by resetting.
fn reset_to_remote(repository: jolt_git::Repository, handle: gpui::AnyWindowHandle, workbench: gpui::WeakEntity<Workbench>, cx: &mut App) {
    let Some(branch) = repository.current_branch() else {
        cx.update_window(handle, |_, window, cx| {
            notify_error(
                window,
                "git.update.detached.head.error",
                "Cannot Update: No Current Branch",
                "You are in the 'detached HEAD' state, which means that you're not on any branch",
                cx,
            )
        })
        .ok();
        return;
    };
    let upstream = repository
        .refs()
        .unwrap_or_default()
        .into_iter()
        .find(|r| r.kind == jolt_git::RefKind::LocalBranch && r.name == branch)
        .and_then(|r| r.upstream)
        .map(|(_, upstream)| upstream);
    let Some(upstream) = upstream else {
        cx.update_window(handle, |_, window, cx| {
            notify_error(window, "git.update.no.tracked.branch.error", "Cannot update", &format!("{branch} has no tracked branch"), cx)
        })
        .ok();
        return;
    };
    // `MessageDialogBuilder.okCancel(…).asWarning()`.
    let alert = jolt_ui::alert_dialog::AlertOptions {
        title: "Reset to the Remote Branch".into(),
        message: crate::update_project::reset_confirmation(&branch, &upstream).into(),
        options: vec!["OK".into(), "Cancel".into()],
        default: 0,
        icon: jolt_ui::alert_dialog::AlertIcon::Warning,
        do_not_ask: None,
        help: false,
    };
    cx.update_window(handle, |_, window, cx| {
        jolt_ui::alert_dialog::AlertDialog::show(
            alert,
            window,
            move |choice, cx| {
                if choice == Some(0) {
                    run_update(repository, crate::update_process::UpdateMethod::Reset, handle, workbench, cx);
                }
            },
            cx,
        );
    })
    .ok();
}

/// `QuickChangeLookAndFeelService.switchLafAndUpdateUI`: the theme set, saved, and every window
/// drawn again in it.
fn switch_theme(id: &str, cx: &mut App) {
    if let Err(error) = jolt_ui::Theme::set(id, cx) {
        log::error!("cannot load theme {id:?}: {error}");
        return;
    }
    jolt_settings::save(cx);
    cx.refresh_windows();
}

pub(crate) fn notify(window: &Window, notification: Notification, cx: &mut App) {
    let Some(target) = window_notifications(window, cx) else { return };
    if !can_show(&notification, &target.root, cx) {
        return;
    }
    target.balloons.update(cx, |balloons, cx| balloons.notify(notification, cx)).ok();
}

fn window_notifications(window: &Window, cx: &App) -> Option<WindowNotifications> {
    let window_id = window.window_handle().window_id();
    cx.try_global::<WindowBalloons>().and_then(|windows| windows.0.get(&window_id).cloned())
}

/// `Notification.canShowFor`: unless the user chose not to see it again, here or anywhere.
fn can_show(notification: &Notification, root: &Path, cx: &App) -> bool {
    let id = notification.do_not_ask_id();
    !jolt_settings::DoNotAsk::contains(&id, cx) && !project_do_not_ask(root).iter().any(|ignored| *ignored == *id)
}

/// The tool window that `VcsNotifier.toolWindowNotification`'s group ("Vcs Messages") shows in.
const VCS_TOOL_WINDOW: &str = "Version Control";
/// The stripe bounds' key for the More button.
const MORE_TOOL_WINDOWS: &str = "<more tool windows>";

/// `StringUtil.capitalizeWords(text, true)`: each word's first letter upper case, words split at
/// whitespace.
fn capitalize(text: &str) -> String {
    text.split(' ')
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
        })
        .collect::<Vec<String>>()
        .join(" ")
}

/// `VcsNotifier.notifyError`: an error in the important group's sticky balloon.
pub(crate) fn notify_error(window: &Window, display_id: &str, title: &str, message: &str, cx: &mut App) {
    let mut notification = Notification::new(
        "Vcs Important Notifications",
        title.to_owned(),
        jolt_ui::notification_balloon::escape_html(message),
        jolt_ui::notification_balloon::NotificationType::Error,
    );
    notification.display_id = Some(display_id.to_owned().into());
    notification.sticky = true;
    notify(window, notification, cx);
}

/// `ShowNotificationCommitResultHandler.reportResult`: in the important group's balloon, how many
/// files the commit took and its message, or that it failed and why.
pub(crate) fn notify_commit_result(window: &Window, files: usize, message: &str, result: Result<(), String>, cx: &mut App) {
    let vcs = |key: &str, args: &[&str]| {
        jolt_ui::popup_menu::ActionTexts::message("messages.VcsBundle", key, args, cx).map(|text| text.to_string()).unwrap_or_default()
    };
    let (title, content, kind, display_id) = match result {
        Ok(()) => (
            vcs("vcs.commit.files.committed", &[&files.to_string()]),
            jolt_ui::notification_balloon::escape_html(message),
            jolt_ui::notification_balloon::NotificationType::Information,
            "vcs.commit.finished",
        ),
        Err(error) => (
            vcs("message.text.commit.failed.with.error", &["1"]),
            [message, &error]
                .iter()
                .filter(|text| !text.is_empty())
                .map(|text| jolt_ui::notification_balloon::escape_html(text))
                .collect::<Vec<_>>()
                .join("<br/>"),
            jolt_ui::notification_balloon::NotificationType::Error,
            "vcs.commit.failed",
        ),
    };
    let mut notification = Notification::new("Vcs Important Notifications", title, content, kind);
    notification.display_id = Some(display_id.into());
    // The group's `STICKY_BALLOON`.
    notification.sticky = true;
    // `GitCommitSuccessNotificationRewordProvider`: Edit Commit Message for the new head, which
    // isn't ported (no reword).
    if kind == jolt_ui::notification_balloon::NotificationType::Information {
        let reword = jolt_ui::popup_menu::ActionTexts::message("messages.GitBundle", "action.Git.Reword.Commit.text", &[], cx)
            .unwrap_or_else(|| "Edit Commit Message…".into());
        notification.actions.push(jolt_ui::notification_balloon::NotificationAction::unported(reword));
    }
    notify(window, notification, cx);
}

/// `VcsNotifier.notifySuccess`: a message in the Version Control tool window's balloon ("Vcs
/// Messages", `TOOL_WINDOW`): the title and the content on lines of their own
/// (`NotificationsManagerImpl`), pointing at the tool window's stripe button; in a balloon of its
/// own when the tool window has no button.
pub(crate) fn notify_success(window: &Window, display_id: &str, title: &str, message: &str, cx: &mut App) {
    notify_success_with_links(window, display_id, title, message, Vec::new(), cx);
}

/// [`notify_success`] with the notification's actions as links under the message
/// (`NotificationsManagerImpl`'s `TOOL_WINDOW` balloon).
pub(crate) fn notify_success_with_links(
    window: &Window,
    display_id: &str,
    title: &str,
    message: &str,
    links: Vec<jolt_ui::tool_window_balloon::BalloonLink>,
    cx: &mut App,
) {
    // A blank message takes the title (`VcsNotifier.createNotification`).
    let (title, message) = if message.trim().is_empty() { ("", title) } else { (title, message) };
    let mut notification = Notification::new(
        "Vcs Messages",
        title.to_owned(),
        message.to_owned(),
        jolt_ui::notification_balloon::NotificationType::Information,
    );
    notification.display_id = Some(display_id.to_owned().into());
    let Some(target) = window_notifications(window, cx) else { return };
    if !can_show(&notification, &target.root, cx) {
        return;
    }
    let button = target.stripe_bounds.borrow().get(VCS_TOOL_WINDOW).copied();
    let Some(button) = button else {
        target.balloons.update(cx, |balloons, cx| balloons.notify(notification, cx)).ok();
        return;
    };
    let text = if title.is_empty() { message.to_owned() } else { format!("{title}\n{message}") };
    // `notifySquareButtonByBalloon`: at the button's right edge, half its height down.
    let point = gpui::point(button.right(), button.top() + px((f32::from(button.size.height) as i32 / 2) as f32));
    target
        .tool_window_balloon
        .update(cx, |balloon, cx| balloon.show(text.into(), jolt_ui::tool_window_balloon::MessageType::Info, links, point, cx))
        .ok();
}

/// The checked-out branch, read from `.git/HEAD`.
fn current_branch(root: &std::path::Path) -> Option<String> {
    let head = std::fs::read_to_string(root.join(".git/HEAD")).ok()?;
    match head.trim().strip_prefix("ref: refs/heads/") {
        Some(branch) => Some(branch.to_owned()),
        None => Some(head.trim().chars().take(8).collect()),
    }
}

/// `ide.mainSplitter.min.size`: the least size of the editor area and of each tool window pane.
const SPLITTER_MIN_SIZE: Pixels = px(30.);

/// `ThreeComponentsSplitter.doLayout` for the outer panes `first` and `last` (0 when hidden) around
/// the inner one, in `total` length.
fn fit_splitter(first: Pixels, last: Pixels, total: Pixels) -> (Pixels, Pixels) {
    let lack = first + last - (total - SPLITTER_MIN_SIZE);
    if lack <= px(0.) {
        return (first, last);
    }
    let ratio = f32::from(first) / f32::from(first + last);
    let shrink = |size: Pixels, share: f32| {
        if size > px(0.) { (size - px((f32::from(lack) * share).trunc())).max(SPLITTER_MIN_SIZE) } else { size }
    };
    (shrink(first, ratio), shrink(last, 1. - ratio))
}

/// `path` with its `.` and `..` parts resolved, as the virtual file system resolves a typed path.
fn normalize(path: &Path) -> PathBuf {
    let mut normal = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                normal.pop();
            }
            other => normal.push(other),
        }
    }
    normal
}

/// Whether two paths name one file, as a change of case does on a case-insensitive file system.
pub(crate) fn is_same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        matches!((std::fs::metadata(a), std::fs::metadata(b)), (Ok(a), Ok(b)) if a.dev() == b.dev() && a.ino() == b.ino())
    }
    #[cfg(not(unix))]
    {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    }
}

#[cfg(test)]
mod splitter_tests {
    use super::*;

    #[test]
    fn panes_keep_their_sizes_while_they_fit() {
        assert_eq!(fit_splitter(px(300.), px(0.), px(1000.)), (px(300.), px(0.)));
    }

    #[test]
    fn panes_shrink_to_leave_the_editor_its_minimum() {
        // IntelliJ at 450px: a 424px pane in 374px shrinks to 344.
        let (left, right) = fit_splitter(px(424.), px(0.), px(374.));
        assert_eq!((left, right), (px(344.), px(0.)));
    }
}

pub fn save_all(cx: &mut App) -> bool {
    let mut ok = true;
    for handle in cx.windows().into_iter().filter_map(|h| h.downcast::<Workbench>()) {
        ok &= handle
            .update(cx, |this, window, cx| this.editors.update(cx, |ed, cx| ed.save_all(crate::editor_area::SaveReason::Asked, window, cx)))
            .unwrap_or(false);
    }
    ok
}

impl Workbench {
    fn save_workspace(&self, cx: &App) {
        self.editors.read(cx).persist(cx);
        if let Some(project) = cx.global::<crate::OpenProjects>().0.iter().find(|project| project.root == self.root) {
            crate::find_files::save(&self.root, project.window, cx);
        }
        let b = self.frame_bounds;
        let bounds = [f32::from(b.origin.x), b.origin.y.into(), b.size.width.into(), b.size.height.into()];
        let windows: Vec<_> = self
            .tool_windows
            .iter()
            .map(|t| {
                let floating_bounds =
                    t.floating_bounds.map(|b| [f32::from(b.origin.x), b.origin.y.into(), b.size.width.into(), b.size.height.into()]);
                serde_json::json!([t.id, format!("{:?}", t.anchor), t.split, t.visible, t.on_stripe, t.floating, floating_bounds])
            })
            .collect();
        jolt_settings::ProjectProperties::set(
            &self.root,
            "layout",
            serde_json::json!({"frame":bounds,"weights":[self.left_weight,self.right_weight,self.bottom_weight],"windows":windows}),
        );
    }
    fn restore_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editors.update(cx, |ed, cx| ed.restore(window, cx));
        let Some(data) = jolt_settings::ProjectProperties::get(&self.root, "layout") else { return };
        if let Ok([l, r, b]) = serde_json::from_value::<[f32; 3]>(data["weights"].clone())
            && [l, r, b].iter().all(|v| (0.0..=1.0).contains(v))
        {
            self.left_weight = l;
            self.right_weight = r;
            self.bottom_weight = b;
            let size = window.viewport_size();
            self.left_width = size.width * l;
            self.right_width = size.width * r;
            self.bottom_height = size.height * b;
        }
        if let Some(rows) = data["windows"].as_array() {
            for row in rows {
                if let Some(t) = self.tool_windows.iter_mut().find(|t| row[0] == t.id) {
                    t.anchor = match row[1].as_str() {
                        Some("Bottom") => Anchor::Bottom,
                        Some("Right") => Anchor::Right,
                        _ => Anchor::Left,
                    };
                    t.split = row[2] == true;
                    t.visible = row[3] == true;
                    t.on_stripe = row[4] == true;
                    t.floating = row[5] == true;
                    t.floating_bounds = serde_json::from_value::<[f32; 4]>(row[6].clone())
                        .ok()
                        .map(|[x, y, w, h]| gpui::Bounds::new(gpui::point(px(x), px(y)), gpui::size(px(w), px(h))));
                }
            }
            // These aren't available before they have a tab, whether they were shown or not.
            for tool in self.tool_windows.iter_mut().filter(|t| matches!(t.id, layout::FIND | layout::HIERARCHY)) {
                tool.visible = false;
                tool.on_stripe = false;
            }
            // `WindowInfo.order`: the stripes' order as saved, those it doesn't list after.
            let position = |id: &str| rows.iter().position(|row| row[0] == id).unwrap_or(usize::MAX);
            self.tool_windows.sort_by_key(|t| position(t.id));
        }
        // Saved before floating was kept per tool window: the floating ones, then shown.
        if let Some(floats) = data["floating"].as_array() {
            for t in self.tool_windows.iter_mut().filter(|t| floats.iter().any(|name| name == t.id)) {
                t.floating = true;
                t.visible = true;
            }
        }
        for id in self.tool_windows.iter().filter(|t| t.floating && t.visible && self.available(t)).map(|t| t.id).collect::<Vec<_>>() {
            cx.defer_in(window, move |this, window, cx| this.open_floating(id, window, cx));
        }
    }
}

/// `ActionPlaces.TOOLWINDOW_TITLE`, where a tool window header's toolbar presents its actions.
const TOOLWINDOW_TITLE: &str = "ToolwindowTitle";

/// Select Opened File's tooltip (`SelectFileActionServiceImpl.update`): without a shortcut of its
/// own, its text names Select In's and the Project view's place among Select In's targets, the
/// first.
fn select_opened_file_tooltip(cx: &App) -> HelpTooltip {
    // In the Project view the action presents itself as `SelectOpenedFileInProjectView`
    // (`ActionsBundle.actionText`); the button's shortcut is the registered action's,
    // `SelectInProjectView`.
    let id = "SelectOpenedFileInProjectView";
    let mut text = ActionTexts::message("messages.ActionsBundle", &format!("action.{id}.text"), &[], cx).unwrap_or_default().to_string();
    if ActionShortcuts::text(id, cx).is_none()
        && let Some(select_in) = ActionShortcuts::text("SelectIn", cx)
    {
        text = format!("{text} ({select_in}, 1)");
    }
    HelpTooltip::new(text).shortcut(ActionShortcuts::text("SelectInProjectView", cx))
}
