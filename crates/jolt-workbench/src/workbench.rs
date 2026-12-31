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

use crate::branch_widget::BranchWidget;
use crate::file_path_popup::PopupPlace;
use crate::files;
use crate::project_files::ProjectFiles;
use crate::tab_navigation::TabStep;
use crate::workers;
use crate::workers::servers::Standing;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Div, Entity, FocusHandle, Focusable as _, FontWeight, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Pixels, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Task, Window,
    div, prelude::FluentBuilder as _, px,
};
use jolt_protocol::{
    FileExclusion, GitAppliedCommits, GitInfo, GitMerge, GitMergeOption, GitMerged, GitRange, GitRebaseStep, GitRemoteBranch,
    IncludeModuleFolder, PlanExclusions, PlannedExclusions,
};
use jolt_protocol::{FileOnDisk, ReadFile};
use jolt_ui::advanced_settings::{DRAG_BY_HEADER, NO_DOUBLE_MODIFIERS};
use jolt_ui::application_activation::ApplicationActivation;
use jolt_ui::content_tab::ContentTab;
use jolt_ui::current_theme::{islands, main_toolbar as main_toolbar_theme, tool_window, window as window_theme};
use jolt_ui::help_tooltip::HelpTooltip;
use jolt_ui::icons::general;
use jolt_ui::ide_scale::{area_from_screen, area_to_screen, factor};
use jolt_ui::popup_menu::{ActionShortcuts, ActionTexts};
use jolt_ui::press::Releases;
use jolt_ui::{ActionButton, ActiveTheme, Theme, icon, toolbar_separator};
use jolt_util::analysis_ignore;
use jolt_util::machine_path::{MachinePath, MachinePathBuf};

use crate::bar_focus::{BarFocus, FocusEditor, PassesTo};
use crate::commit_view::{AfterCommit, CommitView, ShowChangesMenu, ShowStageMenu};
use crate::context_menus::{self, FileContext, FileInfo, StageContext};
use crate::editor_area::{DiffSource, EditorArea};
use crate::island::{IslandCorners, editor_island, island};
use crate::log_view::GitLogView;
use crate::main_toolbar::{self, MainToolbarModel, ToolbarSubject};
use crate::project_sidebar::{self, ProjectSidebar, SidebarFrame};
use crate::project_view::{OpenFile, ProjectView, ShowContextMenu};
use crate::read_only_status::ReadonlyStatusHandler;
use crate::status_bar;
use crate::tool_window::{self as layout, Anchor, ToolWindowInfo};
use jolt_ui::notification_balloon::{BalloonEvent, Notification, NotificationBalloons, NotificationHandle, NotificationType};
use jolt_ui::tool_window_balloon::ToolWindowBalloon;

use crate::change_patches::WantedVersion;
use crate::changes_window::ChangesWindow;
use crate::contents::ContentManager as _;
use crate::hierarchy_view::HierarchyViews;
use crate::repository_browser::RepositoryBrowsers;
use crate::terminal::TerminalViews;
use crate::usage_view::UsageViewEvent;
use crate::usage_view::contents::{UsageViews, UsageViewsEvent};

pub(crate) mod app_updates;
mod applying;
mod bookmarks;
mod changes;
mod changes_window;
mod commit_actions;
mod commit_editing;
mod comparing_branches;
mod content_tabs;
mod custom_layouts;
pub(crate) mod customizing;
mod cut_off;
mod docked_areas;
mod docking;
mod file_actions;
mod file_histories;
mod frame_options;
mod git_info;
mod hierarchy;
mod ide_zoom;
mod ignoring;
mod log_requests;
mod log_tabs;
pub(crate) mod menu;
pub(crate) mod modal_progress;
mod navigation_bar;
mod terminals;
use navigation_bar::{choose_nav_bar_option, nav_bar_option};
use received_commits::Received;
mod window_actions;
mod window_layout;
pub(crate) use custom_layouts::{is_factory_default_active, layouts_menu};
pub(crate) use frame_options::{
    COLUMN_MODE, MENU_MODES, WIDGETS_GROUP, is_menu_mode, keep_widget_order, menu_modes, status_bar_height, widget_order, widgets_menu,
    widgets_on,
};
pub use frame_options::{choose_frame_option, frame_option};
pub(crate) use quick_switch::{is_compact, is_enabled as is_quick_switch_enabled};
mod patches;
mod problems;
mod process_balloons;
mod pushing;
mod quick_switch;
pub(crate) mod received_commits;
mod repository_browser;
mod safe_mode;
mod scratches;
mod select_in;
mod stripe_drag;
mod stripes;
mod transfers;
mod vcs_console;
mod vcs_listener;
mod vcs_tabs;
pub(crate) use vcs_console::offer_details;
mod view_modes;
pub(crate) use transfers::{action_text, can_copy, can_move};
pub(crate) use view_modes::{TopRow, has_compact_header, header_height, mode_text, top_rows};
mod usages;
pub struct Workbench {
    floating: HashMap<&'static str, gpui::WindowHandle<docking::Detached>>,
    /// Where the window is when neither maximized nor in full screen, and whether it is one of them.
    frame: gpui::WindowBounds,
    /// The size that the docked areas were last given their parts of, until the user does something in the window.
    opening_size: Option<gpui::Size<Pixels>>,
    file_clipboard: Option<transfers::FileClipboard>,
    /// Whether there were files on the clipboard when it was last looked at.
    can_paste_files: bool,
    /// Looks at it again.
    clipboard_check: Task<()>,
    root: MachinePathBuf,
    pub(crate) processes: Entity<crate::background_processes::BackgroundProcesses>,
    pub(crate) progress_panel: Entity<crate::progress_panel::ProgressPanel>,
    pub(crate) language_servers: Entity<crate::language_servers::LanguageServers>,
    _file_watcher: Entity<crate::file_watcher::FileWatcher>,
    /// What changed while the settings said not to look.
    held_changes: crate::file_watcher::Changes,
    /// Whether there was a connection to the project's computer since it was opened.
    was_connected: bool,
    /// Whether the user's own folder on the project's machine is known.
    knows_home: bool,
    /// Counts the seconds until Jolt tries to connect again, while nothing else shows.
    waiting: Option<Task<()>>,
    toolbar: MainToolbarModel,
    /// The requests for its branch.
    branch_reads: crate::workers::Order,
    /// The list of the open projects, at the left.
    sidebar: Entity<ProjectSidebar>,
    tool_windows: Vec<ToolWindowInfo>,
    pub(crate) project_view: Entity<ProjectView>,
    pub(crate) commit_view: Entity<CommitView>,
    pub(crate) log_view: Entity<GitLogView>,
    file_histories: Entity<crate::file_history_view::FileHistories>,
    /// The tabs of the Git tool window.
    vcs_tabs: log_tabs::GitTabs,
    vcs_console: vcs_console::VcsConsole,
    /// When the list of the histories' tab was closed.
    history_list_closed: std::rc::Rc<std::cell::Cell<Option<std::time::Instant>>>,
    /// Whether the project is trusted (`IsProjectTrustedCacheService`).
    trusted: bool,
    /// The question whether it is, while it shows.
    /// Whether the project is another worktree of a repository, not in its own folder.
    is_worktree: bool,
    trust_popup: Option<Entity<crate::trusted_projects::TrustPopup>>,
    pub(crate) editors: Entity<EditorArea>,
    /// Focus handles of the tool windows that have no focusable content of their own yet.
    focus_handles: HashMap<&'static str, FocusHandle>,
    /// Those of the tool windows' decorators, for whether the focus is anywhere in one.
    focus_scopes: HashMap<&'static str, FocusHandle>,
    /// The sizes of the areas that tool windows dock in.
    docked: docked_areas::DockedAreas,
    /// A tool window's popup menu while it shows.
    pub(crate) context_menu: jolt_ui::popup_menu::ContextMenu,
    /// The tool window whose header opened `context_menu` (`ToolWindowHeader.isPopupShowing`).
    header_menu_tool: Option<&'static str>,
    /// A tool window dragged by its stripe button or header (`ToolWindowDragHelper`).
    stripe_drag: Option<stripe_drag::StripeDrag>,
    /// The side the dragged More button would go to.
    more_drag: Option<Anchor>,
    /// The modifier that shows the hidden tool window bars, and the modifiers now down.
    stripe_keys: frame_options::StripeKeys,
    modifiers: gpui::Modifiers,
    /// The tool windows by when they were active, the last one last (`ActiveStack`).
    active_stack: Vec<&'static str>,
    /// The tool window with the focus as of the last frame.
    focused_tool: Option<&'static str>,
    /// The layout from before Hide All Tool Windows (`layoutToRestoreLater`).
    layout_to_restore: Option<window_layout::WindowLayout>,
    /// The maximized tool window and its size before (`ToolWindowPaneState.maximizedProportion`).
    maximized: Option<(&'static str, Pixels)>,
    /// The window header's height as last drawn.
    header_height: Pixels,
    /// Where the status bar's widgets are.
    status_bar: Entity<status_bar::StatusBar>,
    /// The focus in the main toolbar.
    toolbar_focus: Entity<BarFocus>,
    /// The tab whose title the frame's shows, and the title as last set
    /// (`ProjectFrameHelper.updateTitle`).
    frame_title: Option<(Option<MachinePathBuf>, String)>,
    /// The project's part of it, which stays as it is while the project is open (`ProjectFrameHelper.title`).
    project_title: String,
    shows_full_paths: bool,
    /// The islands' areas as they last painted, by tool window id and `stripe_drag::EDITOR`: the
    /// components they stand for are these grown by the islands' frame (`ToolWindowPane.getComponentAt`).
    island_bounds: StripeBounds,
    /// Where the left button went down on a stripe button, which its drag keeps under the pointer
    /// (`setInitialOffsetFromStripeButton`).
    stripe_press: Option<gpui::Point<Pixels>>,
    /// The width of the bar being resized less the mouse's distance from the frame's edge, from the first move of the drag on
    /// (`ResizeStripeManager.myDelta`).
    bar_drag_offset: Option<i32>,
    /// The popup a main toolbar button opened.
    toolbar_popup: Option<jolt_ui::list_popup::PopupWindow>,
    /// Waits for documentation to show.
    quick_documentation: Option<gpui::Task<()>>,
    quick_definition: Option<gpui::Task<()>>,
    /// Double Shift, which opens Search Everywhere.
    double_shift: crate::search_everywhere::DoubleShift,
    /// The main menu, where the window shows it itself.
    pub(crate) menu_bar: Entity<jolt_ui::menu_bar::MenuBar>,
    /// The one of a window in full screen.
    pub(crate) floating_menu_bar: Option<Entity<jolt_ui::floating_menu_bar::FloatingMenuBar>>,
    /// The tool window under the mouse, whose header toolbar shows (`isWindowHovered`).
    hovered_tool_window: Option<&'static str>,
    /// The project frame's window, where docking runs even when a floating tool window asks.
    main_window: gpui::AnyWindowHandle,
    /// Each docked tool window's size as last laid out, which it keeps when it floats.
    docked_sizes: std::rc::Rc<std::cell::RefCell<HashMap<&'static str, gpui::Size<Pixels>>>>,
    /// The window's notification balloons.
    notifications: Entity<NotificationBalloons>,
    /// Those that offer something for as long as the current branch stays where it is.
    while_head: Vec<commit_editing::WhileHead>,
    process_balloons: Entity<process_balloons::ProcessBalloons>,
    /// What the window waits for.
    modal_progress: Option<Entity<jolt_ui::progress_dialog::ProgressDialog>>,
    /// Whether files were saved that what shows the project's files doesn't know of yet.
    has_saved: bool,
    /// The tool windows' notification balloon, and the stripe buttons it points at, by tool window.
    tool_window_balloon: Entity<ToolWindowBalloon>,
    scale_indicator: Entity<ide_zoom::ScaleIndicator>,
    /// The popup that renames a tab, and the window that it shows in.
    rename_popup: Option<(gpui::WindowId, Entity<jolt_ui::rename_popup::RenamePopup>)>,
    got_it_tooltips: Entity<jolt_ui::got_it_tooltip::GotItTooltips>,
    /// The Find tool window's tabs.
    usage_views: Entity<UsageViews>,
    pub(crate) hierarchy_views: Entity<HierarchyViews>,
    pub(crate) terminals: Entity<TerminalViews>,
    /// Terminals to ask about before their tabs are closed, one after the other.
    terminals_to_close: Vec<Entity<crate::terminal::TerminalView>>,
    pub(crate) changes_window: Entity<ChangesWindow>,
    pub(crate) repository_browsers: Entity<RepositoryBrowsers>,
    /// Recent Files or the Switcher, while it shows.
    switcher: Option<Entity<crate::switcher::Switcher>>,
    recent_locations: Option<Entity<crate::recent_locations::RecentLocations>>,
    /// The popup of the bookmarks, while it shows.
    line_bookmarks: Option<Entity<crate::bookmarks::LineBookmarks>>,
    bookmarks_view: Entity<crate::bookmarks::BookmarksView>,
    problems_view: Entity<crate::problems_view::ProblemsView>,
    structure_view: Entity<crate::structure_view::StructureView>,
    pub(crate) nav_bar: Entity<crate::nav_bar::NavBar>,
    problems_tab_strip: jolt_ui::content_tab_strip::ContentTabStrip,
    stripe_bounds: StripeBounds,
    stripe_buttons: StripeButtons,
    /// A fetch runs (`GitFetchSupport.isFetchRunning`), which disables Fetch.
    fetching: bool,
    /// How often something has changed the repository.
    repository_changes: usize,
    _subscriptions: Vec<Subscription>,
}

impl Workbench {
    /// Has the Git views read the repository once the worker has told which one the project is in, if it hasn't by now.
    fn await_repository(root: &MachinePath, cx: &mut Context<Self>) {
        let files = ProjectFiles::of(root, cx);
        let root = root.to_owned();
        let is_told = move |files: &Entity<ProjectFiles>, cx: &App| files.read(cx).folders().get(&root).is_some();
        if is_told(&files, cx) {
            return;
        }
        let told = Rc::new(RefCell::new(None));
        let subscription = cx.observe(&files, {
            let told = told.clone();
            move |this, files, cx| {
                if is_told(&files, cx) && told.take().is_some() {
                    this.refresh_branch(cx);
                    this.editors.update(cx, |editors, cx| editors.reload_line_status_bases(cx));
                }
            }
        });
        told.replace(Some(subscription));
    }

    /// Reads the encodings that IntelliJ keeps in the project, before files are opened. Without an answer in time, those that are open by
    /// then are read again.
    fn read_encodings(root: &MachinePath, window: &mut Window, cx: &mut Context<Self>) {
        let path = workers::folder(&root.join(jolt_settings::encodings::FILE));
        let read = workers::ask(root, |_| ReadFile { path, most: jolt_editor::document::CONTENT_LOAD_LIMIT }, cx);
        let take = |file: Option<FileOnDisk>, root: &MachinePath| {
            let xml = file.and_then(files::content).map(|xml| String::from_utf8_lossy(&xml).into_owned());
            jolt_settings::encodings::project_opened(root, xml.as_deref());
        };
        let root = root.to_owned();
        match workers::in_time(read, cx) {
            Ok(file) => take(file, &root),
            Err(later) => {
                take(None, &root);
                cx.spawn_in(window, async move |this, cx| {
                    let file = later.await;
                    this.update_in(cx, |this, window, cx| {
                        take(file, &root);
                        this.editors.update(cx, |editors, cx| editors.read_again_in_their_encodings(window, cx));
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    /// The project's folder.
    pub fn root(&self) -> &jolt_util::machine_path::MachinePath {
        &self.root
    }

    pub(crate) fn editors(&self) -> &Entity<EditorArea> {
        &self.editors
    }

    /// The project's name, as the main toolbar shows it.
    pub fn project_name(&self) -> SharedString {
        self.toolbar.project_name.clone()
    }

    pub(crate) fn new(root: MachinePathBuf, sidebar: Entity<ProjectSidebar>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let window_id = window.window_handle().window_id();
        crate::OpenProjects::opened(window_id, root.clone(), cx.weak_entity(), cx);
        crate::editor_config::project_opened(&root);
        Self::read_encodings(&root, window, cx);
        // `RecentProjectsManagerBase.projectOpened`.
        jolt_settings::recent_projects::project_opened(&root);
        crate::find_files::project_opened(&root, cx);
        let id = cx.entity_id();
        cx.on_release(move |this, cx| {
            crate::find_files::save(&this.root, cx);
            jolt_editor::FindHistory::project_closed(&this.root, cx);
            this.close_windows(id, cx);
        })
        .detach();
        cx.observe_window_bounds(window, |this, window, _| {
            this.frame = window.window_bounds();
        })
        .detach();
        // As Swing hands the focus on when the focused component goes: to the tool window it was in, if that still shows, else
        // to the editors. A tool window that another one replaces would keep it otherwise, and no action would reach the frame.
        cx.on_focus_lost(window, |this, window, cx| {
            if !this.is_in_front(cx) {
                return;
            }
            let shown = |id: &&str| this.tool_windows.iter().any(|tool| tool.id == *id && tool.visible && !tool.floating);
            match this.focused_tool.filter(shown) {
                Some(id) => this.activate(id, window, cx),
                None => this.activate_editor(window, cx),
            }
        })
        .detach();
        jolt_ui::clipboard::observe(cx, |this, cx| this.clipboard_changed(cx)).detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if !this.is_in_front(cx) {
                return;
            }
            if window.is_window_active() {
                this.became_active(window, cx);
            } else {
                crate::main_menu::set_editor(None, cx);
            }
        })
        .detach();
        // `SaveAndSyncHandlerImpl.listenIdleAndActivate`.
        cx.observe_global_in::<ApplicationActivation>(window, |this, window, cx| {
            let options = jolt_settings::GeneralOptions::get(cx);
            let (saves, syncs) = (options.save_on_deactivation, options.sync_on_activation);
            if !ApplicationActivation::is_active(cx) {
                // `canSyncOrSave`.
                if saves && !jolt_ui::dialog::has_modal(cx) {
                    this.editors.update(cx, |ed, cx| ed.save_all(crate::editor_area::SaveReason::Deactivated, window, cx));
                }
                this.save_workspace(cx);
            } else if syncs {
                this.editors.update(cx, |ed, cx| ed.reload(&[], window, cx));
                // Files, nesting and last-modified details can change outside the IDE.
                this.project_view.update(cx, |view, cx| view.refresh(cx));
                let held = std::mem::take(&mut this.held_changes);
                this.files_changed(held.into(), window, cx);
            }
        })
        .detach();
        let project_name = Some(crate::project_sidebar::name_of(&root)).filter(|name| !name.is_empty());
        let project_name = project_name.unwrap_or_else(|| root.display().to_string().into());
        let is_scratch = crate::scratches::is_place(&root);
        let worktree = root.as_local().and_then(jolt_git::LinkedWorktree::at);
        let main = worktree.as_ref().and_then(jolt_git::LinkedWorktree::main_folder).map(MachinePathBuf::from);
        let same_name = |project: &crate::OpenProject| project.root != root && project.name == project_name;
        // `PlatformFrameTitleBuilder.getProjectTitle`.
        let project_title = if frame_options::options(cx).full_path_in_title || cx.global::<crate::OpenProjects>().0.iter().any(same_name) {
            format!("{project_name} [{}]", crate::search_everywhere::user_home_relative(&root))
        } else {
            project_name.to_string()
        };
        let project_view = cx.new(|cx| ProjectView::new(root.clone(), window, cx));
        Self::await_repository(&root, cx);
        cx.observe(&project_view, |_, _, cx| cx.notify()).detach();
        let editors = cx.new(|cx| EditorArea::new(root.clone(), cx));
        cx.on_app_quit(|this, cx| {
            this.save_workspace(cx);
            async {}
        })
        .detach();
        cx.defer_in(window, move |this, window, cx| this.editors.update(cx, |ed, cx| ed.recover(window, cx)));
        let notifications = cx.new(|cx| NotificationBalloons::new(window, cx));
        let tool_window_balloon = cx.new(|_| ToolWindowBalloon::default());
        let stripe_bounds = StripeBounds::default();
        let stripe_buttons = StripeButtons::default();
        let console_has_lines = ConsoleHasLines::default();
        let workbench = cx.weak_entity();
        let id = workbench.entity_id();
        cx.default_global::<OpenNotifications>().0.insert(
            id,
            ProjectNotifications {
                workbench,
                balloons: notifications.downgrade(),
                root: root.clone(),
                tool_window_balloon: tool_window_balloon.downgrade(),
                stripe_bounds: stripe_bounds.clone(),
                stripe_buttons: stripe_buttons.clone(),
                console_has_lines: console_has_lines.clone(),
            },
        );
        cx.on_release(move |_, cx| {
            cx.default_global::<OpenNotifications>().0.remove(&id);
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
            if !this.is_in_front(cx) {
                return;
            }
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
        cx.subscribe_in(&project_view, window, |this, _, event: &jolt_ui::tree::TreeDrop<MachinePathBuf>, window, cx| {
            this.drop_rows(&event.sources, &event.target, event.copy, window, cx);
        })
        .detach();
        cx.subscribe_in(&project_view, window, |this, _, event: &jolt_ui::tree::FilesDrop<MachinePathBuf>, window, cx| {
            this.drop_files(&event.paths, &event.target, event.copy, window, cx);
        })
        .detach();
        let project_menu = cx.subscribe_in(&project_view, window, |this, _, event: &ShowContextMenu, window, cx| {
            if let Some(path) = &event.path {
                this.show_file_menu(path.clone(), event.position, window, cx);
            }
        });
        // Leaving the find bar can move focus straight to another tool window.
        cx.on_focus_out(&editors.focus_handle(cx), window, |this, _, window, cx| {
            // Another project that the window shows by now has told the menu of its editor.
            if window.is_window_active() && this.is_in_front(cx) {
                crate::main_menu::set_editor(None, cx);
            }
        })
        .detach();
        // `AnalysisIgnoreDefaultsListener`.
        cx.observe_global::<jolt_settings::default_exclusions::DefaultExclusions>(|this, cx| this.exclusions_changed(cx)).detach();
        cx.observe_global::<crate::workers::servers::Servers>(|this, cx| {
            this.note_connection(cx);
            cx.notify();
        })
        .detach();
        cx.observe_global_in::<crate::workers::NewSession>(window, |this, window, cx| this.worker_began_anew(window, cx)).detach();
        let usage_views = cx.new(|cx| UsageViews::new(root.clone(), editors.downgrade(), cx));
        cx.observe(&usage_views, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&usage_views, window, Self::usage_views_event).detach();
        let hierarchy_views = cx.new(|cx| HierarchyViews::new(&root, cx));
        cx.observe(&hierarchy_views, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&hierarchy_views, window, Self::hierarchy_views_event).detach();
        let terminals = cx.new(|cx| TerminalViews::new(&root, window, cx));
        cx.observe(&terminals, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&terminals, window, Self::terminals_event).detach();
        let changes_window = cx.new(|cx| ChangesWindow::new(&root, cx));
        cx.observe(&changes_window, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&changes_window, window, Self::changes_window_event).detach();
        let repository_browsers = cx.new(|cx| RepositoryBrowsers::new(cx));
        cx.observe(&repository_browsers, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&repository_browsers, window, Self::repository_browsers_event).detach();
        let editors_changed = cx.observe_in(&editors, window, |this, editors, window, cx| {
            this.project_view.update(cx, |view, cx| view.editors_changed(&editors, cx));
            if window.is_window_active() && this.is_in_front(cx) {
                crate::main_menu::set_editor(editors.read(cx).edit_menu_state(window, cx), cx);
                crate::main_menu::set_undo(this.commands_to_undo(window, cx), cx);
                crate::main_menu::set_places(editors.read(cx).places_state(), cx);
            }
            cx.notify();
        });
        let trusted = jolt_settings::trusted_projects::is_trusted(&root);
        cx.observe_global_in::<jolt_settings::trusted_projects::TrustChanged>(window, |this, window, cx| this.trust_changed(window, cx))
            .detach();
        let processes = cx.new(|_| crate::background_processes::BackgroundProcesses::default());
        let commit_view = cx.new(|cx| CommitView::new(root.clone(), editors.downgrade(), processes.clone(), window, cx));
        let log_view = cx.new(|cx| GitLogView::new(root.clone(), cx));
        let vcs_tabs = log_tabs::GitTabs::restored(&root, &log_view, window, cx);
        let vcs_console = vcs_console::VcsConsole::new(&root, console_has_lines, window, cx);
        let log_data = log_view.read(cx).data().clone();
        editors.update(cx, |editors, _| editors.set_log(log_data));
        let file_histories = cx.new(|_| crate::file_history_view::FileHistories::new(root.clone()));
        cx.observe(&file_histories, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&file_histories, window, |this, _, (view, request), window, cx| this.history_request(view, request, window, cx))
            .detach();
        let commit_open = cx.subscribe_in(&commit_view, window, |this, _, event: &OpenFile, window, cx| {
            this.editors.update(cx, |editors, cx| editors.open(event.0.clone(), window, cx));
            cx.notify();
        });
        let changes_menu = cx.subscribe_in(&commit_view, window, |this, _, event: &ShowChangesMenu, window, cx| {
            this.show_changes_menu(event.position, window, cx);
        });
        cx.subscribe_in(&commit_view, window, |this, _, event: &crate::commit_view::PerformOnSelection, window, cx| {
            this.perform_on_commit_selection(&event.0, window, cx);
        })
        .detach();
        cx.subscribe_in(&commit_view, window, |this, _, event: &crate::commit_view::BrowseFiles, window, cx| {
            this.browse_files(event.0, window, cx);
        })
        .detach();
        let stage_menu = cx.subscribe_in(&commit_view, window, |this, _, event: &ShowStageMenu, window, cx| {
            this.show_stage_menu(event.position, window, cx);
        });
        // The Commit view's diff preview (`ChangesViewEditorDiffPreview`), which follows its tree.
        let commit_diff = cx.subscribe_in(&commit_view, window, |this, _, event: &crate::commit_view::ShowDiff, window, cx| {
            let (chain, index) = (event.0.clone(), event.1);
            this.editors.update(cx, |editors, cx| editors.show_change_diff(chain, index, DiffSource::Commit, window, cx));
        });
        let commit_preview = cx.subscribe_in(&commit_view, window, |this, _, event: &crate::commit_view::PreviewChange, window, cx| {
            this.editors.update(cx, |editors, cx| editors.update_preview(event, DiffSource::Commit, window, cx));
        });
        let commit_rollback = cx.subscribe_in(&commit_view, window, |this, _, event: &crate::commit_view::Rollback, window, cx| {
            let repository = crate::git::Repository::discover(&this.root, cx);
            if let Some(repository) = repository {
                this.show_rollback(repository, event.0.clone(), window, cx);
            }
        });
        cx.subscribe_in(&commit_view, window, |this, _, event: &crate::commit_view::EditSelected, window, cx| {
            this.edit_commit_selection(event.focus, window, cx);
        })
        .detach();
        cx.subscribe_in(&commit_view, window, |this, _, _: &crate::commit_view::CommitStarted, window, cx| {
            this.hide_floating_commit_window(window, cx);
        })
        .detach();
        let commit_push = cx.subscribe_in(&commit_view, window, |this, _, after: &AfterCommit, window, cx| match after {
            AfterCommit::Push => this.push_after_commit(window, cx),
            AfterCommit::Rebase(commit) => this.rebase_after_commit(commit.clone(), window, cx),
        });
        let [log_requests, log_diff, log_preview] = Self::listen_to_log(&log_view, window, cx);
        let tab_menu = cx.subscribe_in(&editors, window, |this, _, event: &crate::editor_area::EditorAreaEvent, window, cx| match event {
            crate::editor_area::EditorAreaEvent::VcsChanged => this.refresh_vcs(cx),
            crate::editor_area::EditorAreaEvent::UnsavedChanged => this.commit_view.update(cx, |view, cx| view.refresh(cx)),
            crate::editor_area::EditorAreaEvent::OpenInTerminal(path) => this.open_in_terminal(path, window, cx),
            crate::editor_area::EditorAreaEvent::SelectInProject(folder) => this.select_in_project(folder, window, cx),
            crate::editor_area::EditorAreaEvent::FilesChanged(events) => {
                this.project_view.update(cx, |view, cx| view.refresh(cx));
                this.refresh_vcs(cx);
                this.tell_git(events.clone(), window, cx);
            }
            crate::editor_area::EditorAreaEvent::ShowUsages(search) => {
                this.find_usages(search.clone(), window, cx);
            }
            crate::editor_area::EditorAreaEvent::ShowUsagesOptions(usages) => {
                let can_reuse_tab = this.usage_views.read(cx).can_reuse_tab();
                this.show_usages_options(usages.clone(), can_reuse_tab, window, cx);
            }
            crate::editor_area::EditorAreaEvent::DocumentChanged(path, editor, change) => {
                this.usage_views.update(cx, |views, cx| views.document_changed(path, editor, change, cx));
                this.problems_view.update(cx, |view, cx| view.document_changed(path, editor, change, cx));
                this.structure_view.update(cx, |view, cx| view.document_changed(path, cx));
                this.bookmarks_view.update(cx, |view, cx| view.document_changed(path, editor, change, cx));
                this.language_servers.update(cx, |servers, cx| servers.document_changed(path, change, cx));
                crate::autosave::user_activity(cx);
            }
            crate::editor_area::EditorAreaEvent::HideToolWindows(maximized) => {
                if this.tool_windows_are_hidden().is_some_and(|hidden| maximized.is_none_or(|maximized| maximized == hidden)) {
                    this.perform_window_action("HideAllWindows", window, cx);
                }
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
                // Once for all files that are saved together.
                if !std::mem::replace(&mut this.has_saved, true) {
                    cx.defer_in(window, |this, _, cx| {
                        this.has_saved = false;
                        this.refresh_vcs(cx);
                        this.project_view.update(cx, |view, cx| view.refresh(cx));
                    });
                }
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
            crate::editor_area::EditorAreaEvent::PreviewShows(source, request) => match source {
                DiffSource::Commit => this.commit_view.update(cx, |view, cx| view.select_shown(request, cx)),
                DiffSource::Log(log) => {
                    this.log_by_id(*log, cx).inspect(|log| log.update(cx, |view, cx| view.select_shown(request, cx)));
                }
                DiffSource::Changes => this.changes_window.update(cx, |views, cx| views.select_shown(request, cx)),
                DiffSource::History(..) | DiffSource::Chain => {}
            },
            crate::editor_area::EditorAreaEvent::PreviewClosed(source) => match source {
                DiffSource::Commit => this.activate("Commit", window, cx),
                DiffSource::Log(log) => {
                    if let Some(log) = this.log_by_id(*log, cx) {
                        this.bring_log_to_front(&log, window, cx);
                        // A log in a window of its own kept its focus.
                        if this.editors.read(cx).own_window_of(&log).is_none() {
                            log.update(cx, |view, cx| view.focus_changes(window, cx));
                        }
                    }
                }
                DiffSource::Changes => this.show_tool_window(layout::CHANGES, window, cx),
                DiffSource::History(..) => this.activate(VCS_TOOL_WINDOW, window, cx),
                DiffSource::Chain => {}
            },
            crate::editor_area::EditorAreaEvent::LogOpened(log) => {
                Self::listen_to_log(log, window, cx).into_iter().for_each(Subscription::detach)
            }
            crate::editor_area::EditorAreaEvent::FileAction { id, path, info } => {
                let context = FileContext::new(path, info.clone(), this.editors.read(cx).is_annotated(path, cx));
                this.perform_on_file(id, &context, window, cx);
            }
        });
        editors.focus_handle(cx).focus(window, cx);
        let progress_panel = cx.new(|cx| crate::progress_panel::ProgressPanel::new(processes.clone(), root.clone(), cx));
        cx.observe(&progress_panel, |_, _, cx| cx.notify()).detach();
        let status_bar = cx.new(status_bar::StatusBar::new);
        cx.observe(&status_bar, |_, _, cx| cx.notify()).detach();
        let toolbar_focus = cx.new(|cx| BarFocus::new(PassesTo::SamePlace, cx));
        cx.observe(&toolbar_focus, |_, _, cx| cx.notify()).detach();
        for focus in [&toolbar_focus, &status_bar.read(cx).focus.clone()] {
            cx.subscribe_in(focus, window, |this, _, _: &FocusEditor, window, cx| this.activate_editor(window, cx)).detach();
        }
        let island_bounds = StripeBounds::default();
        let process_balloons = cx.new(|cx| {
            let (processes, panel, islands) = (processes.clone(), progress_panel.clone(), island_bounds.clone());
            process_balloons::ProcessBalloons::new(processes, panel, notifications.clone(), islands, cx)
        });
        let file_watcher = cx.new(|cx| crate::file_watcher::FileWatcher::new(root.clone(), cx));
        cx.subscribe_in(&file_watcher, window, |this, _, event: &crate::file_watcher::FilesChanged, window, cx| {
            let options = jolt_settings::GeneralOptions::get(cx);
            if options.sync_in_background || options.sync_on_activation && ApplicationActivation::is_active(cx) {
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
        // The update button. Updates begin after the first windows open.
        let observe_updates = |cx: &mut Context<Self>| {
            if let Some(updates) = crate::AppUpdate::get(cx) {
                cx.observe(&updates, |_, _, cx| cx.notify()).detach();
            }
        };
        observe_updates(cx);
        cx.observe_global::<crate::app_update::Shared>(move |_, cx| observe_updates(cx)).detach();
        cx.observe(&language_servers, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&language_servers, |this, servers, _: &crate::language_servers::ProblemsChanged, cx| {
            let files = servers.read(cx).project_errors().into_keys().collect();
            crate::problem_files::ProblemFiles::set(&this.root, files, cx);
        })
        .detach();
        cx.subscribe_in(&problems_view, window, Self::problems_view_event).detach();
        let structure_view =
            cx.new(|cx| crate::structure_view::StructureView::new(root.clone(), &editors, language_servers.clone(), window, cx));
        cx.observe(&structure_view, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&structure_view, window, Self::structure_view_event).detach();
        let bookmarks_view = cx.new(|cx| crate::bookmarks::BookmarksView::new(false, root.clone(), &editors, &project_view, window, cx));
        cx.observe(&bookmarks_view, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&bookmarks_view, window, Self::bookmarks_view_event).detach();
        let nav_bar = Self::new_nav_bar(&root, &language_servers, window, cx);
        let menu_bar = menu::new_menu_bar(window, cx);
        let parts = crate::open_projects::Parts { editors: editors.downgrade(), language_servers: language_servers.downgrade() };
        crate::OpenProjects::has_parts(id, parts, cx);

        let mut workbench = Self {
            floating: Default::default(),
            frame: window.window_bounds(),
            opening_size: Some(window.viewport_size()),
            file_clipboard: None,
            can_paste_files: false,
            clipboard_check: Task::ready(()),
            sidebar,
            knows_home: jolt_util::home::on(&root.machine()).is_some(),
            was_connected: crate::workers::servers::is_connected(&root.machine(), cx),
            waiting: None,
            toolbar: MainToolbarModel {
                // The branch beside it tells which worktree it is.
                project_name: main.as_deref().map_or(project_name, crate::project_sidebar::name_of),
                branch: None,
                server: None,
                branch_place: Default::default(),
                stored_color: main_toolbar::stored_color_index(main.as_deref().unwrap_or(&root)),
                file: None,
                gradient: !is_scratch,
                subject: if is_scratch { ToolbarSubject::Scratch } else { ToolbarSubject::Project },
                popup: None,
            },
            branch_reads: Default::default(),
            root,
            processes,
            progress_panel,
            language_servers,
            _file_watcher: file_watcher,
            held_changes: Default::default(),
            trusted,
            is_worktree: worktree.is_some(),
            trust_popup: None,
            focus_handles: layout::default_layout()
                .iter()
                .filter(|tw| tw.id != layout::PROJECT)
                .map(|tw| (tw.id, cx.focus_handle()))
                .collect(),
            focus_scopes: layout::default_layout().iter().map(|tw| (tw.id, cx.focus_handle())).collect(),
            tool_windows: layout::default_layout(),
            project_view,
            commit_view,
            log_view,
            file_histories,
            history_list_closed: Default::default(),
            vcs_tabs,
            vcs_console,
            editors,
            docked: Default::default(),
            context_menu: jolt_ui::popup_menu::ContextMenu::default(),
            header_menu_tool: None,
            stripe_drag: None,
            more_drag: None,
            stripe_keys: Default::default(),
            modifiers: Default::default(),
            active_stack: Vec::new(),
            focused_tool: None,
            layout_to_restore: None,
            maximized: None,
            header_height: view_modes::header_height(cx) * jolt_ui::ide_scale::factor(),
            status_bar,
            toolbar_focus,
            frame_title: None,
            project_title,
            shows_full_paths: false,
            island_bounds,
            stripe_press: None,
            bar_drag_offset: None,
            toolbar_popup: None,
            quick_documentation: None,
            quick_definition: None,
            double_shift: Default::default(),
            menu_bar,
            floating_menu_bar: None,
            hovered_tool_window: None,
            main_window: window.window_handle(),
            docked_sizes: Default::default(),
            notifications,
            while_head: Vec::new(),
            process_balloons,
            modal_progress: None,
            has_saved: false,
            tool_window_balloon,
            scale_indicator: cx.new(|_| ide_zoom::ScaleIndicator::default()),
            rename_popup: None,
            got_it_tooltips: cx.new(|cx| jolt_ui::got_it_tooltip::GotItTooltips::new(window, cx)),
            usage_views,
            hierarchy_views,
            terminals,
            terminals_to_close: Vec::new(),
            changes_window,
            repository_browsers,
            switcher: None,
            recent_locations: None,
            line_bookmarks: None,
            bookmarks_view,
            problems_view,
            structure_view,
            nav_bar,
            problems_tab_strip: jolt_ui::content_tab_strip::ContentTabStrip::new(cx),
            stripe_bounds,
            stripe_buttons,
            fetching: false,
            repository_changes: 0,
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
        workbench.start_shown_terminal(window, cx);
        workbench.read_branch(cx);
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
        let report = |this: &mut Self, remotes: &[String], results: &[jolt_git::FetchResult], _: &mut Window, cx: &mut Context<Self>| {
            let auto_fetch = cx.try_global::<jolt_settings::GitOptions>().is_some_and(|options| options.auto_fetch);
            notify(&cx.weak_entity(), crate::git_operations::fetch_notification(&this.root, remotes, results, auto_fetch), cx);
        };
        self.fetch_remotes(None, report, window, cx);
    }

    /// `GitPullDialog.performFetch`: fetches the remote for the dialog, which says nothing of the result.
    fn fetch_for_pull(&mut self, remote: Option<String>, then: Box<dyn FnOnce(&mut App)>, window: &mut Window, cx: &mut Context<Self>) {
        if self.fetching {
            return;
        }
        let Some(remote) = remote else {
            // GitBundle `pull.fetch.failed.notification.title` and `.text`.
            let (title, text) = ("Cannot load remote branches", "Select a local and a remote repository");
            let failed = Notification::new(
                crate::git_operations::VCS_NOTIFICATIONS,
                title,
                text,
                jolt_ui::notification_balloon::NotificationType::Error,
            );
            return notify(window, failed, cx);
        };
        self.fetch_remotes(Some(remote), move |_, _, _, _, cx| cx.defer(then), window, cx);
    }

    /// Fetches a remote or all of them in the background (`GitFetchSupport`), unless a fetch runs, then reloads the log.
    fn fetch_remotes(
        &mut self,
        only: Option<String>,
        then: impl FnOnce(&mut Self, &[String], &[jolt_git::FetchResult], &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.fetching {
            return;
        }
        let Some(repository) = crate::git::Repository::discover(&self.root, cx) else { return };
        let options = cx.try_global::<jolt_settings::GitOptions>().cloned().unwrap_or_default();
        let tags = jolt_git::FetchTagsMode::from_index(options.fetch_tags);
        self.set_fetching(true, cx);
        let progress = jolt_git::Progress::default();
        let (cancel, told) = (progress.clone(), progress.clone());
        let process = self.processes.update(cx, |processes, cx| {
            // GitBundle `fetching`.
            processes.start("Fetching\u{2026}".to_owned(), Some(std::rc::Rc::new(move |_| cancel.cancel())), Default::default(), cx)
        });
        let task = cx.background_spawn(async move {
            let remotes = match only {
                Some(remote) => vec![remote],
                None => repository.remotes().await.unwrap_or_default(),
            };
            repository.fetch(&remotes, tags, &progress).await.map(|results| (remotes, results))
        });
        let telling = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                // GitBundle `git.fetch.progress` over git's last line (`withIndicator`, `doFetch`).
                let (text, details) = ("Fetching\u{2026}".into(), told.line().into());
                let status = crate::background_processes::Status { text, details, fraction: None };
                let told = this.update(cx, |this, cx| {
                    this.processes.update(cx, |processes, cx| processes.set_status(process, status, cx));
                });
                if told.is_err() {
                    return;
                }
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = task.await;
            drop(telling);
            this.update_in(cx, |this, window, cx| {
                this.set_fetching(false, cx);
                this.processes.update(cx, |processes, cx| processes.finish(process, cx));
                // The repository changed: the log reloads (`GitRepository.update`).
                this.log_view.update(cx, |log, cx| log.refresh(cx));
                // One that was cancelled says nothing (`ProcessCanceledException`).
                if let Some((remotes, results)) = done {
                    then(this, &remotes, &results, window, cx);
                }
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
        let (state, name) = match id {
            "Git.Merge.Abort" => (RepositoryState::Merging, "merge"),
            "Git.CherryPick.Abort" => (RepositoryState::Grafting, "cherry-pick"),
            "Git.Revert.Abort" => (RepositoryState::Reverting, "revert"),
            "Git.Rebase.Abort" => (RepositoryState::Rebasing, "rebase"),
            _ => return,
        };
        // `GitOperationActionBase`: the repository in that state.
        self.in_state(state, window, cx, move |this, repository, window, cx| this.ask_to_abort(repository, state, name, window, cx));
    }

    /// Goes on if the repository is still in this state.
    fn in_state(
        &mut self,
        state: jolt_git::RepositoryState,
        window: &mut Window,
        cx: &mut Context<Self>,
        go_on: impl FnOnce(&mut Self, crate::git::Repository, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(repository) = crate::git::Repository::discover(&self.root, cx) else { return };
        let of = repository.clone();
        let current = Box::pin(async move { of.state().await });
        crate::workers::detach(crate::workers::then_in(current, self, window, cx, move |this, current, window, cx| {
            if current == state {
                go_on(this, repository, window, cx);
            }
        }));
    }

    fn ask_to_abort(
        &mut self,
        repository: crate::git::Repository,
        state: jolt_git::RepositoryState,
        name: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use jolt_git::RepositoryState;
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
            help: None,
            title: title.into(),
            message: message.into(),
            options: vec!["Abort".into(), "Cancel".into()],
            default: 0,
            icon: jolt_ui::alert_dialog::AlertIcon::Question,
        };
        let workbench = cx.weak_entity();
        jolt_ui::alert_dialog::AlertDialog::show(
            options,
            window,
            move |choice, cx| {
                if choice != Some(0) {
                    return;
                }
                let root = repository.root().to_owned();
                let task = cx.background_spawn(async move { repository.abort(state).await });
                cx.spawn(async move |cx| {
                    let result = task.await;
                    cx.update(|cx| {
                        let (success_id, error_id, failed_title, succeeded) = if rebase {
                            (
                                "git.rebase.abort.succeeded",
                                "git.rebase.abort.failed",
                                "Abort rebase failed".to_owned(),
                                "Abort rebase succeeded".to_owned(),
                            )
                        } else {
                            let ids = match name {
                                "merge" => ("git.merge.abort.success", "git.merge.abort.failed"),
                                "cherry-pick" => ("git.cherry.pick.abort.success", "git.cherry.pick.abort.failed"),
                                _ => ("git.revert.abort.success", "git.revert.abort.failed"),
                            };
                            (ids.0, ids.1, format!("{capitalised} abort failed"), format!("{capitalised} abort succeeded"))
                        };
                        match result {
                            Ok(stashed) => {
                                notify_success(&workbench, success_id, "", &succeeded, cx);
                                if let Some(notice) = crate::update_process::stashed_notice(stashed, "rebase", &root) {
                                    notice.show(&workbench, cx);
                                }
                            }
                            Err(error) => notify_error_with_details(&workbench, error_id, &failed_title, &error.presentable(), cx),
                        }
                        workbench
                            .update(cx, |this, cx| {
                                this.log_view.update(cx, |log, cx| log.refresh(cx));
                                this.commit_view.update(cx, |view, cx| view.refresh(cx));
                            })
                            .ok();
                    });
                })
                .detach();
            },
            cx,
        );
    }

    /// `GitMergeCommitAction`: commits the merge in progress in the background, reporting a
    /// failure (`executeMergeCommit`), then reloads the views.
    fn merge_commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.in_state(jolt_git::RepositoryState::Merging, window, cx, |_, repository, window, cx| {
            Self::commit_merge(repository, window, cx)
        });
    }

    fn commit_merge(repository: crate::git::Repository, window: &mut Window, cx: &mut Context<Self>) {
        let task = cx.background_spawn(async move { repository.merge_commit().await });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if let Err(error) = result {
                    notify_error(&cx.weak_entity(), "git.merge.commit.error", "Merge commit failed", &error.presentable(), cx);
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
        self.with_repository(window, cx, |this, repository, info, window, cx| {
            let initial = info.head.branch.clone().unwrap_or_default();
            this.new_branch_dialog(repository, info.refs, "HEAD".into(), "Create New Branch".into(), initial, window, cx);
        });
    }

    /// `GitBranchesAction`: the Branches popup, centered in the window.
    fn show_branches_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = crate::git::Repository::discover(&self.root, cx) else { return };
        crate::branches_popup::BranchesPopup::show(repository, self.root.clone(), cx.weak_entity(), None, window, cx);
    }

    /// `ExpandableComboAction`: the Branches popup under the toolbar's widget (`showUnderneathOf`,
    /// its content lined up with the widget's).
    /// A main toolbar widget was clicked: its popup, under it.
    pub(crate) fn toolbar_widget_clicked(
        &mut self,
        widget: main_toolbar::ToolbarWidget,
        bounds: gpui::Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use main_toolbar::ToolbarWidget;
        // The other `ActionButton`s of the main toolbar whose actions have an id and a text.
        let action = match widget {
            ToolbarWidget::RunConfiguration => Some((
                "RedesignedRunConfigurationSelector",
                "messages.ExecutionBundle",
                "run.configurations.combo.run.current.file.selected",
            )),
            ToolbarWidget::RunMore => Some(("MoreRunToolbarActions", "messages.IdeBundle", "inline.actions.more.actions.text")),
            _ => None,
        };
        if let Some((id, bundle, text)) = action {
            jolt_ui::popup_menu::ActionListener::before(id, ActionTexts::message(bundle, text, &[], cx), cx);
        }
        match widget {
            // `GitToolbarWidgetAction`: the Branches popup.
            ToolbarWidget::Vcs if self.trusted => self.show_branches_popup_under(bounds, window, cx),
            ToolbarWidget::Vcs => self.ask_whether_trusted(false, window, cx),
            ToolbarWidget::Server => {
                let machine = self.root.machine();
                match Standing::of(&machine, cx) {
                    Standing::Refused { .. } => {
                        crate::connection_popup::show(&machine, Some(gpui::point(bounds.left(), bounds.bottom())), window, cx);
                    }
                    _ => crate::workers::connect(&machine, cx),
                }
            }
            ToolbarWidget::MainMenu => self.menu_bar.update(cx, |menu, cx| menu.toggle(window, cx)),
            ToolbarWidget::Settings => self.show_settings_entry_point(bounds, window, cx),
            ToolbarWidget::MoreToolWindows => self.show_more_tool_windows(window, cx),
            ToolbarWidget::RunConfiguration => self.show_run_configurations(bounds, window, cx),
            ToolbarWidget::RunMore => self.show_run_more(bounds, window, cx),
            ToolbarWidget::Sidebar => project_sidebar::toggle(cx),
            ToolbarWidget::Project | ToolbarWidget::AddProject | ToolbarWidget::AllProjects => {
                self.toolbar_popup = crate::project_widget::open_popup(widget, bounds, window, cx);
                self.toolbar.popup = Some(widget);
                cx.notify();
            }
            ToolbarWidget::File if window.modifiers().shift => self.editors.update(cx, |editors, cx| editors.close_shown_file(window, cx)),
            ToolbarWidget::File => self.show_recent_files_under(bounds, window, cx),
            ToolbarWidget::CloseFile => self.editors.update(cx, |editors, cx| editors.close_shown_file(window, cx)),
            // `SearchEverywhereAction`: the popup on its All tab.
            ToolbarWidget::SearchEverywhere => {
                self.announce("SearchEverywhere", cx);
                self.show_search_everywhere("AllTab", window, cx);
            }
            ToolbarWidget::Update => self.update_button_clicked(bounds, window, cx),
            ToolbarWidget::Action(index) => self.added_action_clicked(index, bounds, window, cx),
        }
    }

    /// Whether the window shows this project: it can have others, which go on without being seen. They leave alone what the
    /// window has only one of, as its focus and the main menu.
    fn is_in_front(&self, cx: &Context<Self>) -> bool {
        crate::open_projects::is_in_front(cx.entity_id(), cx)
    }

    /// The window became the active one, showing this project.
    fn became_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Another application may have copied something.
        self.clipboard_changed(cx);
        jolt_ui::owned_window::order_above_owner(window, self.owned_windows(window, cx), cx);
        self.update_main_menu(window, cx);
        self.ask_once(window, cx);
    }

    /// The main menu presents its actions for the active project.
    fn update_main_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        crate::main_menu::refresh(self.root.clone(), cx);
        crate::main_menu::set_editor(self.editors.read(cx).edit_menu_state(window, cx), cx);
        crate::main_menu::set_places(self.editors.read(cx).places_state(), cx);
    }

    /// The windows that come to the front with the project's.
    fn owned_windows(&self, window: &Window, cx: &App) -> Vec<gpui::AnyWindowHandle> {
        // The floating tool windows are the frame's (`FloatingDecorator` is its dialog). So is the Find in Files popup.
        let find = self.editors.read(cx).find_window();
        // And its dialogs that don't block it.
        let dialogs = jolt_ui::dialog::modeless_dialogs(window, cx);
        let owned = self.floating.values().map(|float| (*float).into()).chain(find).chain(dialogs);
        owned.filter(|window| !crate::OpenProjects::is_hidden(*window, cx)).collect()
    }

    /// The window shows this project from now on, with the focus on `focused`, or on the open editor if nothing had it.
    pub(crate) fn came_to_front(&mut self, focused: Option<FocusHandle>, window: &mut Window, cx: &mut Context<Self>) {
        // The window's title is another project's.
        self.frame_title = None;
        jolt_ui::got_it_tooltip::GotItTooltips::show_in_window(&self.got_it_tooltips, window, cx);
        // The hint comes after the question.
        if self.is_new() {
            self.ask_once(window, cx);
        } else {
            project_sidebar::show_hint(window, cx);
        }
        match focused {
            Some(focused) => window.focus(&focused, cx),
            None => self.activate_editor(window, cx),
        }
        let hidden = crate::OpenProjects::hidden(cx.entity_id(), cx).map(std::mem::take).unwrap_or_default();
        jolt_ui::owned_window::order_above_owner(window, hidden, cx);
        if window.is_window_active() {
            self.update_main_menu(window, cx);
        } else {
            crate::main_menu::refresh(self.root.clone(), cx);
        }
    }

    /// The window shows another project from now on.
    pub(crate) fn left_front(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // It shows again in the next project.
        self.got_it_tooltips.update(cx, |tooltips, cx| tooltips.hide(project_sidebar::HINT, window, cx));
        self.context_menu.close(cx);
        self.close_trust_popup(cx);
        if let Some(popup) = self.toolbar_popup.take() {
            popup.close(cx);
        }
        // The Settings dialog is the window's, whichever project it shows.
        let settings = jolt_settings::dialog_window(cx);
        let owned: Vec<_> = self.owned_windows(window, cx).into_iter().filter(|owned| Some(*owned) != settings).collect();
        jolt_ui::owned_window::hide(owned.iter().copied(), cx);
        if let Some(hidden) = crate::OpenProjects::hidden(cx.entity_id(), cx) {
            *hidden = owned;
        }
    }

    /// Saves the files and the workspace before the project closes. `then` hears whether all is saved.
    pub(crate) fn prepare_to_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(bool, &mut Window, &mut App) + 'static,
    ) {
        if !self.editors.update(cx, |editors, cx| editors.has_unsaved(cx)) {
            self.editors.update(cx, |editors, cx| editors.close_find(window, cx));
            self.save_workspace(cx);
            return then(true, window, cx);
        }
        let (this, handle) = (cx.weak_entity(), window.window_handle());
        let saved = move |_: &mut EditorArea, is_saved: bool, _: &mut Window, cx: &mut Context<EditorArea>| {
            // The answer may have come while this is updated.
            cx.defer(move |cx| {
                let end = |window: &mut Window, cx: &mut App| match is_saved {
                    // It may have been changed again since.
                    true => _ = this.update(cx, |this, cx| this.prepare_to_close(window, cx, then)),
                    false => then(false, window, cx),
                };
                handle.update(cx, |_, window, cx| end(window, cx)).ok();
            });
        };
        self.editors.update(cx, |editors, cx| editors.save_all_then(crate::editor_area::SaveReason::Asked, window, cx, saved));
    }

    /// The project was closed.
    pub(crate) fn closed(&mut self, cx: &mut Context<Self>) {
        self.close_windows(cx.entity_id(), cx);
    }

    /// Takes the project off the open ones, and closes its windows.
    fn close_windows(&mut self, id: gpui::EntityId, cx: &mut App) {
        let floating = self.floating.drain().map(|(_, float)| float.into());
        let owned: Vec<gpui::AnyWindowHandle> = floating.chain(crate::OpenProjects::closed(id, cx)).collect();
        for window in owned {
            // One that is gone already has nothing to close.
            window.update(cx, |_, window, _| window.remove_window()).ok();
        }
    }

    /// What the list of projects reads of the toolbar.
    pub(crate) fn toolbar(&self) -> &MainToolbarModel {
        &self.toolbar
    }

    /// What the list of projects compares to know whether there may be other commits.
    pub(crate) fn repository_changes(&self) -> usize {
        self.repository_changes
    }

    /// How many files have changed in the project.
    pub(crate) fn changed_files(&self, cx: &App) -> usize {
        self.commit_view.read(cx).changed_count()
    }

    /// `FilenameToolbarWidgetAction.createPopup`: the recent files but the last one, under the widget.
    fn show_recent_files_under(&mut self, bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use jolt_ui::list_popup::{ListEntry, ListItem, PopupWindow};
        let files = self.editors.read(cx).recent_files(cx);
        if files.len() < 2 {
            return;
        }
        let entry = |file: &crate::switcher::FileItem| {
            let item = ListItem::new(file.path.to_stored().into_owned(), file.name.clone()).icon(file.icon);
            ListEntry::Item(item.color(file.color))
        };
        let entries = files[1..].iter().map(entry).collect();
        let origin = window.bounds().origin + gpui::point(bounds.left() + main_toolbar::popup_x_offset(cx.theme()), bounds.bottom());
        let (editors, main) = (self.editors.clone(), window.window_handle());
        let open = move |path: SharedString, cx: &mut App| {
            let paths = vec![MachinePathBuf::from(path.as_ref())];
            main.update(cx, |_, window, cx| {
                editors.update(cx, |editors, cx| editors.open_from_switcher(paths, crate::switcher::OpenIn::Tab, window, cx));
            })
            .ok();
        };
        self.toolbar_popup = Some(PopupWindow::open(None, entries, Default::default(), origin, window, open, cx));
        self.toolbar.popup = Some(main_toolbar::ToolbarWidget::File);
        cx.notify();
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
        crate::file_structure_popup::show(path, client.as_ref(), &self.editors, self.root.clone(), window, cx);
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
        let mut items = self.editors.read(cx).switcher_items(id != "Switcher", cx);
        let action_id = |id: &str| format!("Activate{}ToolWindow", id.replace(' ', ""));
        items.tools = self
            .tool_windows
            .iter()
            .filter(|tw| tw.on_stripe)
            .map(|tw| ToolItem {
                id: tw.id,
                title: tw.title.clone(),
                icon: tw.small_icon(),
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

    fn show_recent_locations(
        &mut self,
        source: crate::recent_locations::Source,
        only_edited: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::recent_locations::{self, RecentLocationsEvent};
        if self.recent_locations.is_some() {
            return;
        }
        let (area, servers) = (self.editors.downgrade(), self.language_servers.downgrade());
        let popup = recent_locations::show(self.root.clone(), area, servers, (source, only_edited), window, cx);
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
            RecentLocationsEvent::Open(paths) => paths.iter().for_each(|path| this.open_file(path.clone(), window, cx)),
            RecentLocationsEvent::Delete(paths) => this.delete(paths, None, window, cx),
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
            SwitcherEvent::Locations(edited) => self.show_recent_locations(Default::default(), *edited, window, cx),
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
        let editors = self.editors.read(cx);
        let markdown = editors.active_editor().and_then(|(_, editor)| editor.read(cx).markdown_actions());
        let context = crate::main_menu::SearchContext {
            editor: editors.edit_menu_state(window, cx).map(|state| jolt_editor::EditMenuState { markdown, ..state }),
            project_view: self.project_view.read(cx).toggles(cx),
            sticky_language: self.editors.read(cx).sticky_language(cx),
        };
        crate::main_menu::set_search_context(context, cx);
    }

    fn search_everywhere_chose(&mut self, choice: crate::search_everywhere::Choice, window: &mut Window, cx: &mut Context<Self>) {
        use crate::search_everywhere::{Choice, Place};
        match choice {
            Choice::Open { path, place, split } => self.editors.update(cx, |editors, cx| {
                let place = match place {
                    Place::AsItWas => None,
                    Place::Offset(offset) => Some(offset),
                    // Where these are is told by the text.
                    place @ (Place::Line(..) | Place::Position(_)) => {
                        return editors.with_document(&path.clone(), window, cx, move |editors, editor, window, cx| {
                            let document = editor.map(|editor| editor.read(cx).document().clone());
                            let offset = document.and_then(|document| match place {
                                Place::Line(line, column) => {
                                    let line = line.min(document.line_count().saturating_sub(1));
                                    Some(document.char_index(line, column.min(document.line_len(line))))
                                }
                                Place::Position(position) => jolt_lsp::to_offset(document.rope(), position),
                                Place::AsItWas | Place::Offset(_) => None,
                            });
                            editors.open_found(path, offset, split, window, cx);
                        });
                    }
                };
                editors.open_found(path, place, split, window, cx);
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
    fn select_in_project(&mut self, folder: &MachinePath, window: &mut Window, cx: &mut Context<Self>) {
        self.show_tool_window("Project", window, cx);
        self.project_view.update(cx, |view, cx| view.select(folder, cx));
    }

    /// `SettingsEntryPointAction`'s popup.
    fn show_settings_entry_point(&mut self, bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let entries = settings_entries(|id| if id == "ShowSettings" { Some(true) } else { quick_switch::is_enabled(id, cx) }, cx);
        let entries = jolt_ui::list_popup::from_menu(entries);
        let project = (self.toolbar.project_name.clone(), self.root.clone());
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        let popup = jolt_ui::list_popup::PopupWindow::open(
            None,
            entries,
            jolt_ui::list_popup::ListStyle::actions(),
            under_button(bounds, window),
            window,
            move |id, cx| match id.as_ref() {
                "ShowSettings" => jolt_settings::open(Some(project), cx),
                id => {
                    cx.update_window(handle, |_, window, cx| {
                        workbench.update(cx, |this, cx| this.perform_quick_switch(id, window, cx)).ok();
                    })
                    .ok();
                }
            },
            cx,
        );
        self.toolbar_popup = Some(popup);
        self.toolbar.popup = Some(main_toolbar::ToolbarWidget::Settings);
    }

    /// The run widget's popups' least width (`MINIMAL_POPUP_WIDTH`, `setMinimumSize`).
    fn run_widget_popup_style() -> jolt_ui::list_popup::ListStyle {
        const MINIMAL_POPUP_WIDTH: f32 = 310.;
        jolt_ui::list_popup::ListStyle { min_width: MINIMAL_POPUP_WIDTH, ..jolt_ui::list_popup::ListStyle::actions() }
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
            under_button(bounds, window),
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
            under_button(bounds, window),
            window,
            |_, _| {},
            cx,
        );
        self.toolbar_popup = Some(popup);
    }

    fn show_branches_popup_under(&mut self, widget: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = crate::git::Repository::discover(&self.root, cx) else { return };
        let position = gpui::point(widget.left() + main_toolbar::popup_x_offset(cx.theme()), widget.bottom());
        crate::branches_popup::BranchesPopup::show(repository, self.root.clone(), cx.weak_entity(), Some(position), window, cx);
        self.toolbar.popup = Some(main_toolbar::ToolbarWidget::Vcs);
    }

    pub(crate) fn branches_popup_closed(&mut self, cx: &mut Context<Self>) {
        self.toolbar.popup.take_if(|widget| *widget == main_toolbar::ToolbarWidget::Vcs);
        cx.notify();
    }

    /// `GitConfigureRemotesAction`: the Git Remotes dialog, whose only button is OK.
    fn configure_remotes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_repository(window, cx, Self::configure_remotes_dialog);
    }

    fn configure_remotes_dialog(&mut self, repository: crate::git::Repository, info: GitInfo, window: &mut Window, cx: &mut Context<Self>) {
        let workbench = cx.weak_entity();
        let on_changed: std::rc::Rc<dyn Fn(&mut App)> = std::rc::Rc::new(move |cx| {
            workbench.update(cx, |this, cx| this.refresh_vcs(cx)).ok();
        });
        let project_window = window.window_handle();
        let content = cx.new(|cx| crate::remotes_dialog::RemotesDialog::new(&repository, &info, project_window, on_changed, window, cx));
        let content_size = content.read(cx).preferred_size(cx);
        let focus = content.read(cx).focus(cx);
        let options = jolt_ui::dialog::DialogOptions {
            // The decorator around the table's scroll pane, at their minimum.
            content_min_size: Some(jolt_ui::toolbar_decorator::ToolbarDecorator::minimum_size(
                jolt_ui::table::Table::scroll_pane_minimum_size(),
            )),
            buttons: vec![jolt_ui::dialog::DialogButton::default("OK")],
            focus: Some(focus),
            place: Some(jolt_settings::window_state::dialog_place(&self.root, "git4idea.remote.GitConfigureRemotesDialog", window, cx)),
            ..jolt_ui::dialog::DialogOptions::new("Git Remotes", content, content_size)
        };
        jolt_ui::dialog::DialogWrapper::open(options, window, |_, _| {}, cx);
    }

    /// `GitResetHead`: the Reset Head dialog, then `git reset`, a failure reported; the views read
    /// the repository again.
    fn reset_head(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_repository(window, cx, Self::reset_head_dialog);
    }

    fn reset_head_dialog(&mut self, repository: crate::git::Repository, info: GitInfo, window: &mut Window, cx: &mut Context<Self>) {
        let content = cx.new(|cx| crate::reset_dialog::ResetDialog::new(&repository, &info, cx));
        let form = content.read(cx).form(window, cx);
        let content_size = form.preferred_size();
        let focus = content.read(cx).focus(cx);
        let result = content.clone();
        let options = jolt_ui::dialog::DialogOptions {
            content_min_size: Some(form.minimum_size()),
            // `validateFields` sets its error and enables Reset again at once: Reset stays enabled.
            buttons: vec![jolt_ui::dialog::DialogButton::new("Cancel"), jolt_ui::dialog::DialogButton::default("Reset")],
            help: Some("gitResetHead"),
            focus: Some(focus),
            place: Some(jolt_settings::window_state::dialog_place(&self.root, "git4idea.ui.GitResetDialog", window, cx)),
            ..jolt_ui::dialog::DialogOptions::new("Reset Head", content, content_size)
        };
        let workbench = cx.weak_entity();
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
                    let mode = jolt_git::ResetMode::of_name(mode).unwrap_or_default();
                    {
                        let reset = jolt_protocol::GitOperation::Reset { mode, commit };
                        cx.background_spawn(
                            async move { repository.run_operation(reset, jolt_protocol::GitLocalChanges::Keep).await.failure },
                        )
                    }
                };
                cx.spawn(async move |cx| {
                    let result = task.await;
                    cx.update(|cx| {
                        if let Err(error) = result {
                            notify_error_with_details(&workbench, "git.reset.failed", "Resetting HEAD\u{2026}", &error.presentable(), cx);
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
        self.with_repository(window, cx, Self::tag_dialog);
    }

    fn tag_dialog(&mut self, repository: crate::git::Repository, info: GitInfo, window: &mut Window, cx: &mut Context<Self>) {
        let content = cx.new(|cx| crate::tag_dialog::TagDialog::new(&repository, &info, window, cx));
        let form = content.read(cx).form(window, cx);
        let content_size = form.preferred_size();
        let focus = content.read(cx).focus(cx);
        let (error, enabled, result) = (content.downgrade(), content.downgrade(), content.clone());
        let options = jolt_ui::dialog::DialogOptions {
            content_min_size: Some(form.minimum_size()),
            buttons: vec![
                jolt_ui::dialog::DialogButton::new("Cancel"),
                jolt_ui::dialog::DialogButton::default("Create Tag")
                    .enabled_when(move |cx| enabled.upgrade().is_some_and(|dialog| dialog.read(cx).status(cx).1)),
            ],
            help: Some("reference.VersionControl.Git.TagFiles"),
            focus: Some(focus),
            // `setErrorText`.
            error: Some(std::rc::Rc::new(move |cx| error.upgrade().and_then(|dialog| dialog.read(cx).status(cx).0))),
            place: Some(jolt_settings::window_state::dialog_place(&self.root, "git4idea.ui.GitTagDialog", window, cx)),
            ..jolt_ui::dialog::DialogOptions::new("Tag", content, content_size)
        };
        let workbench = cx.weak_entity();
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
                    cx.background_spawn(async move { repository.create_tag(&name, force, &message, &object).await })
                };
                let name = request.name;
                cx.spawn(async move |cx| {
                    let result = task.await;
                    cx.update(|cx| match result {
                        Ok(()) => notify_success(&workbench, "git.tag.created", &name, &format!("Created tag {name} successfully."), cx),
                        Err(error) => {
                            notify_error_with_details(&workbench, "git.tag.not.created", "Could not create tag", &error.presentable(), cx)
                        }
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
        let Some(repository) = crate::git::Repository::discover(&self.root, cx) else { return };
        let message = "Enter reference (branch, tag) name or commit hash:";
        let content = cx.new(|cx| crate::ref_dialog::RefDialog::new(message, window, cx));
        let content_size = content.read(cx).preferred_size(window, cx);
        let focus = content.read(cx).focus(cx);
        let result = content.clone();
        let options = jolt_ui::dialog::DialogOptions {
            buttons: vec![jolt_ui::dialog::DialogButton::new("Cancel"), jolt_ui::dialog::DialogButton::default("OK")],
            focus: Some(focus),
            ..jolt_ui::dialog::DialogOptions::new("Checkout", content, content_size)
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
        repository: crate::git::Repository,
        branch: String,
        has_upstream: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.with_info(repository, window, cx, move |this, repository, info, window, cx| {
            this.rename_branch_dialog(repository, info.refs, branch, has_upstream, window, cx);
        });
    }

    fn rename_branch_dialog(
        &mut self,
        repository: crate::git::Repository,
        refs: Vec<jolt_git::Ref>,
        branch: String,
        has_upstream: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = crate::new_branch_dialog::Mode::Rename { has_upstream };
        let content = cx.new(|cx| crate::new_branch_dialog::NewBranchDialog::new(&branch, &refs, mode, window, cx));
        let (content_size, least) = content.update(cx, |dialog, cx| (dialog.preferred_size(window, cx), dialog.minimum_size(window, cx)));
        let focus = content.read(cx).focus(cx);
        let (valid, apply, result) = (content.downgrade(), content.clone(), content.clone());
        let options = jolt_ui::dialog::DialogOptions {
            buttons: vec![
                jolt_ui::dialog::DialogButton::new("Cancel"),
                jolt_ui::dialog::DialogButton::default("Rename").enabled_when(move |cx| {
                    valid.upgrade().is_some_and(|dialog| dialog.read(cx).validation(cx).is_none_or(|validation| validation.warning))
                }),
            ],
            focus: Some(focus),
            before_close: Some(std::rc::Rc::new(move |closed, _, cx| {
                closed != jolt_ui::dialog::DialogResult::Button(1) || apply.update(cx, |dialog, cx| dialog.apply(cx))
            })),
            content_min_size: Some(least),
            ..jolt_ui::dialog::DialogOptions::new(format!("Rename Branch {branch}"), content, content_size)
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
        repository: crate::git::Repository,
        start: String,
        title: SharedString,
        initial: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.with_info(repository, window, cx, move |this, repository, info, window, cx| {
            this.new_branch_dialog(repository, info.refs, start, title, initial, window, cx);
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn new_branch_dialog(
        &mut self,
        repository: crate::git::Repository,
        refs: Vec<jolt_git::Ref>,
        start: String,
        title: SharedString,
        initial: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = crate::new_branch_dialog::Mode::Create;
        let content = cx.new(|cx| crate::new_branch_dialog::NewBranchDialog::new(&initial, &refs, mode, window, cx));
        let (content_size, least) = content.update(cx, |dialog, cx| (dialog.preferred_size(window, cx), dialog.minimum_size(window, cx)));
        let focus = content.read(cx).focus(cx);
        let (valid, apply, result) = (content.downgrade(), content.clone(), content.clone());
        let options = jolt_ui::dialog::DialogOptions {
            buttons: vec![
                jolt_ui::dialog::DialogButton::new("Cancel"),
                // `DialogWrapper.updateErrorInfo`: Create waits for an error to be fixed.
                jolt_ui::dialog::DialogButton::default("Create").enabled_when(move |cx| {
                    valid.upgrade().is_some_and(|dialog| dialog.read(cx).validation(cx).is_none_or(|validation| validation.warning))
                }),
            ],
            focus: Some(focus),
            before_close: Some(std::rc::Rc::new(move |closed, _, cx| {
                closed != jolt_ui::dialog::DialogResult::Button(1) || apply.update(cx, |dialog, cx| dialog.apply(cx))
            })),
            content_min_size: Some(least),
            ..jolt_ui::dialog::DialogOptions::new(title, content, content_size)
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
        repository: crate::git::Repository,
        refs: Vec<jolt_git::Ref>,
        name: String,
        start: String,
        checkout: bool,
        reset: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_local =
            |r: &&jolt_git::Ref| r.kind == jolt_git::RefKind::LocalBranch && crate::new_branch_dialog::same_branch(&r.name, &name);
        let local = refs.iter().find(is_local).map(|local| local.name.clone());
        let (of, from) = (repository.clone(), start.clone());
        let has_more = Box::pin(async move {
            match local {
                Some(local) => of.has_commits_beyond(&from, &local).await,
                None => false,
            }
        });
        crate::workers::detach(crate::workers::then_in(has_more, self, window, cx, move |this, has_more, window, cx| {
            this.branch_from_checked(repository, name, start, has_more, checkout, reset, window, cx);
        }));
    }

    #[allow(clippy::too_many_arguments)]
    fn branch_from_checked(
        &mut self,
        repository: crate::git::Repository,
        name: String,
        start: String,
        has_more: bool,
        checkout: bool,
        reset: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::branch_actions::BranchAction;
        let start_point = start.as_str();
        let run = crate::branch_actions::run;
        let (workbench, handle) = (cx.weak_entity(), window.window_handle());
        let check_out = |reset| BranchAction::CheckoutNew { name: name.clone(), start: start.clone(), reset };
        let create = |force| BranchAction::Create { name: name.clone(), start: start.clone(), force };
        if !has_more {
            return run(repository, if checkout { check_out(reset) } else { create(reset) }, handle, workbench, cx);
        }
        // `CheckoutConflictResolution.REBASE`: the branch rebased onto the start point.
        let rebase = || BranchAction::CheckoutAndRebase { branch: name.clone(), current: start.clone() };
        // `performCheckout`/`performCreate`'s questions: Git's options, then IdeBundle's `&Cancel`;
        // with no icon, `AlertMessagesManager.getIcon` gives the information one.
        let (message, options, actions): (String, Vec<SharedString>, Vec<BranchAction>) = match (checkout, reset) {
            (true, true) => (
                format!(
                    "Local branch '{name}' has commits that do not exist in '{start_point}'. Rebase '{name}' onto '{start_point}', or drop local commits?"
                ),
                vec!["Rebase onto Remote".into(), "Drop Local Commits".into(), "&Cancel".into()],
                vec![rebase(), check_out(true)],
            ),
            (true, false) => (
                format!(
                    "Local branch '{name}' has commits that do not exist in '{start_point}'. Rebase '{name}' onto '{start_point}', or checkout '{name}'?"
                ),
                vec!["Rebase onto Remote".into(), "Checkout Local Branch".into(), "&Cancel".into()],
                vec![rebase(), BranchAction::Checkout(name.clone())],
            ),
            (false, true) => (
                format!("Local branch '{name}' has commits that do not exist in '{start_point}'. Do you want to drop local commits?"),
                vec!["Drop Local Commits".into(), "&Cancel".into()],
                vec![create(true)],
            ),
            (false, false) => (
                format!(
                    "Local branch '{name}' has commits that do not exist in '{start_point}'. Do you want to create a branch in other repositories?"
                ),
                vec!["Create".into(), "&Cancel".into()],
                vec![create(false)],
            ),
        };
        let alert = jolt_ui::alert_dialog::AlertOptions {
            do_not_ask: None,
            help: None,
            title: format!("Checkout {start_point}").into(),
            message: message.into(),
            options,
            default: 0,
            icon: jolt_ui::alert_dialog::AlertIcon::Information,
        };
        let answered = move |choice: Option<usize>, cx: &mut App| {
            if let Some(action) = choice.and_then(|choice| actions.into_iter().nth(choice)) {
                run(repository, action, handle, workbench, cx);
            }
        };
        jolt_ui::alert_dialog::AlertDialog::show(alert, window, answered, cx);
    }

    /// `GitStash`: the Stash dialog, then `git stash push` in the background
    /// (`GitStashOperations.runStashInBackground`), reported and the views reloaded.
    fn stash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_repository(window, cx, Self::stash_dialog);
    }

    fn stash_dialog(&mut self, repository: crate::git::Repository, info: GitInfo, window: &mut Window, cx: &mut Context<Self>) {
        let branch = info.head.branch;
        let (project, root) = (self.root.clone(), repository.root().to_path_buf());
        let content = cx.new(|cx| crate::stash_dialog::StashDialog::new(&project, &root, branch, window, cx));
        let content_size = content.update(cx, |dialog, cx| dialog.preferred_size(window, cx));
        let focus = content.read(cx).focus(cx);
        let result = content.clone();
        let options = jolt_ui::dialog::DialogOptions {
            buttons: vec![jolt_ui::dialog::DialogButton::new("Cancel"), jolt_ui::dialog::DialogButton::default("Create Stash")],
            help: Some("reference.VersionControl.Git.Stash"),
            focus: Some(focus),
            place: Some(jolt_settings::window_state::dialog_place(&self.root, "git4idea.stash.ui.GitStashDialog", window, cx)),
            ..jolt_ui::dialog::DialogOptions::new("Stash", content, content_size)
        };
        let workbench = cx.weak_entity();
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |closed, cx| {
                let dialog = result.read(cx);
                let (message, keep_index, include_untracked) = (dialog.message(cx), dialog.keep_index(), dialog.include_untracked());
                // `GitStashDialog.dispose`, however it closes.
                if !message.is_empty() {
                    jolt_settings::vcs_configuration::save_commit_message(&project, &message);
                }
                if closed != jolt_ui::dialog::DialogResult::Button(1) {
                    return;
                }
                let root_name = repository.root().file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                let task = cx.background_spawn(async move { repository.stash_push(keep_index, include_untracked, &message).await });
                cx.spawn(async move |cx| {
                    let result = task.await;
                    cx.update(|cx| {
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
                                notify(&workbench, notification, cx);
                            }
                            Err(error) => notify_error_with_details(
                                &workbench,
                                "git.stash.failed",
                                &format!("Failed to stash '{root_name}'"),
                                &error.presentable(),
                                cx,
                            ),
                        }
                        workbench
                            .update(cx, |this, cx| {
                                this.log_view.update(cx, |log, cx| log.refresh(cx));
                                this.commit_view.update(cx, |view, cx| view.refresh(cx));
                            })
                            .ok();
                    });
                })
                .detach();
            },
            cx,
        );
    }

    /// `CommonUpdateProjectAction`: the Update Project dialog, unless it was told not to show, then
    /// the update with the method it picked.
    fn update_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(repository) = crate::git::Repository::discover(&self.root, cx) else { return };
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        let method = crate::update_process::UpdateMethod::saved(cx);
        if !jolt_settings::vcs_configuration::shows_update_options(&self.root) {
            run_update(repository, method, workbench, cx);
            return;
        }
        let content = cx.new(|_| crate::update_project::UpdateProjectDialog::new(method));
        let content_size = content.update(cx, |dialog, cx| dialog.preferred_size(window, cx));
        let checked = std::rc::Rc::new(std::cell::Cell::new(false));
        let options = jolt_ui::dialog::DialogOptions {
            // `UpdateOptionsDialog.getDoNotShowMessage`.
            do_not_ask: Some(jolt_ui::dialog::DoNotAsk { text: "Don't show again".into(), checked: checked.clone() }),
            // `GitUpdateOptionsDialog.createLeftSideActions`, for a single repository.
            left_buttons: vec![jolt_ui::dialog::DialogButton::new("Reset to the Remote Branch")],
            buttons: vec![jolt_ui::dialog::DialogButton::new("Cancel"), jolt_ui::dialog::DialogButton::default("OK")],
            help: Some("reference.VersionControl.Git.UpdateProject"),
            place: Some(jolt_settings::window_state::dialog_place(
                &self.root,
                "com.intellij.openapi.vcs.update.UpdateOrStatusOptionsDialogupdate-v2",
                window,
                cx,
            )),
            ..jolt_ui::dialog::DialogOptions::new("Update Project", content.clone(), content_size)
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
                        jolt_settings::vcs_configuration::set_shows_update_options(&root, false);
                    }
                    run_update(repository, method, workbench, cx);
                }
                jolt_ui::dialog::DialogResult::Left(0) => reset_to_remote(repository, handle, workbench, cx),
                _ => {}
            },
            cx,
        );
    }

    /// `GitPull`: the Pull dialog (`GitPullDialog`), then the pull.
    fn pull(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_repository(window, cx, Self::pull_dialog);
    }

    fn pull_dialog(&mut self, repository: crate::git::Repository, info: GitInfo, window: &mut Window, cx: &mut Context<Self>) {
        let current = info.head.branch.clone();
        let (owner, workbench) = (window.window_handle(), cx.weak_entity());
        let fetch: crate::pull_dialog::Fetch = std::rc::Rc::new(move |remote, then, cx| {
            let fetches = |window: &mut Window, cx: &mut App| {
                workbench.update(cx, |this, cx| this.fetch_for_pull(remote, then, window, cx)).ok();
            };
            owner.update(cx, |_, window, cx| fetches(window, cx)).ok();
        });
        let content = cx.new(|cx| crate::pull_dialog::PullDialog::new(&repository, &info, self.root.clone(), fetch, window, cx));
        let content_size = content.read(cx).preferred_size(window, cx);
        let focus = content.read(cx).focus(cx);
        let (link, packed, accept, valid) = (content.clone(), content.clone(), content.clone(), content.clone());
        let options = jolt_ui::dialog::DialogOptions {
            south_additional: Some(jolt_ui::dialog::SouthAdditional {
                width: crate::pull_dialog::PullDialog::link_width(window, cx),
                height: 0.,
                render: std::rc::Rc::new(move |_, cx| link.update(cx, |dialog, cx| dialog.render_link(cx))),
            }),
            window_min_size: Some(crate::git_options::DIALOG_MIN_SIZE),
            pack: Some(jolt_ui::dialog::Follow::Preferred(std::rc::Rc::new(move |cx| {
                let dialog = packed.read(cx);
                dialog.options.packed(gpui::size(content_size.width, dialog.preferred_height(cx)), true)
            }))),
            buttons: vec![
                jolt_ui::dialog::DialogButton::new("Cancel"),
                jolt_ui::dialog::DialogButton::default("Pull").enabled_when(move |cx| valid.read(cx).ok_enabled(cx)),
            ],
            help: Some("reference.VersionControl.Git.Pull"),
            focus: Some(focus),
            before_close: Some(std::rc::Rc::new(move |closed, window, cx| {
                closed != jolt_ui::dialog::DialogResult::Button(1) || accept.update(cx, |dialog, cx| dialog.try_accept(window, cx))
            })),
            // `GitPullDialog.updateTitle`: the local branch it pulls to.
            ..jolt_ui::dialog::DialogOptions::new(
                current.map_or_else(|| "Pull".to_owned(), |branch| format!("Pull to {branch}")),
                content.clone(),
                content_size,
            )
        };
        let workbench = cx.weak_entity();
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |closed, cx| {
                if closed == jolt_ui::dialog::DialogResult::Button(1) {
                    let request = content.read(cx).request(cx);
                    run_pull(repository, request, workbench, cx);
                }
            },
            cx,
        );
    }

    /// `GitMerge`: the Merge dialog (`GitMergeDialog`), then the merge.
    fn merge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_repository(window, cx, Self::merge_dialog);
    }

    fn merge_dialog(&mut self, repository: crate::git::Repository, info: GitInfo, window: &mut Window, cx: &mut Context<Self>) {
        let current = info.head.branch.clone();
        let content = cx.new(|cx| crate::merge_dialog::MergeDialog::new(&repository, &info, self.root.clone(), window, cx));
        let content_size = content.read(cx).preferred_size(cx);
        let focus = content.read(cx).focus(cx);
        let (link, packed, accept, valid) = (content.clone(), content.clone(), content.clone(), content.clone());
        let options = jolt_ui::dialog::DialogOptions {
            south_additional: Some(jolt_ui::dialog::SouthAdditional {
                width: crate::merge_dialog::MergeDialog::link_width(window, cx),
                height: 0.,
                render: std::rc::Rc::new(move |_, cx| link.update(cx, |dialog, cx| dialog.render_link(cx))),
            }),
            window_min_size: Some(crate::git_options::DIALOG_MIN_SIZE),
            pack: Some(jolt_ui::dialog::Follow::Preferred(std::rc::Rc::new(move |cx| {
                let dialog = packed.read(cx);
                dialog.options.packed(gpui::size(content_size.width, dialog.preferred_height(cx)), true)
            }))),
            buttons: vec![
                jolt_ui::dialog::DialogButton::new("Cancel"),
                jolt_ui::dialog::DialogButton::default("Merge").enabled_when(move |cx| valid.read(cx).ok_enabled(cx)),
            ],
            help: Some("reference.VersionControl.Git.MergeBranches"),
            focus: Some(focus),
            before_close: Some(std::rc::Rc::new(move |closed, window, cx| {
                closed != jolt_ui::dialog::DialogResult::Button(1) || accept.update(cx, |dialog, cx| dialog.try_accept(window, cx))
            })),
            // `updateDialogTitle`.
            ..jolt_ui::dialog::DialogOptions::new(
                current.map_or_else(|| "Merge Changes".to_owned(), |branch| format!("Merge into {branch}")),
                content.clone(),
                content_size,
            )
        };
        let workbench = cx.weak_entity();
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |closed, cx| {
                if closed == jolt_ui::dialog::DialogResult::Button(1) {
                    let request = content.read(cx).request(cx);
                    run_merge(repository, request, workbench, cx);
                }
            },
            cx,
        );
    }

    /// `GitRebase`: the Rebase dialog, then the rebase (`GitRebaseUtils.rebase`).
    fn rebase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_repository(window, cx, Self::rebase_dialog);
    }

    fn rebase_dialog(&mut self, repository: crate::git::Repository, info: GitInfo, window: &mut Window, cx: &mut Context<Self>) {
        let content = cx.new(|cx| crate::rebase_dialog::RebaseDialog::new(&repository, &info, self.root.clone(), window, cx));
        let content_size = content.read(cx).preferred_size(cx);
        let focus = content.read(cx).focus(cx);
        let (link, packed, accept, enabled) = (content.clone(), content.clone(), content.clone(), content.downgrade());
        let error = content.downgrade();
        let options = jolt_ui::dialog::DialogOptions {
            error: Some(std::rc::Rc::new(move |cx| error.upgrade().and_then(|dialog| dialog.read(cx).error(cx)))),
            south_additional: Some(jolt_ui::dialog::SouthAdditional {
                width: crate::rebase_dialog::RebaseDialog::link_width(window, cx),
                height: 0.,
                render: std::rc::Rc::new(move |_, cx| link.update(cx, |dialog, cx| dialog.render_link(cx))),
            }),
            pack: Some(jolt_ui::dialog::Follow::Preferred(std::rc::Rc::new(move |cx| {
                let dialog = packed.read(cx);
                dialog.options.packed(dialog.preferred_size(cx), false)
            }))),
            buttons: vec![
                jolt_ui::dialog::DialogButton::new("Cancel"),
                // `updateOkActionEnabled`.
                jolt_ui::dialog::DialogButton::default("Rebase")
                    .enabled_when(move |cx| enabled.upgrade().is_some_and(|dialog| dialog.read(cx).can_rebase(cx))),
            ],
            help: Some("reference.VersionControl.Git.Rebase"),
            focus: Some(focus),
            before_close: Some(std::rc::Rc::new(move |closed, window, cx| {
                closed != jolt_ui::dialog::DialogResult::Button(1) || accept.update(cx, |dialog, cx| dialog.try_accept(window, cx))
            })),
            ..jolt_ui::dialog::DialogOptions::new("Rebase", content.clone(), content_size)
        };
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |closed, cx| {
                if closed == jolt_ui::dialog::DialogResult::Button(1) {
                    let request = content.read(cx).request(cx);
                    crate::rebase_process::run(repository, GitRebaseStep::Start(request), handle, workbench, cx).detach();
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
        if changes.worktrees || changes.repository {
            cx.default_global::<crate::WorktreesChanged>();
        }
        if changes.worktrees {
            self.exclusions_changed(cx);
        }
        self.editors.update(cx, |editors, cx| editors.changed_on_disk(&changes, window, cx));
        self.add_external_files(&changes, cx);
        if changes.repository {
            self.refresh_branch(cx);
            self.editors.update(cx, |editors, cx| editors.reload_line_status_bases(cx));
            crate::annotate::close_outdated(cx);
        } else {
            // Git doesn't look at what a build writes, as a rule.
            if changes.index || changes.has_included {
                self.commit_view.update(cx, |view, cx| view.refresh(cx));
            }
        }
    }

    /// The worker can't tell what changed since it was heard last, so all is read again.
    fn worker_began_anew(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.vcs_console.listen_again(&self.root, window, cx);
        cx.default_global::<crate::WorktreesChanged>();
        self.project_view.update(cx, |view, cx| view.refresh(cx));
        self.editors.update(cx, |editors, cx| {
            editors.synchronize(window, cx);
            editors.reload_line_status_bases(cx);
        });
        self.refresh_branch(cx);
    }

    /// The Git views read the repository again, after an operation changed it.
    pub(crate) fn refresh_vcs(&mut self, cx: &mut Context<Self>) {
        self.repository_changes += 1;
        cx.notify();
        self.log_view.update(cx, |log, cx| log.refresh(cx));
        self.commit_view.update(cx, |view, cx| view.refresh(cx));
        crate::main_menu::refresh_shown(&self.root, cx);
        self.expire_notifications(cx);
    }

    /// After a branch operation: the toolbar's branch, the log and the changes.
    pub(crate) fn refresh_branch(&mut self, cx: &mut Context<Self>) {
        self.read_branch(cx);
        self.refresh_vcs(cx);
        cx.notify();
    }

    /// Reads for the toolbar what is checked out.
    fn read_branch(&mut self, cx: &mut Context<Self>) {
        let number = self.branch_reads.next();
        if !self.trusted {
            self.branch_reads.is_current(number);
            self.toolbar.branch = Some(BranchWidget::safe_mode());
            return;
        }
        let answer = crate::workers::ask(&self.root, |folder| jolt_protocol::ReadGitCheckedOut { folder }, cx);
        let answer = match crate::workers::in_time(answer, cx) {
            Ok(checked_out) => return self.show_branch(number, checked_out, cx),
            Err(answer) => answer,
        };
        cx.spawn(async move |this, cx| {
            let checked_out = answer.await;
            this.update(cx, |this, cx| this.show_branch(number, checked_out, cx)).ok();
        })
        .detach();
    }

    /// `None` is no answer, and `Some(None)` no repository.
    fn show_branch(&mut self, number: u64, checked_out: Option<Option<jolt_git::CheckedOut>>, cx: &mut Context<Self>) {
        let Some(checked_out) = checked_out else { return };
        if self.branch_reads.is_current(number) {
            self.toolbar.branch = checked_out.map(|checked_out| BranchWidget::of(checked_out, cx));
            cx.notify();
        }
    }

    /// Whether a fetch runs (`GitFetchSupport.isFetchRunning`).
    pub(crate) fn is_fetching(&self) -> bool {
        self.fetching
    }

    fn set_fetching(&mut self, fetching: bool, cx: &mut Context<Self>) {
        self.fetching = fetching;
        for log in self.all_logs(cx) {
            log.update(cx, |log, cx| log.set_fetching(fetching, cx));
        }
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
        let entries = move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
            // The menu keeps its tool window for what is chosen next.
            this.header_menu_tool = Some(tool);
            this.tool_options_entries(tool, kind, cx).unwrap_or_default()
        };
        jolt_ui::popup_menu::ContextMenu::keep_for_toggles(self, |this| &mut this.context_menu, entries, window, cx);
    }

    /// A tool window's menus, for the docked and the floating header alike: the gear's
    /// (`ToolWindowImpl.createPopupGroup(true)`), the header's and a content tab's
    /// (`ToolWindowContentUi.showContextMenu`: `ToolWindowContextMenu`, the tab's actions, then
    /// `createPopupGroup(false)`), and the stripe button's (`ToolWindowStripeButtonPopup`).
    pub(super) fn tool_options_entries(&self, tool: &'static str, kind: ToolMenu, cx: &App) -> Option<Vec<jolt_ui::popup_menu::MenuEntry>> {
        use jolt_ui::popup_menu::{ActionShortcuts, MenuEntry, MenuIcon, MenuItem};
        let current = self.tool_windows.iter().find(|tw| tw.id == tool)?;
        let anchor = current.anchor;
        let mut dock = MenuItem::new("ToolWindowMove", "Move to");
        dock.submenu = Some(window_actions::places(current, cx));
        // `ToolWindowStripeButtonPopup`: Hide, Move to, Show Tool Window Names.
        if kind == ToolMenu::Stripe {
            return Some(vec![
                MenuEntry::Item(MenuItem::new("HideToolWindowStripeButton", "Hide")),
                MenuEntry::Separator,
                MenuEntry::Item(dock),
                MenuEntry::Separator,
                stripes::show_names_entry(cx),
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
        if let ToolMenu::Tab(index) = kind {
            items.extend(self.tab_entries(tool, index, cx));
        }
        // `CLEANED_TOOL_WINDOW_CONTEXT_MENUS`: only the tab's own.
        if tool == layout::TERMINAL && matches!(kind, ToolMenu::Tab(_) | ToolMenu::Header) {
            return (!items.is_empty()).then_some(items);
        }
        // `GearActionGroup`: the tool window's own gear actions first (`additionalGearActions`).
        let additional = match tool {
            layout::PROJECT => self.project_view.read(cx).options(cx),
            layout::FIND => usages::usage_view_options(cx),
            layout::PROBLEMS => self.problems_view.read(cx).gear_entries(cx),
            layout::STRUCTURE => self.structure_view.read(cx).gear_entries(cx),
            layout::BOOKMARKS => self.bookmarks_view.read(cx).gear_entries(kind == ToolMenu::Gear, place, cx),
            "Commit" => self.changes_options("CommitView.GearActions", kind, place, cx),
            VCS_TOOL_WINDOW => self.changes_options("LocalChangesView.GearActions", kind, place, cx),
            _ => Vec::new(),
        };
        items.extend(additional);
        // `TW.ViewModeGroup`.
        let mut mode = MenuItem::new("ToolWindowViewMode", "View Mode");
        mode.submenu = Some(window_actions::view_modes(current));
        // `GearActionGroup`: Speed Search after the tool window's own actions. The options of views with a tree of their own
        // already hold it.
        let has_speed_search = items.iter().any(|entry| matches!(entry, MenuEntry::Item(item) if item.text.as_ref() == "Speed Search"));
        // `SpeedSearchAction.update`: not where nothing can be searched, as in the console.
        let has_nothing = tool == VCS_TOOL_WINDOW && self.shown_console().is_some();
        if !has_speed_search && !has_nothing && matches!(items.last(), Some(MenuEntry::Item(_))) {
            items.push(MenuEntry::Separator);
        }
        if self.speed_search_of(tool, cx).is_some() {
            items.push(crate::context_menus::speed_search_entry(true, cx));
        } else if !has_speed_search && !has_nothing {
            items.push(MenuEntry::Item(MenuItem {
                enabled: false,
                unported: true,
                shortcut: ActionShortcuts::text("SpeedSearch", cx),
                ..MenuItem::new("SpeedSearch", "Speed Search")
            }));
        }
        items.push(MenuEntry::Separator);
        items.extend(self.close_all_entry(tool, matches!(kind, ToolMenu::Tab(_)), cx));
        // `ToggleContentUiTypeAction`, for a tool window that has had several tabs.
        if self.header_tabs(tool, cx).0.len() > 1 {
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
        // `MaximizeToolWindowAction.update`.
        let maximized = self.is_maximized(tool);
        let key = if maximized { "action.ResizeToolWindowMaximize.text.alternative" } else { "action.ResizeToolWindowMaximize.text" };
        let text = ActionTexts::message("messages.ActionsBundle", key, &[], cx).unwrap_or_default();
        stretches.push(MenuEntry::Item(MenuItem {
            icon: if maximized { MenuIcon::Checked } else { MenuIcon::None },
            shortcut: ActionShortcuts::text("MaximizeToolWindow", cx),
            ..MenuItem::new("MaximizeToolWindow", text)
        }));
        resize.submenu = Some(stretches);
        items.push(MenuEntry::Item(resize));
        items.push(MenuEntry::Separator);
        items.push(MenuEntry::Item(MenuItem::new("RemoveStripeButton", "Remove from Sidebar")));
        // `createPopupGroup(isGearPopup)`: Hide in the header's and tabs' menus, not the gear's, unless the others have no such
        // entries (`CLEANED_TOOL_WINDOW_CONTEXT_MENUS`).
        if kind != ToolMenu::Gear || tool == layout::TERMINAL {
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

    pub(crate) fn save_when_idle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editors.update(cx, |editors, cx| editors.save_all(crate::editor_area::SaveReason::Idle, window, cx));
    }

    /// The files with unsaved changes in the editors, then those whose staged text is unsaved.
    pub(crate) fn unsaved_files(&self, cx: &App) -> Vec<MachinePathBuf> {
        let editors = self.editors.read(cx);
        editors.unsaved_paths().into_iter().chain(editors.unsaved_staged_paths()).collect()
    }

    /// Runs a gear menu choice in the main window.
    pub(super) fn tool_option_chosen(&mut self, tool: &'static str, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        // The list of tabs shows in the window that has them.
        if self.tab_option_chosen(tool, id, window, cx) {
            return;
        }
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
        if tool == layout::FIND && self.usage_option_chosen(id, cx) || changes::choose_option(id, cx) {
            return;
        }
        if id == "SpeedSearch"
            && let Some(search) = self.speed_search_of(tool, cx)
        {
            search(window, cx);
            return;
        }
        if tool == layout::STRUCTURE && self.structure_view.update(cx, |view, cx| view.perform(id, window, cx)) {
            return;
        }
        if tool == layout::BOOKMARKS && self.bookmarks_view.update(cx, |view, cx| view.perform(id, window, cx)) {
            return;
        }
        if tool == layout::PROBLEMS && self.problems_view.update(cx, |view, cx| view.perform(id, window, cx)) {
            return;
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
        if id == stripes::SHOW_NAMES {
            choose_frame_option(id, cx);
            return;
        }
        if let Some(&(_, side, split)) = window_actions::PLACES.iter().find(|place| place.0 == id) {
            // `hideIfNeededAndShowAfterTask`: one that shows does so in its new place, with its size and the focus.
            let was_visible = self.tool_windows.iter().any(|tw| tw.id == tool && tw.visible);
            let was_active = self.is_active(tool, window, cx);
            self.redock(tool, window, cx);
            self.hide_tool_window(tool, window, cx);
            if let Some(tw) = self.tool_windows.iter_mut().find(|tw| tw.id == tool) {
                tw.anchor = side;
                tw.split = split;
            }
            if was_visible && self.make_visible(tool, window, cx) && was_active {
                self.activate(tool, window, cx);
            }
            cx.notify();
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
        } else if id == "MaximizeToolWindow" {
            self.toggle_maximized(tool, window, cx)
        } else if id.starts_with("ResizeToolWindow") {
            // WindowAction.getPreferredDelta uses a JLabel("W"). hScrollChars and vScrollChars both default to five.
            let theme = cx.theme();
            let delta = if anchor == Anchor::Bottom {
                px(jolt_ui::FontMetrics::new(&theme.ui_font_family, theme.ui_font_size, FontWeight::NORMAL, cx).height as f32)
            } else {
                jolt_ui::text_metrics::java_string_width("W", &jolt_ui::fonts::ui_font(&theme.ui_font_family), theme.ui_font_size, window)
            };
            let grow = match anchor {
                Anchor::Left => id.ends_with("Right"),
                Anchor::Right => id.ends_with("Left"),
                Anchor::Bottom => id.ends_with("Up"),
            };
            let size = self.area_size(anchor, window, cx);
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
            ListStyle { initial: Some(active), min_width: f32::from(bounds.size.width), ..ListStyle::actions() },
            |this, id, window, cx| {
                if let Some(pane) = Pane::ALL.into_iter().find(|p| p.name() == id.as_ref()) {
                    this.show_pane(pane, window, cx);
                }
            },
            window,
            cx,
        );
    }

    fn show_pane(&mut self, pane: crate::project_view::Pane, window: &mut Window, cx: &mut Context<Self>) {
        let tabs = self.editors.read(cx).tab_paths();
        self.project_view.update(cx, |view, cx| view.switch(pane, tabs, cx));
        self.activate(layout::PROJECT, window, cx);
    }

    /// NewElementAction.ProjectViewPopupHandler uses the tree selection as its context.
    fn project_new(&mut self, bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.project_view.read(cx).selected(cx).unwrap_or(&self.root);
        // NewGroup needs the destination only. Avoid querying Git on the UI thread.
        let context = FileContext { is_directory: files::is_folder(path, cx), ..FileContext::of(path) };
        let items = context_menus::new_items(&context, &self.root, cx);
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
                ..jolt_ui::list_popup::ListStyle::actions()
            },
            move |this, id, window, cx| this.perform_on_file(&id, &context, window, cx),
            window,
            cx,
        );
    }

    /// What a file or folder's popup menu goes by.
    fn file_context(&self, path: MachinePathBuf, info: FileInfo, cx: &App) -> FileContext {
        let mut context = FileContext::new(&path, info, self.editors.read(cx).is_annotated(&path, cx));
        if let Some(vcs) = &mut context.vcs {
            vcs.has_log = self.log_view.read(cx).data().read(cx).repository().is_some_and(|log| log.root() == vcs.root);
        }
        context.is_project_root = path == self.root;
        context.exclusion.excluded = self.editors.read(cx).folders().is_excluded(&path);
        context.active_editor = self.editors.read(cx).active_path().map(|path| self.root.join(path));
        context.can_paste = jolt_ui::clipboard::has_files(cx);
        context.bookmark = self.bookmark_state(std::slice::from_ref(&context.path), cx);
        context.layout_actions = self.layout_actions(std::slice::from_ref(&context.path), context.is_directory.into(), cx);
        context
    }

    /// [`Self::file_context`] of a file that is selected with others.
    fn selection_context(&self, path: MachinePathBuf, info: FileInfo, selection: Vec<MachinePathBuf>, cx: &App) -> FileContext {
        let mut context = self.file_context(path, info, cx);
        if selection.len() > 1 && selection.contains(&context.path) {
            context.bookmark = self.bookmark_state(&selection, cx);
            context.layout_actions =
                self.layout_actions(&selection, selection.iter().filter(|path| files::is_folder(path, cx)).count(), cx);
            context.selection = selection;
        }
        context
    }

    /// The Project view's popup menu for a file or folder (`ProjectViewPopupMenu`), its actions run
    /// on that file.
    fn show_file_menu(&mut self, path: MachinePathBuf, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let info = FileInfo::read_in(&self.root, &path, cx);
        let show = move |this: &mut Self, info: FileInfo, window: &mut Window, cx: &mut Context<Self>| {
            this.show_file_menu_with(path, info, position, window, cx);
        };
        jolt_ui::popup_menu::ContextMenu::fill(self, |this| &mut this.context_menu, info, position, show, window, cx);
    }

    fn show_file_menu_with(
        &mut self,
        path: MachinePathBuf,
        info: FileInfo,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let in_view = move |this: &Self, cx: &App| {
            let selection = this.project_view.read(cx).selection(cx);
            this.selection_context(path.clone(), info.clone(), selection, cx)
        };
        let context = in_view(self, cx);
        let entries_for = |this: &Self, context: &FileContext, cx: &App| {
            let mut entries = context_menus::project_view_menu(context, &this.root, cx);
            if !this.project_view.read(cx).opened_among(context.paths()).is_empty() {
                context_menus::add_remove_opened(&mut entries);
            }
            this.present_fetch(&mut entries, cx);
            entries
        };
        let shown = entries_for(self, &context, cx);
        jolt_ui::popup_menu::ContextMenu::show(
            self,
            |this| &mut this.context_menu,
            shown,
            position,
            move |this, id, window, cx| this.perform_on_file(&id, &context, window, cx),
            window,
            cx,
        );
        let entries = move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
            let context = in_view(this, cx);
            entries_for(this, &context, cx)
        };
        jolt_ui::popup_menu::ContextMenu::keep_for_toggles(self, |this| &mut this.context_menu, entries, window, cx);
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
        let path = match <[MachinePathBuf; 1]>::try_from(selection) {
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
                let (view, path, position) = (view.clone(), path.clone(), *position);
                let info = FileInfo::read(&path, None, cx);
                let show = move |this: &mut Self, info: FileInfo, window: &mut Window, cx: &mut Context<Self>| {
                    let context = FileContext::new(&path, info, this.editors.read(cx).is_annotated(&path, cx));
                    let mut entries = context_menus::structure_view_menu(&context, view.read(cx).has_selection(cx), cx);
                    this.present_fetch(&mut entries, cx);
                    let choose = move |this: &mut Self, id: SharedString, window: &mut Window, cx: &mut Context<Self>| {
                        if !view.update(cx, |view, cx| view.perform(&id, window, cx)) {
                            this.perform_on_file(&id, &context, window, cx);
                        }
                    };
                    jolt_ui::popup_menu::ContextMenu::show(this, |this| &mut this.context_menu, entries, position, choose, window, cx);
                };
                jolt_ui::popup_menu::ContextMenu::fill(self, |this| &mut this.context_menu, info, position, show, window, cx);
            }
        }
    }

    /// An editor tab's popup menu (`EditorTabPopupMenu`) for tab `index`.
    fn show_tab_menu(&mut self, index: usize, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let info = self.editors.update(cx, |editors, cx| editors.info_at(index, cx));
        let show = move |this: &mut Self, info: FileInfo, window: &mut Window, cx: &mut Context<Self>| {
            if let Some(context) = this.editors.read(cx).tab_context(index, info, cx) {
                this.show_tab_menu_with(context, position, window, cx);
            }
        };
        jolt_ui::popup_menu::ContextMenu::fill(self, |this| &mut this.context_menu, info, position, show, window, cx);
    }

    fn show_tab_menu_with(
        &mut self,
        context: context_menus::TabContext,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        let Some((index, side)) = area.tab_location(&context.tab) else { return };
        if self.editors.update(cx, |area, cx| area.tab_action(id, index, window, cx)) {
            return;
        }
        // The other close actions run in `EditorArea::tab_action` above.
        self.editors.update(cx, |editors, cx| match id {
            "CloseAllUnmodifiedEditors" => editors.close_unmodified(Some(side), window, cx),
            "ReopenClosedTab" => editors.reopen_closed_in(side, window, cx),
            _ => {}
        });
        match id {
            "RenameFile" => self.show_rename(context.file.path.clone(), window, cx),
            "CopyReferencePopupGroup" | crate::file_path_popup::ACTION => {
                let place = PopupPlace::at(self.editors.read(cx).tab_popup_location(index, position));
                self.show_file_popup(id, &context.file, place, window, cx);
            }
            id if id.starts_with("Close") || id == "ReopenClosedTab" => {}
            _ => self.perform_on_file(id, &context.file, window, cx),
        }
    }

    /// Runs a VCS action that needs no selection, from a menu, a popup or the keyboard; false for
    /// one it doesn't know.
    pub(crate) fn perform_vcs_action(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match id {
            // `ShowProcessWindowAction`.
            "ShowProcessWindow" => self.progress_panel.update(cx, |panel, cx| panel.toggle_popup(window, cx)),
            // `ShowTrustProjectDialogAction`: enabled in a project that isn't trusted.
            "ShowTrustProjectDialog" => {
                self.ask_whether_trusted(false, window, cx);
            }
            "Git.Fetch" => self.fetch(window, cx),
            "Git.Merge.Abort" | "Git.CherryPick.Abort" | "Git.Revert.Abort" | "Git.Rebase.Abort" => self.abort_operation(id, window, cx),
            "Git.Merge.Commit" => self.merge_commit(window, cx),
            "Git.CreateNewBranch" => self.create_new_branch(window, cx),
            "Git.CreateNewWorkingTree" => crate::worktree_operations::new_worktree(self.root.clone(), None, cx),
            "Git.Stash" => self.stash(window, cx),
            "Git.Unstash" => self.unstash(window, cx),
            "Vcs.Push" => self.push(window, cx),
            "Vcs.UpdateProject" => self.update_project(window, cx),
            "Git.Pull" => self.pull(window, cx),
            "Git.Merge" => self.merge(window, cx),
            "Git.Branches" => self.show_branches_popup(window, cx),
            "Git.Rebase" => self.rebase(window, cx),
            "Git.Rebase.Continue" | "Git.Rebase.Skip" => {
                let Some(repository) = crate::git::Repository::discover(&self.root, cx) else { return true };
                let step = if id == "Git.Rebase.Skip" { GitRebaseStep::Skip } else { GitRebaseStep::Continue };
                crate::rebase_process::run(repository, step, window.window_handle(), cx.weak_entity(), cx).detach();
            }
            "GitCheckoutFromInputAction" => self.checkout_revision(window, cx),
            "Git.Tag" => self.tag(window, cx),
            "Git.Reset" => self.reset_head(window, cx),
            "Git.Configure.Remotes" => self.configure_remotes(window, cx),
            // `VcsShowLogAction`: the tool window with the main log.
            "Vcs.Show.Log" => self.show_tool_window(VCS_TOOL_WINDOW, window, cx),
            log_tabs::OPEN_ANOTHER_TAB => self.open_another_log_tab(window, cx),
            log_tabs::SHOW_CONSOLE => self.show_console(window, cx),
            // With the filters of the log that has the focus, which hears of it first ([`LogRequest::OpenInEditor`]).
            crate::log_view::OPEN_IN_EDITOR => self.open_log_in_editor(Default::default(), window, cx),
            // `GotoFileAction`: Search Everywhere on its Files tab; `SearchEverywhereAction` on All.
            "GotoFile" => self.show_search_everywhere("FileSearchEverywhereContributor", window, cx),
            // `GotoClassAction` and `GotoSymbolAction`: on the Classes and Symbols tabs.
            "GotoClass" => self.show_search_everywhere("ClassSearchEverywhereContributor", window, cx),
            "GotoSymbol" => self.show_search_everywhere("SymbolSearchEverywhereContributor", window, cx),
            "SearchEverywhere" => self.show_search_everywhere("AllTab", window, cx),
            "RecentFiles" | "RecentChangedFiles" | "Switcher" => self.show_switcher(id, window, cx),
            "RecentLocations" => self.show_recent_locations(Default::default(), false, window, cx),
            crate::usage_view::history::ACTION => self.show_recent_usages(window, cx),
            "ShowBookmarks" => self.show_line_bookmarks(window, cx),
            "ShowTypeBookmarks" => self.show_sign_bookmarks(window, cx),
            "ShowNavBar" => self.show_nav_bar(window, cx),
            "FocusStatusBar" => self.status_bar.read(cx).focus.clone().update(cx, |focus, cx| focus.focus_first(window, cx)),
            "FocusMainToolbar" => self.toolbar_focus.update(cx, |focus, cx| focus.focus_first(window, cx)),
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
            SAVE_AS_TEMPLATE => {
                let editors = self.editors.read(cx);
                let editor = editors.active_path().and_then(|path| editors.cached_editor(&self.root.join(path)));
                let Some(template) = editor.and_then(|editor| editor.read(cx).template_of_selection()) else { return false };
                let title = ActionTexts::text(SAVE_AS_TEMPLATE, None, cx).unwrap_or_default();
                jolt_settings::save_as_live_template(&self.root, title, template, window, cx);
            }
            crate::unwrap::ACTION => {
                let editors = self.editors.read(cx);
                let editor = editors.active_path().and_then(|path| editors.cached_editor(&self.root.join(path)));
                let Some(editor) = editor else { return false };
                self.editors.update(cx, |editors, cx| crate::unwrap::show(editors, &editor, window, cx));
            }
            "CopyElement" | "Move" => {
                let Some(path) = self.editors.read(cx).active_path().map(|path| self.root.join(path)) else { return false };
                return self.file_operation(id, &[path], window, cx);
            }
            // `TextSearchAction`: on its Text tab.
            "TextSearchAction" => self.show_search_everywhere("TextSearchContributor", window, cx),
            // `GotoActionAction`: Search Everywhere on its Actions tab.
            "GotoAction" => self.show_search_everywhere("ActionSearchEverywhereContributor", window, cx),
            // `ActivateToolWindowAction`: the tool window hidden while active, else shown and
            // activated, its button put on its stripe.
            id if id.starts_with("Activate") && id.ends_with("ToolWindow") => {
                let available = self.tool_windows.iter().position(|tw| window_actions::activate_action(tw.id) == id);
                let Some(index) = available.filter(|index| self.has_window(&self.tool_windows[*index], cx)) else { return false };
                let tw = &mut self.tool_windows[index];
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
            context_menus::CREATE_LOCAL_PATCH => {
                let takes_selected = self.commit_view.focus_handle(cx).contains_focused(window, cx);
                self.create_patch_of_local_changes(takes_selected, window, cx);
            }
            id => return self.perform_window_action(id, window, cx),
        }
        true
    }

    /// `MarkExcludeRootAction`: a line for each selected file in the nearest `.analysisignore`.
    fn mark_excluded(&mut self, path: &MachinePath, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.project_view.read(cx).selection(cx);
        let paths = if selection.iter().any(|selected| selected == path) { selection } else { vec![path.to_owned()] };
        let (paths, default_exclusions) = (crate::workers::folders(&paths), crate::project_files::default_lines());
        let files = crate::workers::ask(&self.root, |project| PlanExclusions { project, paths, default_exclusions }, cx);
        crate::workers::detach(crate::workers::then_in(files, self, window, cx, |this, files, window, cx| {
            for file in files.unwrap_or_default() {
                this.add_exclusions(file, window, cx);
            }
        }));
    }

    fn add_exclusions(&mut self, planned: PlannedExclusions, window: &mut Window, cx: &mut Context<Self>) {
        let file = self.root.machine().path(&planned.file);
        let append = move |text: Option<&str>| {
            let (mut text, mut has_defaults) = (text.map(str::to_owned), false);
            for line in planned.lines {
                let (longer, with_defaults) = analysis_ignore::appended(text.as_deref(), &line, &planned.new_file);
                text = Some(longer);
                has_defaults |= with_defaults;
            }
            (text.unwrap_or_default(), has_defaults)
        };
        let (this, name) = (cx.weak_entity(), file.clone());
        let written = move |_: &mut EditorArea, written: Result<bool, String>, window: &mut Window, cx: &mut Context<EditorArea>| {
            match written {
                Ok(true) => {
                    let text = format!("Copied the default exclusions to {}.", analysis_ignore::FILE_NAME);
                    let kind = jolt_ui::notification_balloon::NotificationType::Information;
                    notify(window, Notification::new("Analysis ignore", "", text, kind), cx);
                }
                Ok(false) => {}
                Err(error) => log::error!("cannot write {}: {error}", name.display()),
            }
            cx.defer(move |cx| _ = this.update(cx, |this, cx| this.exclusions_changed(cx)));
        };
        self.editors.update(cx, |editors, cx| editors.rewrite(&file, append, window, cx, written));
    }

    /// `UnmarkRootAction`: the module's folder is no longer excluded, or the line that excludes the
    /// file is shown, selected, to be edited.
    fn cancel_exclusion(&mut self, context: &FileContext, window: &mut Window, cx: &mut Context<Self>) {
        match &context.exclusion.cancel {
            Some(FileExclusion::Module) => {
                let folder = crate::workers::folder(&context.path);
                let request = |project| IncludeModuleFolder { project, folder };
                let included = crate::workers::change(&self.root, request, &jolt_git::Progress::default(), cx);
                crate::workers::detach(crate::workers::then(included, self, cx, |this, included, cx| {
                    if let Err(error) = included.and_then(|included| included) {
                        log::error!("cannot include a folder: {error}");
                    }
                    this.exclusions_changed(cx);
                }));
            }
            Some(FileExclusion::Line { file, line }) => {
                let file = self.root.machine().path(file);
                self.editors.update(cx, |editors, cx| editors.show_exclusion(&file, line, window, cx));
            }
            Some(FileExclusion::Default(line)) => {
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
        let selection = if context.selection.is_empty() { std::slice::from_ref(&context.path) } else { &context.selection };
        if self.file_operation(id, selection, window, cx) || self.perform_vcs_action(id, window, cx) {
            return;
        }
        if ignoring::is_action(id)
            && let Some(repository) = context.vcs.as_ref().and_then(|vcs| vcs.repository(cx))
            && self.perform_ignoring(id, &repository, selection, window, cx)
        {
            return;
        }
        let place = self.file_popup_place(window, cx);
        if crate::bookmarks::is_action(id) {
            let bookmark = file_actions::bookmark_of(selection);
            self.editors.update(cx, |editors, cx| editors.perform_on_bookmark(id, bookmark, None, place, window, cx));
            return;
        }
        if self.show_file_popup(id, context, place, window, cx) {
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
                if let Some(vcs) = &context.vcs
                    && let Some(repository) = vcs.repository(cx)
                {
                    let paths = if context.is_directory { Vec::new() } else { vec![vcs.relative.clone()] };
                    self.show_rollback(repository, paths, window, cx);
                }
            }
            // `CreateFileAction` and `CreateDirectoryOrPackageAction`: a name, then the new file
            // (opened) or folder, in the selected folder or the selected file's.
            "NewScratchFile" => self.new_scratch_file(Some(context.path.clone()), false, window, cx),
            crate::scratches::CHANGE_LANGUAGE => self.change_language(context.paths().to_vec(), window, cx),
            crate::opened_files::REMOVE => {
                let files = self.project_view.read(cx).opened_among(context.paths());
                self.editors.update(cx, |editors, cx| editors.close_files(&files, window, cx));
                self.project_view.update(cx, |view, cx| view.remove_opened(&files, cx));
            }
            "NewFile" | "NewDir" => {
                let directory = if context.is_directory {
                    context.path.clone()
                } else if crate::scratches::is_place(&self.root) && !context.path.starts_with(&self.root) {
                    // Beside a file opened alone, the new one wouldn't be in the tree.
                    self.root.clone()
                } else {
                    context.path.parent().map(MachinePath::to_path_buf).unwrap_or_default()
                };
                let file = id == "NewFile";
                let check = directory.clone();
                let title = if file { "New File" } else { "New Directory" };
                // `CreateDirectoryOrPackagePopup` checks the name as it is typed.
                let popup = cx.new(|cx| {
                    jolt_ui::input_popup::InputPopup::new(
                        title,
                        !file,
                        move |name, cx| context_menus::check_new_name(name, &check, !file, cx),
                        cx,
                    )
                });
                jolt_ui::popup_menu::ContextMenu::show_input(
                    self,
                    |this| &mut this.context_menu,
                    popup,
                    move |this, name, window, cx| {
                        let path = directory.join(name.as_ref()).normalized();
                        const IDE: &str = "messages.IdeBundle";
                        let message = |key: &str, arguments: &[&str]| {
                            jolt_ui::popup_menu::ActionTexts::message(IDE, key, arguments, cx).unwrap_or_default()
                        };
                        let (command, error_title) = if file {
                            let folder = directory.to_string_lossy();
                            let command = message("progress.creating.file", &[&folder, std::path::MAIN_SEPARATOR_STR, name.as_ref()]);
                            (command, message("title.cannot.create.file", &[]))
                        } else {
                            // CommonBundle `title.error`.
                            (message("command.create.directory", &[]), "Error".into())
                        };
                        let created = path.clone();
                        let done = move |this: &mut Self, result: Result<(), String>, window: &mut Window, cx: &mut Context<Self>| {
                            match result {
                                Ok(()) => {
                                    this.project_view.update(cx, |view, cx| view.select(&created, cx));
                                    if file {
                                        this.editors.update(cx, |editors, cx| editors.open(created, window, cx));
                                    }
                                }
                                // `ElementCreator.handleException`.
                                Err(error) => crate::dialogs::show_error(&error_title, error, &["OK"], window, |_, _| {}, cx),
                            }
                        };
                        let done = crate::editor_area::back_in(window, cx, done);
                        this.editors.update(cx, |editors, cx| editors.create(&command, &path, !file, window, cx, done));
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
            "RevealIn" => context_menus::reveal(&context.path, cx),
            context_menus::OPEN_IN_TERMINAL => self.open_in_terminal(&context.path, window, cx),
            "OpenInAssociatedApplication" => context_menus::open_in_associated_application(&context.path, cx),
            // `CompareWithTheSameVersionAction`: the file against its last committed revision.
            "Compare.SameVersion" => {
                if let Some(vcs) = &context.vcs
                    && let Some(repository) = vcs.repository(cx)
                {
                    let changed = !vcs.statuses.is_empty() || vcs.conflicted;
                    let path = vcs.relative.clone();
                    let request =
                        Box::pin(async move { crate::change_diff::ChangeRequest::same_version(&repository, &path, changed).await });
                    crate::workers::detach(crate::workers::then_in(request, self, window, cx, |this, request, window, cx| {
                        let Some(request) = request else { return };
                        this.editors.update(cx, |editors, cx| editors.show_change_diff(vec![request], 0, DiffSource::Chain, window, cx));
                    }));
                }
            }
            "Annotate" => self.annotate(context.path.clone(), window, cx),
            "Vcs.ShowTabbedFileHistory" => self.show_history(context.paths(), window, cx),
            "Git.Add" => self.add_to_vcs(std::slice::from_ref(&context.path), window, cx),
            _ => log::info!("action {id} is not ported yet"),
        }
        cx.notify();
    }

    /// `DeleteHandler.deletePsiElement`: asks with `SafeDeleteDialog`, then deletes the files and
    /// closes their editors.
    fn confirm_delete(&mut self, mut paths: Vec<MachinePathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        // `PsiTreeUtil.filterAncestors`.
        let folders = paths.clone();
        paths.retain(|path| !folders.iter().any(|folder| folder != path && path.starts_with(folder)));
        let kinds = crate::editor_area::Kinds::read(&self.root, paths.clone(), cx);
        let asked = crate::workers::then_in(kinds, self, window, cx, |this, kinds, window, cx| {
            this.confirm_delete_of(paths, &kinds, window, cx);
        });
        crate::workers::detach(asked);
    }

    fn confirm_delete_of(
        &mut self,
        paths: Vec<MachinePathBuf>,
        kinds: &crate::editor_area::Kinds,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (workbench, handle) = (cx.weak_entity(), window.window_handle());
        let question = crate::dialogs::delete_folders_question(&paths, kinds);
        let files = paths.clone();
        let delete = move |cx: &mut App| {
            cx.update_window(handle, |_, window, cx| {
                workbench.update(cx, |this, cx| this.delete(&paths, None, window, cx)).ok();
            })
            .ok();
        };
        if let Some(question) = question {
            let options = jolt_ui::alert_dialog::AlertOptions {
                title: "Delete".into(),
                message: question.into(),
                options: vec!["Delete".into(), "Cancel".into()],
                default: 0,
                icon: jolt_ui::alert_dialog::AlertIcon::Question,
                do_not_ask: None,
                help: None,
            };
            let answered = move |choice, cx: &mut App| {
                if choice == Some(0) {
                    delete(cx);
                }
            };
            return jolt_ui::alert_dialog::AlertDialog::show(options, window, answered, cx);
        }
        let content = crate::dialogs::SafeDeleteContent::new(&files, kinds);
        let content_size = content.preferred_size(window, cx);
        let content = cx.new(|_| content);
        let options = jolt_ui::dialog::DialogOptions {
            buttons: vec![jolt_ui::dialog::DialogButton::new("Cancel"), jolt_ui::dialog::DialogButton::default("OK")],
            help: Some("refactoring.safeDelete"),
            ..jolt_ui::dialog::DialogOptions::new("Delete", content, content_size)
        };
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |result, cx| {
                if result == jolt_ui::dialog::DialogResult::Button(1) {
                    delete(cx);
                }
            },
            cx,
        );
    }

    /// `DeleteHandler.deleteInCommand`, whose command names the files, or another one's.
    fn delete(&mut self, paths: &[MachinePathBuf], command: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let (kinds, paths) = (crate::editor_area::Kinds::read(&self.root, paths.to_vec(), cx), paths.to_vec());
        let asked = crate::workers::then_in(kinds, self, window, cx, |this, kinds, window, cx| {
            this.delete_as(paths, &kinds, command, window, cx);
        });
        crate::workers::detach(asked);
    }

    fn delete_as(
        &mut self,
        paths: Vec<MachinePathBuf>,
        kinds: &crate::editor_area::Kinds,
        command: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // RefactoringBundle `safe.delete.command` with `RefactoringUIUtil.calculatePsiElementDescriptionList`.
        let describe = |path: &MachinePathBuf| {
            let kind = if kinds.is_folder(path) { "directory" } else { "file" };
            format!("{kind} {}", path.file_name().unwrap_or_default().to_string_lossy())
        };
        let mut described: Vec<_> = Vec::new();
        for text in paths.iter().map(describe) {
            if !described.contains(&text) {
                described.push(text);
            }
        }
        let command = command.unwrap_or_else(|| format!("Deleting {}", described.join(", ")));
        let done = |this: &mut Self, deleted: Result<(), (MachinePathBuf, String)>, window: &mut Window, cx: &mut Context<Self>| {
            this.project_view.update(cx, |view, cx| view.refresh(cx));
            this.commit_view.update(cx, |view, cx| view.refresh(cx));
            if let Err((path, error)) = deleted {
                let reveal = path.as_local().map(|_| context_menus::reveal_text());
                let answered = move |choice, cx: &mut App| {
                    if choice == Some(0) {
                        context_menus::reveal(&path, cx);
                    }
                };
                let buttons: Vec<&str> = reveal.iter().map(String::as_str).chain(["Close"]).collect();
                crate::dialogs::show_error("Error", error, &buttons, window, answered, cx);
            }
        };
        let done = crate::editor_area::back_in(window, cx, done);
        self.editors.update(cx, |editors, cx| editors.delete_files(&command, &paths, window, cx, done));
    }

    /// `RenameElementAction` on a file or folder (`PsiElementRenameHandler`): the Rename dialog, then
    /// the rename. Preview needs the refactoring preview, which Jolt does not have yet.
    fn show_rename(&mut self, path: MachinePathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let scope = self.editors.read(cx).search_everywhere(cx).0.scope_chooser(cx);
        let project = (self.toolbar.project_name.clone(), self.root.clone());
        let on_settings = move |page, cx: &mut App| jolt_settings::open_at(Some(project.clone()), page, cx);
        let content = cx.new(|cx| crate::rename_dialog::RenameDialog::new(&path, scope, on_settings, window, cx));
        let (content_size, least) = (content.read(cx).preferred_size(window, cx), content.read(cx).minimum_size(window, cx));
        let focus = content.read(cx).name_focus(cx);
        let (check, valid, result) = (content.downgrade(), content.downgrade(), content.clone());
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        let options = jolt_ui::dialog::DialogOptions {
            buttons: vec![
                jolt_ui::dialog::DialogButton::new("Cancel"),
                jolt_ui::dialog::DialogButton::new("\u{1B}Preview").enabled_when(|_| false).unported(),
                // `RefactoringDialog.validateButtons`.
                jolt_ui::dialog::DialogButton::default("\u{1B}Refactor")
                    .enabled_when(move |cx| valid.upgrade().is_some_and(|dialog| dialog.read(cx).error(cx).is_none())),
            ],
            button_order: jolt_ui::dialog::ButtonOrder::Reversed,
            // `RenamePsiElementProcessorBase.getHelpID`.
            help: Some(if files::is_folder(&path, cx) { "refactoring.renameDialogs" } else { "refactoring.renameFile" }),
            focus: Some(focus),
            error: Some(std::rc::Rc::new(move |cx| check.upgrade().and_then(|dialog| dialog.read(cx).error(cx)))),
            // `RefactoringDialog.doRefactorAction`: the rename runs while the dialog is open, which
            // closes once it has gone ahead (`setPrepareSuccessfulSwingThreadCallback`).
            before_close: Some(std::rc::Rc::new(move |closed, dialog_window, cx| {
                if closed != jolt_ui::dialog::DialogResult::Button(2) || result.read(cx).is_unchanged(cx) {
                    return true;
                }
                let (old, name) = (result.read(cx).path().to_path_buf(), result.read(cx).new_name(cx));
                let references = result.read(cx).take_references();
                let dialog = dialog_window.window_handle();
                // It is closed once the rename goes ahead.
                let started = cx.update_window(handle, |_, window, cx| {
                    workbench.update(cx, |this, cx| this.rename(old, name, references, dialog, window, cx)).is_ok()
                });
                !started.unwrap_or_default()
            })),
            content_min_size: Some(least),
            ..jolt_ui::dialog::DialogOptions::new("Rename", content, content_size)
        };
        jolt_ui::dialog::DialogWrapper::open(options, window, |_, _| {}, cx);
    }

    /// `RenameProcessor.preprocessUsages` for a file or folder, then the rename, with which the Rename
    /// dialog closes. A file in the way may be overwritten (`CopyFilesOrDirectoriesHandler.checkFileExist`),
    /// the dialog closing after either answer; a folder in the way stops it with the dialog open
    /// (`PsiDirectoryImpl.checkSetName`).
    fn rename(
        &mut self,
        old: MachinePathBuf,
        name: String,
        references: bool,
        dialog: gpui::AnyWindowHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let new = old.with_file_name(&name);
        let kinds = crate::editor_area::Kinds::read(&self.root, vec![old.clone(), new.clone()], cx);
        let asked = crate::workers::then_in(kinds, self, window, cx, move |this, kinds, window, cx| {
            this.rename_as(old, new, &kinds, references, dialog, window, cx);
        });
        crate::workers::detach(asked);
    }

    #[allow(clippy::too_many_arguments)]
    fn rename_as(
        &mut self,
        old: MachinePathBuf,
        new: MachinePathBuf,
        kinds: &crate::editor_area::Kinds,
        references: bool,
        dialog: gpui::AnyWindowHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_folder = kinds.is_folder(&old);
        if !kinds.exists(&new) || kinds.is_same_file(&old, &new) {
            // The dialog may be what asks.
            cx.defer(move |cx| _ = cx.update_window(dialog, |_, window, _| window.remove_window()));
            return self.rename_now(old, new, is_folder, false, references, window, cx);
        }
        if is_folder {
            crate::dialogs::show_refactoring_error(
                "Rename",
                format!("Directory '{}' already exists.", new.display()),
                "refactoring.renameDialogs",
                window,
                cx,
            );
            return;
        }
        let name = new.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let directory = old.parent().unwrap_or(&old).to_owned();
        let (workbench, owner) = (cx.weak_entity(), window.window_handle());
        let answered = move |choice, cx: &mut App| {
            if choice == transfers::SkipOverwrite::Overwrite {
                cx.update_window(owner, |_, window, cx| {
                    workbench.update(cx, |this, cx| this.rename_now(old, new, false, true, references, window, cx)).ok();
                })
                .ok();
            }
            cx.update_window(dialog, |_, window, _| window.remove_window()).ok();
        };
        transfers::SkipOverwrite::ask(&directory, &name, "Rename", false, window, cx, answered);
    }

    /// `RenameProcessor` for a file or folder: renamed on disk, the move recorded in Git
    /// (`GitVFSListener`), and the views following it.
    #[allow(clippy::too_many_arguments)]
    fn rename_now(
        &mut self,
        old: MachinePathBuf,
        new: MachinePathBuf,
        is_folder: bool,
        overwrite: bool,
        references: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let name = |path: &MachinePath| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        // `UsageViewUtil.getType`.
        let kind = if is_folder { "directory" } else { "file" };
        // RefactoringBundle `renaming.0.1.to.2`.
        let command = format!("Renaming {kind} {} to {}", name(&old), name(&new));
        self.relocate_all(vec![transfers::Relocation { old, new, overwrite }], references, command, window, cx, |_, _, _, _| {});
    }

    /// Renames or moves files and folders, and with them what refers to them as the language servers know it
    /// (`LspWillRenameFilesHandler`) if `with_references`, all as one step to undo. `then` gets where they are.
    fn relocate_all(
        &mut self,
        moves: Vec<transfers::Relocation>,
        with_references: bool,
        command: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Vec<MachinePathBuf>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let pairs = |moves: &[transfers::Relocation]| moves.iter().map(|moved| (moved.old.clone(), moved.new.clone())).collect::<Vec<_>>();
        let relocated = pairs(&moves);
        let relocate = move |this: &mut Self, references: Vec<jolt_lsp::FileChange>, window: &mut Window, cx: &mut Context<Self>| {
            let rename = |transfers::Relocation { old, new, overwrite }: &transfers::Relocation| jolt_lsp::FileChange::Rename {
                old: old.clone(),
                new: new.clone(),
                overwrite: *overwrite,
                ignore_if_exists: false,
            };
            let renames: Vec<_> = moves.iter().map(rename).collect();
            let is_inside = moves.iter().all(|moved| moved.old.starts_with(&this.root) && moved.new.starts_with(&this.root));
            let moved = pairs(&moves);
            let made = move |this: &mut Self, made: Result<(), String>, window: &mut Window, cx: &mut Context<Self>| {
                this.project_view.update(cx, |view, cx| if made.is_ok() { view.relocated(&moved, cx) } else { view.refresh(cx) });
                this.commit_view.update(cx, |view, cx| view.refresh(cx));
                if let Err(error) = made {
                    log::error!("cannot move files: {error}");
                    return notify_error(&cx.weak_entity(), "file.operation", "File operation failed", &error, cx);
                }
                then(this, moved.into_iter().map(|(_, new)| new).collect(), window, cx);
            };
            let made = crate::editor_area::back_in(window, cx, made);
            this.editors.update(cx, |editors, cx| {
                if !is_inside {
                    let files = moves.into_iter().map(|moved| (moved.old, moved.new, moved.overwrite)).collect();
                    return editors.relocate_files(files, window, cx, made);
                }
                if references.is_empty() {
                    return editors.make_changes(&command, true, renames, window, cx, made);
                }
                let (alone, name) = (renames.clone(), command.clone());
                let with_references = references.into_iter().chain(renames).collect();
                editors.make_changes(&command, true, with_references, window, cx, move |editors, result, window, cx| match result {
                    // The files are to be renamed all the same.
                    Err(error) => {
                        log::error!("cannot change what refers to renamed files: {error}");
                        editors.make_changes(&name, true, alone, window, cx, made);
                    }
                    Ok(()) => made(editors, result, window, cx),
                });
            });
        };
        let finish = move |this: &mut Self, references: Vec<jolt_lsp::FileChange>, window: &mut Window, cx: &mut Context<Self>| {
            let files = crate::read_only_status::edited_files(&references);
            let relocate = move |this: &mut Self, answer: Result<(), String>, window: &mut Window, cx: &mut Context<Self>| {
                // What refers to them can't be changed then.
                let references = if answer.is_ok() { references } else { Vec::new() };
                relocate(this, references, window, cx);
            };
            ReadonlyStatusHandler::of(&this.editors, cx).ensure_writable(files, this, relocate, window, cx);
        };
        let asked = self.language_servers.update(cx, |servers, cx| {
            let answer = servers.will_rename(&relocated, cx).filter(|_| with_references)?;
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
    pub(crate) fn show_rollback(
        &mut self,
        repository: crate::git::Repository,
        include: Vec<MachinePathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let root = self.root.clone();
        // `RollbackAction`: `FileDocumentManager.saveAllDocuments`.
        self.editors.update(cx, |editors, cx| editors.save_all(crate::editor_area::SaveReason::Asked, window, cx));
        let asked = repository.clone();
        let read =
            Box::pin(async move { (asked.status(false).await.map(|status| status.changes).unwrap_or_default(), asked.head().await) });
        crate::workers::detach(crate::workers::then_in(read, self, window, cx, move |this, (changes, head), window, cx| {
            let content = cx.new(|cx| crate::rollback_dialog::RollbackDialog::new(repository, changes, head, &root, &include, cx));
            this.rollback_dialog(content, window, cx);
        }));
    }

    fn rollback_dialog(&mut self, content: Entity<crate::rollback_dialog::RollbackDialog>, window: &mut Window, cx: &mut Context<Self>) {
        let focus = content.read(cx).tree_focus(cx);
        let enabled = content.downgrade();
        let result_content = content.clone();
        let workbench = cx.weak_entity();
        let options = jolt_ui::dialog::DialogOptions {
            buttons: vec![
                jolt_ui::dialog::DialogButton::new("\u{1B}Close"),
                jolt_ui::dialog::DialogButton::default("Rollback")
                    .enabled_when(move |cx| enabled.upgrade().is_some_and(|content| content.read(cx).has_included())),
            ],
            focus: Some(focus),
            content_min_size: Some(crate::rollback_dialog::RollbackDialog::minimum_size(window, cx)),
            place: Some(jolt_settings::window_state::dialog_place(&self.root, "RollbackChangesDialog", window, cx)),
            ..jolt_ui::dialog::DialogOptions::new("Rollback Changes", content, crate::rollback_dialog::RollbackDialog::preferred_size(cx))
        };
        jolt_ui::dialog::DialogWrapper::open(
            options,
            window,
            move |result, cx| {
                if result != jolt_ui::dialog::DialogResult::Button(1) {
                    return;
                }
                let (repository, changes, delete_added) = result_content.read(cx).chosen();
                workbench.update(cx, |this, cx| this.roll_back(repository, changes, delete_added, cx)).ok();
            },
            cx,
        );
    }

    /// `GitUnstash`: the Unstash Changes dialog (`GitUnstashDialog`); Apply Stash, Pop Stash or
    /// Branch runs `GitStashOperations.unstash`.
    fn unstash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_repository(window, cx, |this, repository, info, window, cx| {
            let of = repository.clone();
            let stashes = Box::pin(async move { of.stash_list().await.unwrap_or_default() });
            crate::workers::detach(crate::workers::then_in(stashes, this, window, cx, |this, stashes, window, cx| {
                this.unstash_dialog(repository, info, stashes, window, cx);
            }));
        });
    }

    fn unstash_dialog(
        &mut self,
        repository: crate::git::Repository,
        info: GitInfo,
        stashes: Vec<jolt_git::StashInfo>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::unstash_dialog::{UnstashDialog, UnstashRequest};
        let content = cx.new(|cx| UnstashDialog::new(&repository, &info, stashes, cx));
        cx.subscribe_in(&content, window, |this, dialog, request: &UnstashRequest, window, cx| {
            let repository = dialog.read(cx).repository().clone();
            let over = dialog.entity_id();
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
                help: None,
            };
            match request {
                // `GitStashOperations.viewStash`: the stash's changes against its first parent.
                UnstashRequest::View(stash) => {
                    let root = repository.root().to_path_buf();
                    let (repository, hash) = (repository.clone(), stash.hash.clone());
                    let changes = Box::pin(async move {
                        let parent = repository.resolve(&format!("{hash}^1")).await;
                        (parent, repository.commit_changes(&hash).await.unwrap_or_default(), hash)
                    });
                    crate::workers::detach(crate::workers::then(changes, this, cx, move |this, (parent, changes, hash), cx| {
                        let request = |change| crate::change_diff::ChangeRequest::committed(&root, change, &hash, parent.as_deref());
                        crate::diff_window::open(changes.iter().map(request).collect(), 0, &this.root, over, cx);
                    }));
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
                                let dropped = cx.background_spawn(async move { (repository.stash_drop(&name).await, name) });
                                cx.spawn(async move |cx| {
                                    if let (Err(error), name) = dropped.await {
                                        log::error!("cannot drop {name}: {error}");
                                    }
                                    cx.update(|cx| refresh(cx));
                                })
                                .detach();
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
                                let cleared = cx.background_spawn(async move { repository.stash_clear().await });
                                cx.spawn(async move |cx| {
                                    if let Err(error) = cleared.await {
                                        log::error!("cannot clear stashes: {error}");
                                    }
                                    cx.update(|cx| refresh(cx));
                                })
                                .detach();
                            }
                        },
                        cx,
                    );
                }
            }
        })
        .detach();
        let focus = content.read(cx).focus(cx);
        let form = content.read(cx).form(window, cx);
        let text = content.downgrade();
        let enabled = content.downgrade();
        let error = content.downgrade();
        let result_content = content.clone();
        let workbench = cx.weak_entity();
        let handle = window.window_handle();
        let options = jolt_ui::dialog::DialogOptions {
            // `DialogWrapper`'s default content pane border, which `GitUnstashDialog` keeps.
            content_border: true,
            content_min_size: Some(form.minimum_size()),
            buttons: vec![
                // `CommonBundle.getCloseButtonText`.
                jolt_ui::dialog::DialogButton::new("\u{1B}Close"),
                jolt_ui::dialog::DialogButton::default("Apply Stash")
                    .label_when(move |cx| text.upgrade().map_or_else(|| "Apply Stash".into(), |content| content.read(cx).ok_text(cx)))
                    .enabled_when(move |cx| enabled.upgrade().is_some_and(|content| content.read(cx).can_apply(cx))),
            ],
            // `getHelpId`: `reference.VersionControl.Git.Unstash`.
            help: Some("reference.VersionControl.Git.Unstash"),
            focus: Some(focus),
            error: Some(std::rc::Rc::new(move |cx| error.upgrade().and_then(|content| content.read(cx).error(cx)))),
            // GitBundle `unstash.title`.
            place: Some(jolt_settings::window_state::dialog_place(&self.root, "git4idea.ui.GitUnstashDialog", window, cx)),
            ..jolt_ui::dialog::DialogOptions::new("Unstash Changes", content, form.preferred_size())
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
                let applied = cx.background_spawn(async move {
                    if branch.is_empty() {
                        return repository.unstash(&stash.stash, pop, reinstate).await;
                    }
                    repository.stash_branch(&branch, &stash.stash).await.map_err(|error| jolt_git::StashPopFailure::Error(error.0))
                });
                cx.spawn(async move |cx| {
                    let result = applied.await;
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
                            Err(jolt_git::StashPopFailure::IndexConflict(message)) => notify_error_with_details(
                                window,
                                "git.unstash.failed",
                                "Unstash failed due to an index conflict",
                                &message,
                                cx,
                            ),
                            // GitBundle `notification.title.unstash.failed`.
                            Err(jolt_git::StashPopFailure::Error(message)) => {
                                notify_error_with_details(window, "git.unstash.failed", "Unstash failed", &message, cx)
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
                })
                .detach();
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

    /// `GitApplyChangesProcess` for the selected commits, one at a time: cherry-picks from the
    /// oldest (`VcsCherryPickManager` reverses the selection), each one's suffix as
    /// `GitCherryPicker.shouldAddSuffix` decides, or reverts from the newest (`GitRevertProcess`);
    /// until one stops on conflicts or fails, then the notification of how it went, with the
    /// commits done before it (`getSuccessfulCommitDetailsIfAny`).
    fn apply_commits(&mut self, mut commits: Vec<jolt_git::Commit>, cherry_pick: bool, cx: &mut Context<Self>) {
        // Git refuses to cherry-pick a merge commit, whose error shows then; `GitRevertAction` doesn't ask it.
        if commits.is_empty() || (!cherry_pick && commits.iter().any(|commit| commit.parents.len() > 1)) {
            return;
        }
        if cherry_pick {
            commits.reverse();
        }
        let Some(repository) = crate::git::Repository::discover(&self.root, cx) else { return };
        let suffix = cx.try_global::<jolt_settings::GitOptions>().is_some_and(|options| options.cherry_pick_suffix);
        // GitBundle `cherry.pick.name` and `revert.operation.name`, capitalized in the titles
        // (`apply.changes.operation.*`).
        let (operation, name) = if cherry_pick { ("cherry-pick", "Cherry-pick") } else { ("revert", "Revert") };
        let id = if cherry_pick { "git.cherry.pick" } else { "git.revert" };
        // `commitDetails`: the short hash and the subject.
        let details = |commit: &jolt_git::Commit| format!("{} {}", crate::change_diff::short_hash(&commit.hash), commit.subject);
        let hashes: Vec<String> = commits.iter().map(|commit| commit.hash.clone()).collect();
        let task = cx.background_spawn(async move {
            if cherry_pick { repository.cherry_pick(&hashes, suffix).await } else { repository.revert_commits(&hashes).await }
        });
        cx.spawn(async move |this, cx| {
            let GitAppliedCommits { applied, failure } = task.await;
            let done: Vec<String> = commits[..applied].iter().map(details).collect();
            let description = commits.get(applied).map(details).unwrap_or_default();
            let earlier = if done.is_empty() {
                String::new()
            } else {
                let noun = if done.len() == 1 { "commit" } else { "commits" };
                format!("\nHowever, {operation} succeeded for the following {noun}:\n{}", done.join("\n"))
            };
            let failure = failure.err().map(|failure| match failure {
                jolt_git::UpdateFailure::Conflicts => (
                    format!("{name} was performed with conflicts"),
                    format!("{description}\nThere are unresolved conflicts in the working tree.{earlier}"),
                ),
                jolt_git::UpdateFailure::LocalChangesOverwritten(blocked) => (
                    format!("{name} failed"),
                    format!("Your local changes would be overwritten by {operation}:\n{}{earlier}", blocked.files.join("\n")),
                ),
                jolt_git::UpdateFailure::UntrackedOverwritten(_) => {
                    (format!("{name} failed"), format!("Untracked working tree files would be overwritten.{earlier}"))
                }
                failure => (format!("{name} failed"), format!("{}{earlier}", failure.presentable())),
            });
            this.update(cx, |this, cx| {
                match failure {
                    Some((title, text)) => notify_error(&cx.weak_entity(), id, &title, &text, cx),
                    None => notify_success(&cx.weak_entity(), id, &format!("{name} successful"), &done.join("\n"), cx),
                }
                this.log_view.update(cx, |log, cx| log.refresh(cx));
                this.commit_view.update(cx, |view, cx| view.refresh(cx));
            })
            .ok();
        })
        .detach();
    }

    /// `CopyReferencePopup`: the list of what to copy for a file, at `position`.
    fn show_copy_reference(&mut self, context: &FileContext, position: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let files = match &context.selection {
            _ if context.tab_name.is_some() => &[],
            files if files.is_empty() => std::slice::from_ref(&context.path),
            files => files,
        };
        context_menus::show_copy_reference(self, |this| &mut this.context_menu, files, self.root.clone(), None, position, window, cx);
    }

    /// Opens `path` in the editor area.
    pub fn open_file(&mut self, path: MachinePathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.editors.update(cx, |editors, cx| editors.open(path, window, cx));
        cx.notify();
    }

    /// The same with the caret at `column` of `line`, both of which start at 0. Without a line it stays where it was.
    pub fn open_file_at(&mut self, path: MachinePathBuf, line: Option<usize>, column: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.open_file(path.clone(), window, cx);
        if let Some(line) = line {
            self.editors.update(cx, |editors, cx| editors.go_to_line(&path, line, column, window, cx));
        }
    }

    fn focus_handle_of(&self, id: &str, cx: &App) -> Option<FocusHandle> {
        if self.off_in_safe_mode(id).is_some() {
            self.focus_handles.get(id).cloned()
        } else if id == layout::PROJECT {
            Some(self.project_view.focus_handle(cx))
        } else if id == "Commit" {
            Some(self.commit_view.focus_handle(cx))
        } else if id == layout::FIND {
            self.usage_views.read(cx).focus_handle(cx)
        } else if id == layout::HIERARCHY {
            self.hierarchy_views.read(cx).focus_handle(cx)
        } else if id == layout::TERMINAL {
            self.terminals.read(cx).focus_handle(cx)
        } else if id == layout::CHANGES {
            self.changes_window.read(cx).focus_handle(cx)
        } else if id == layout::REPOSITORIES {
            self.repository_browsers.read(cx).focus_handle(cx)
        } else if id == layout::PROBLEMS {
            Some(self.problems_view.focus_handle(cx))
        } else if id == layout::STRUCTURE {
            Some(self.structure_view.focus_handle(cx))
        } else if id == layout::BOOKMARKS {
            Some(self.bookmarks_view.focus_handle(cx))
        } else if let Some(history) = self.shown_history(cx).filter(|_| id == VCS_TOOL_WINDOW) {
            Some(history.focus_handle(cx))
        } else if let Some(console) = self.shown_console().filter(|_| id == VCS_TOOL_WINDOW) {
            Some(console.focus_handle(cx))
        } else if id == VCS_TOOL_WINDOW && self.log_view.read(cx).data().read(cx).repository().is_some() {
            // `MainFrame.MyFocusPolicy`: the table comes first.
            Some(self.shown_log().read(cx).table().focus_handle(cx))
        } else {
            self.focus_handles.get(id).cloned()
        }
    }

    /// Whether the tool window `id` holds the focus: it is the active tool window.
    fn is_active(&self, id: &str, window: &Window, cx: &App) -> bool {
        // What was only just shown and got the focus isn't in the decorator yet.
        let handles = self.focus_scopes.get(id).cloned().into_iter().chain(self.focus_handle_of(id, cx));
        handles.into_iter().any(|handle| handle.contains_focused(window, cx))
    }

    fn activate(&self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(handle) = self.focus_handle_of(id, cx) {
            handle.focus(window, cx);
        }
    }

    /// A stripe button click: shows and activates a hidden tool window (hiding the one sharing its
    /// place), activates a visible one, and hides the active one, returning focus to the editor.
    fn stripe_button_clicked(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.tool_windows.iter().find(|tw| tw.id == id).cloned() else { return };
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
        if !target.visible && !target.floating {
            let beside = self.docked_beside(&target);
            self.docked.share_size(id, beside, &mut self.tool_windows, docked_areas::Arrangement::get(cx));
        }
        if self.make_visible(id, window, cx) {
            self.activate(id, window, cx);
        }
        cx.notify();
    }

    /// `ToolWindowManager.showToolWindow`: the tool window shown, hiding the one in its place,
    /// without taking the focus. False when it floats, its window opened instead.
    pub(super) fn make_visible(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(target) = self.tool_windows.iter().find(|tw| tw.id == id).cloned() else { return false };
        if id == "Commit" && !target.visible {
            self.commit_view.update(cx, |view, cx| view.refresh(cx));
        }
        if id == "Version Control" && !target.visible {
            self.log_view.update(cx, |view, cx| view.refresh(cx));
        }
        if id == layout::TERMINAL {
            self.terminals.update(cx, |terminals, cx| terminals.shown(window, cx));
        }
        if target.floating {
            if let Some(tw) = self.tool_windows.iter_mut().find(|tw| tw.id == id) {
                tw.visible = true;
            }
            self.open_floating(id, window, cx);
        } else if !target.visible {
            self.show_docked(id, window, cx);
        }
        cx.notify();
        !target.floating
    }

    /// `ToolWindow.activate`: shows the tool window if hidden and activates it, never hiding it.
    pub(super) fn show_tool_window(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(float) = self.floating.get(id) {
            let _ = float.update(cx, |_, w, _| w.activate_window());
            return;
        }
        // From a window of its own (a floating tool window, an editor tab): it shows in the frame, which comes to the front.
        if window.window_handle() != self.main_window {
            let (main, this) = (self.main_window, cx.entity());
            cx.defer(move |cx| {
                let _ = main.update(cx, |_, window, cx| {
                    window.activate_window();
                    this.update(cx, |this, cx| this.show_tool_window(id, window, cx));
                });
            });
            return;
        }
        if self.tool_windows.iter().any(|tw| tw.id == id && tw.visible) {
            self.activate(id, window, cx);
            cx.notify();
        } else {
            self.stripe_button_clicked(id, window, cx);
        }
    }

    pub(crate) fn show_commit_tool_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        self.remove_docked(id, window);
        if was_active {
            if float.is_some() {
                window.activate_window();
            }
            self.activate_editor(window, cx);
        }
        cx.notify();
    }

    /// The project was trusted, or no longer is (`TrustedProjectsListener`): safe mode ends, and
    /// Git starts or stops (`NewMappings`).
    fn trust_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let trusted = jolt_settings::trusted_projects::is_trusted(&self.root);
        if self.trusted == trusted {
            return;
        }
        let active = self.active_tool_window(window, cx);
        self.trusted = trusted;
        self.close_trust_popup(cx);
        self.refresh_branch(cx);
        self.editors.update(cx, |editors, cx| {
            editors.reload_line_status_bases(cx);
            cx.notify();
        });
        self.project_view.update(cx, |view, cx| view.refresh(cx));
        self.language_servers.update(cx, |servers, cx| servers.sync(cx));
        // What it shows from now on has the focus.
        if let Some(active) = active {
            self.activate(active, window, cx);
        }
        cx.notify();
    }

    fn visible(&self, anchor: Anchor) -> Vec<&ToolWindowInfo> {
        let mut visible: Vec<&ToolWindowInfo> =
            self.tool_windows.iter().filter(|tw| tw.anchor == anchor && tw.visible && !tw.floating).collect();
        visible.sort_by_key(|tw| tw.split);
        visible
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
        let off = self.off_in_safe_mode(id);
        let title = if is_project { SharedString::from(self.project_view.read(cx).pane().name()) } else { tw.title.clone() };
        let title_font = gpui::Font { weight: FontWeight::SEMIBOLD, ..jolt_ui::fonts::ui_font(&theme.ui_font_family) };
        let title_size = tool_window::header_font_size(theme);
        let title_width = jolt_ui::text_metrics::java_string_width(&title, &title_font, title_size, window);
        // `ComboContentLayout`'s label, no wider than the room beside the toolbar: its text is cut to all of that, with the
        // arrow (`myComboIconPoint`) staying after the whole text.
        const ICONS_GAP: Pixels = px(3.);
        const ARROW: i32 = 16;
        let left = label_insets.left;
        // A `JLabel`'s text, as high as the header.
        let metrics = jolt_ui::FontMetrics::new(&theme.ui_font_family, title_size, FontWeight::SEMIBOLD, cx);
        let label_height = f32::from(header_height) as i32;
        let text_top = metrics.top_for_baseline(metrics.label_baseline(0, label_height));
        let line_height = metrics.line_height();
        let label = move |text: SharedString| div().absolute().top(text_top).line_height(line_height).whitespace_nowrap().child(text);
        let title = if is_project {
            div().h_full().w_full().relative().child(jolt_ui::size_aware::with_allocation(move |bounds, window, _| {
                let room = bounds.size.width - left - ICONS_GAP;
                let text = jolt_ui::text_metrics::clip_string(&title, f32::from(room), &title_font, title_size, window);
                let arrow_top = px((label_height / 2 - ARROW / 2 + 1) as f32);
                let arrow = div().absolute().top(arrow_top).left(left + title_width + ICONS_GAP).child(icon(general::CHEVRON_DOWN));
                div().size_full().relative().overflow_hidden().child(label(text.into()).left(left)).child(arrow)
            }))
        } else {
            div().relative().flex_none().w(title_width).h(header_height).child(label(title).left_0())
        };
        // `InternalDecoratorImpl.updateActiveAndHoverState`: the header's toolbar and the tab
        // toolbar show while the tool window is active or under the mouse, and always while it is
        // narrower than 120 pixels, or if a setting says so (`showsHeaderIconsAlways`).
        let popup_showing = self.header_menu_tool == Some(id) && self.context_menu.is_open();
        let icons_visible = active || self.hovered_tool_window == Some(id) || popup_showing || self.shows_header_icons(tw, window, cx);

        // `ToolWindowHeader`, a `BorderLayout`: the toolbar at the east keeps its preferred width
        // against the right edge, overflowing past the left one when the header is narrower; the
        // title and the content tabs take what is left, clipped to it, down to nothing.
        let bottom_line = self.has_header_line(tw, cx);
        // In a floating window the header is the window's title bar row on macOS
        // (`mergeToolWindowHeaderIntoMacTitleBar`): it leaves the window buttons their gap and
        // moves the window, a double click zooming it.
        let in_float = window.window_handle() != self.main_window;
        let merged = in_float && cfg!(target_os = "macos");
        let header = div()
            .id(SharedString::from(format!("drag-header-{id}")))
            // The header drags too (`isHeaderDraggingEnabled`), with the stripe button's image a
            // quarter of its size from the pointer (`startDrag`'s `initialOffset`).
            .when(!in_float && DRAG_BY_HEADER.is_on() && jolt_ui::UiSettings::may_drag(window, cx), |header| {
                let (workbench, drag_icon) = (cx.weak_entity(), stripes::bar_icon(tw.icon, theme));
                let (metrics, button) = self.button_metrics(tw, cx);
                let area = metrics.area(button);
                header.on_drag(docking::ToolDrag(id), move |_, offset, window, cx| {
                    let grab = gpui::point((area.width / 4.).floor(), (area.height / 4.).floor());
                    workbench.update(cx, |this, cx| this.start_stripe_drag(id, metrics.area_origin() + grab, cx)).ok();
                    stripe_drag::StripeDragImage::start(drag_icon.clone(), area, grab, offset, window, cx)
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
                let leading = crate::window_buttons_inset(docking::title_bar_height(theme));
                header.pl((leading - header_x).max(px(0.))).on_mouse_down(MouseButton::Left, |event: &gpui::MouseDownEvent, window, _| {
                    if event.click_count == 2 {
                        window.titlebar_double_click();
                    } else {
                        window.start_window_move();
                    }
                })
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
                            .flex()
                            .items_center()
                            .map(|label| match is_project {
                                true => label.flex_shrink(1.).min_w_0().w(left + title_width + ICONS_GAP + px(ARROW as f32)),
                                false => label.flex_none().pl(left).pr(label_insets.right),
                            })
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(title_size)
                            .text_color(tool_window::header_foreground(theme))
                            .whitespace_nowrap()
                            .child(title)
                            // The Project window's title chooses among several contents, none of which can be closed.
                            .when(!is_project, |label| {
                                label.relative().h_full().child(Releases::closing(
                                    SharedString::from(format!("header-title-clicks-{id}")),
                                    cx.listener(move |this, event, window, cx| {
                                        this.header_close_click(id, window_actions::HeaderPart::Tabs, event, window, cx)
                                    }),
                                ))
                            })
                            .when(layout::hides_title(id), |label| label.hidden())
                            .when(is_project, |d| {
                                jolt_ui::on_press_with_bounds(
                                    d.h_full(),
                                    cx.listener(|this, bounds, window, cx| this.project_panes(*bounds, window, cx)),
                                )
                                .child(
                                    gpui::canvas(
                                        {
                                            let record = self.island_bounds.clone();
                                            move |bounds, _, _| _ = record.borrow_mut().insert(window_actions::PROJECT_VIEWS, bounds)
                                        },
                                        |_, _, _, _| {},
                                    )
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .size_full(),
                                )
                            }),
                    )
                    // The Git tool window's content tabs, then
                    // its tab toolbar (`Vcs.Log.ToolWindow.TabActions`): open another log tab, and the
                    // drop-down of the other tab actions.
                    .when(id == VCS_TOOL_WINDOW && off.is_none(), |header| {
                        header.child(self.render_vcs_tabs(active, cx)).child(
                            div()
                                .flex_none()
                                .when(!icons_visible, |d| d.hidden())
                                .self_start()
                                .mt(((header_height - button_size) / 2.).floor())
                                .flex()
                                .child(
                                    ActionButton::new("vcs-add-tab", general::ADD)
                                        // `OpenAnotherLogTabAction`: the log's VCS by name.
                                        .help(HelpTooltip::new(crate::main_menu::log_message(
                                            "vcs.log.action.open.new.tab.with.log",
                                            &["Git"],
                                            cx,
                                        )))
                                        .on_click(cx.listener(|this, _, window, cx| this.open_another_log_tab(window, cx))),
                                )
                                .child(ActionButton::new("vcs-tabs", general::CHEVRON_DOWN_LARGE).on_click_bounds({
                                    let this = cx.weak_entity();
                                    move |bounds, window, cx| {
                                        this.update(cx, |this, cx| this.show_tab_actions(bounds, window, cx)).ok();
                                    }
                                })),
                        )
                    })
                    .when(id == layout::FIND, |header| header.child(self.content_tabs(layout::FIND, &self.usage_views, active, cx)))
                    .when(id == layout::HIERARCHY, |header| {
                        header.child(self.content_tabs(layout::HIERARCHY, &self.hierarchy_views, active, cx))
                    })
                    .when(id == layout::TERMINAL && off.is_none(), |header| {
                        header.child(self.content_tabs(layout::TERMINAL, &self.terminals, active, cx)).child(
                            div()
                                .flex_none()
                                .when(!icons_visible, |d| d.hidden())
                                .self_start()
                                .mt(((header_height - button_size) / 2.).floor())
                                .child(
                                    ActionButton::new("terminal-new-tab", general::ADD)
                                        .action("Terminal.NewTab", Some(TOOLWINDOW_TITLE))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.terminals.update(cx, |terminals, cx| terminals.new_tab(None, window, cx));
                                        })),
                                ),
                        )
                    })
                    .when(id == layout::CHANGES, |header| {
                        // `IslandsUICustomization.getTabLayoutStart` without the title.
                        const TAB_LAYOUT_START: Pixels = px(4.);
                        header.child(div().flex_none().w(TAB_LAYOUT_START)).child(self.content_tabs(
                            layout::CHANGES,
                            &self.changes_window,
                            active,
                            cx,
                        ))
                    })
                    .when(id == layout::REPOSITORIES, |header| {
                        header.child(self.content_tabs(layout::REPOSITORIES, &self.repository_browsers, active, cx))
                    })
                    .when(id == layout::PROBLEMS && off.is_none(), |header| header.child(self.problems_tabs(active, cx)))
                    // `WestPanel`, as far as the title and the tabs leave it empty.
                    .child(
                        div()
                            .id(SharedString::from(format!("header-rest-{id}")))
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(Releases::closing(
                                SharedString::from(format!("header-rest-clicks-{id}")),
                                cx.listener(move |this, event, window, cx| {
                                    this.header_close_click(id, window_actions::HeaderPart::Rest, event, window, cx)
                                }),
                            ))
                            // `DoubleClickListener`. In the title bar row the window zooms instead.
                            .when(!merged, |rest| {
                                rest.on_click(cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                                    if event.click_count() % 2 == 0 {
                                        this.toggle_maximized(id, window, cx);
                                    }
                                }))
                            }),
                    ),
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
                        d.child(
                            ActionButton::new("project-new", general::ADD)
                                // `NewElementAction.update` in the Project view.
                                .help(
                                    HelpTooltip::new(
                                        ActionTexts::message("messages.ActionsBundle", "action.NewElement.ProjectView.text", &[], cx)
                                            .unwrap_or_default(),
                                    )
                                    .shortcut(ActionShortcuts::text("NewElement", cx)),
                                )
                                .performs("NewElement")
                                .dropdown(true)
                                .on_click_bounds(cx.listener(|this, bounds, window, cx| this.project_new(*bounds, window, cx))),
                        )
                        .child(toolbar_separator(theme))
                        // `ProjectViewImpl.isSelectOpenedFileEnabled`.
                        .when(!self.project_view.read(cx).follows_editor(), |d| {
                            d.child(
                                ActionButton::new("project-locate", general::LOCATE)
                                    .help(select_opened_file_tooltip(cx))
                                    .performs("SelectInProjectView")
                                    .disabled(self.editors.read(cx).active_path().is_none())
                                    .on_click(cx.listener(|this, _, window, cx| this.select_opened_file(window, cx))),
                            )
                        })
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
                                .disabled(!self.project_view.read(cx).can_expand_selected(cx))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.activate(layout::PROJECT, window, cx);
                                    this.project_view.update(cx, |view, cx| view.expand_selected(cx))
                                })),
                        )
                        .child(
                            ActionButton::new("project-collapse", general::COLLAPSE_ALL)
                                .action("CollapseAll", Some(TOOLWINDOW_TITLE))
                                .disabled(self.project_view.read(cx).is_empty(cx))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.activate(layout::PROJECT, window, cx);
                                    this.project_view.update(cx, |view, cx| view.collapse(cx))
                                })),
                        )
                    })
                    .children(self.hidden_tabs_button(id, cx))
                    .when(id == layout::BOOKMARKS, |toolbar| toolbar.children(self.bookmarks_title_actions(cx)))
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
                            // `ActionButton.showActionGroupPopup`: the press on the button closed its own menu.
                            if !this.context_menu.is_recently_closed(id) {
                                this.tool_options(id, ToolMenu::Gear, event.position(), window, cx);
                                this.context_menu.set_button(id);
                            }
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
            )
            // `ToolWindowHeader.paintChildren`: a white wash over all of it in a light theme, active or not in the New UI.
            .when(!theme.is_dark(), |header| {
                header.child(div().absolute().top_0().left_0().size_full().bg(gpui::white().opacity(30. / 255.)))
            });

        let content = if let Some(text) = off {
            self.render_off(id, text, cx)
        } else if is_project {
            self.project_view.clone().into_any_element()
        } else if id == "Commit" {
            self.commit_view.clone().into_any_element()
        } else if id == layout::FIND {
            self.usage_views.clone().into_any_element()
        } else if id == layout::HIERARCHY {
            self.hierarchy_views.clone().into_any_element()
        } else if id == layout::TERMINAL {
            self.terminals.clone().into_any_element()
        } else if id == layout::CHANGES {
            self.changes_window.clone().into_any_element()
        } else if id == layout::REPOSITORIES {
            self.repository_browsers.clone().into_any_element()
        } else if id == layout::PROBLEMS {
            self.problems_view.clone().into_any_element()
        } else if id == layout::STRUCTURE {
            self.structure_view.clone().into_any_element()
        } else if id == layout::BOOKMARKS {
            self.bookmarks_view.clone().into_any_element()
        } else if let Some(history) = self.shown_history(cx).filter(|_| id == VCS_TOOL_WINDOW) {
            history.into_any_element()
        } else if let Some(console) = self.shown_console().filter(|_| id == VCS_TOOL_WINDOW) {
            console.clone().into_any_element()
        } else if id == VCS_TOOL_WINDOW {
            let mut content = div().size_full();
            if let Some(handle) = self.focus_handles.get(id) {
                content = content.track_focus(handle);
            }
            content.child(self.shown_log().clone()).into_any_element()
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

        let decorator = div()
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
            .child(div().flex_1().min_h_0().child(content));
        let decorator = jolt_ui::action_toolbar::in_tool_window(tw.anchor == Anchor::Right, decorator);
        match self.focus_scopes.get(id) {
            Some(scope) => jolt_ui::focus_scope::focus_scope(scope, decorator).into_any_element(),
            None => decorator.into_any_element(),
        }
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
            .opacity(self.frame_opacity(window, cx))
            // `IdeStatusBarImpl`'s `PopupHandler`: `StatusBarWidgetsActionGroup` at `STATUS_BAR_PLACE`.
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &gpui::MouseDownEvent, window, cx| {
                    let editor = this.editors.read(cx).column_mode(cx);
                    let hovered = this.status_bar.read(cx).widget_at(event.position);
                    let entries = frame_options::status_bar_menu(editor, hovered, cx);
                    jolt_ui::popup_menu::ContextMenu::show(
                        this,
                        |this| &mut this.context_menu,
                        entries,
                        event.position,
                        |_, id, _, cx| {
                            choose_frame_option(&id, cx);
                        },
                        window,
                        cx,
                    );
                    let entries = move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                        frame_options::status_bar_menu(this.editors.read(cx).column_mode(cx), hovered, cx)
                    };
                    jolt_ui::popup_menu::ContextMenu::keep_for_toggles(this, |this| &mut this.context_menu, entries, window, cx);
                }),
            )
            .child(status_bar::render(
                self.bottom_nav_bar(cx),
                widgets,
                &self.editors,
                Some(self.progress_panel.clone()),
                &self.status_bar,
                window,
                cx,
            ))
    }
}

/// The main toolbar's popup menu (`CustomizationUtil.installToolbarCustomizationHandler` with
/// `ToolbarPopupActions.MainToolbarNewUI`): Customize Toolbar…, the quick actions to add
/// (`ToolbarAddQuickActionInfo`s: `MainToolbarQuickActions.kt` and Git's `GitQuickActions.kt`, by
/// their groups' order), the project color (`ChangeProjectColorActionGroup`, the current one
/// marked), the project icon and the gradient (`UseProjectColorsCheckboxAction`), which alone works yet.
fn main_toolbar_menu(color_index: usize, cx: &App) -> Vec<jolt_ui::popup_menu::MenuEntry> {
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
    let mode = menu_modes(cx).map(|modes| {
        let text = jolt_ui::popup_menu::ActionTexts::text(MENU_MODES, None, cx).unwrap_or_default();
        MenuEntry::Item(MenuItem { submenu: Some(modes), ..MenuItem::new(MENU_MODES, text) })
    });
    let customize = customizing::CUSTOMIZE_MAIN_TOOLBAR;
    let customize = MenuItem::new(customize, ActionTexts::text(customize, None, cx).unwrap_or_default());
    let quick = [MenuEntry::Item(customize), MenuEntry::Item(quick)];
    let others = [
        MenuEntry::Separator,
        MenuEntry::Item(color),
        unported("WelcomeScreen.ChangeProjectIcon", "Set Custom Project Icon\u{2026}"),
        MenuEntry::Item(MenuItem {
            icon: if frame_options::options(cx).project_colors_in_toolbar { MenuIcon::Checked } else { MenuIcon::Unchecked },
            ..MenuItem::new(
                frame_options::PROJECT_GRADIENT,
                jolt_ui::popup_menu::ActionTexts::text(frame_options::PROJECT_GRADIENT, None, cx).unwrap_or_default(),
            )
        }),
    ];
    quick.into_iter().chain(mode).chain(others).collect()
}

impl Render for Workbench {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The toolbar says where it is, if it shows.
        self.toolbar.branch_place.set(None);
        let waiting = self.render_waiting(cx);
        // `ProblemsView.createListener`: docked at a side, its parts are above each other.
        let at_side = self.tool_windows.iter().any(|tool| tool.id == layout::PROBLEMS && tool.anchor != Anchor::Bottom);
        self.problems_view.update(cx, |view, cx| view.set_vertical(at_side, cx));
        let bookmarks = self.tool_windows.iter().find(|tool| tool.id == layout::BOOKMARKS);
        let (shown, at_side) = bookmarks.map_or((false, true), |tool| (tool.visible, tool.anchor != Anchor::Bottom));
        self.bookmarks_view.update(cx, |view, cx| view.set_docked(shown, at_side, cx));
        self.update_structure_target(window, cx);
        self.update_nav_bar(window, cx);
        self.update_docked_areas(window, cx);
        let has_bottom = !self.visible(Anchor::Bottom).is_empty();
        self.process_balloons.update(cx, |balloons, _| balloons.has_bottom_tool_window = has_bottom);
        self.update_window_state(window, cx);
        self.update_window_buttons(window, cx);
        let project_visible = self.tool_windows.iter().any(|tw| tw.id == layout::PROJECT && tw.visible);
        self.editors.update(cx, |editors, cx| editors.set_project_view_visible(project_visible, cx));
        let active_file = self.editors.read(cx).active_path().map(|path| self.root.join(path));
        let commit_visible = self.tool_windows.iter().any(|tw| tw.id == "Commit" && tw.visible);
        self.commit_view.update(cx, |view, cx| {
            view.set_last_active_file(active_file, cx);
            view.set_showing(commit_visible, cx);
        });
        // `ProjectFrameHelper.updateTitle`: the project's title, then the selected tab's, joined
        // by an en dash (`appendTitlePart`). `EditorsSplitters` updates it as another tab is
        // selected (`currentCompositeFlow`), so a diff preview showing another file keeps it.
        let tab = self.editors.read(cx).active_tab().map(MachinePath::to_path_buf);
        let full_paths = frame_options::options(cx).full_path_in_title;
        let options_changed = self.shows_full_paths != full_paths;
        self.shows_full_paths = full_paths;
        self.toolbar.server = self.server_widget(cx);
        self.toolbar.file = self.editors.read(cx).file_widget(full_paths, cx);
        self.toolbar.gradient = frame_options::options(cx).project_colors_in_toolbar && !self.is_scratch();
        // The Branches popup tells when it has closed.
        let is_open = self.toolbar_popup.as_ref().is_some_and(|popup| popup.is_open());
        self.toolbar.popup = self.toolbar.popup.filter(|widget| is_open || *widget == main_toolbar::ToolbarWidget::Vcs);
        if options_changed || self.frame_title.as_ref().is_none_or(|(shown, _)| *shown != tab) {
            let mut title = self.project_title.clone();
            if let Some(file) = self.editors.read(cx).file_title(full_paths, cx).filter(|file| !file.trim().is_empty()) {
                title = if title.trim().is_empty() { file } else { format!("{title} \u{2013} {file}") };
            }
            if self.frame_title.as_ref().is_none_or(|(_, shown)| *shown != title) {
                window.set_window_title(&title);
            }
            self.frame_title = Some((tab, title));
        }
        // A drag gpui ended without a drop here (`processDragCancel`).
        if !cx.has_active_drag() {
            self.stripe_drag = None;
            self.more_drag = None;
        }
        let blocker = jolt_ui::dialog::input_blocker(window, cx);
        // `createIdeFrame`'s least size, on the screen.
        let least = gpui::size(px(crate::MIN_FRAME_SIZE.0), px(crate::MIN_FRAME_SIZE.1)).map(|side| side / jolt_ui::ide_scale::factor());
        let resize = jolt_ui::window_header::resize_handler(least, window, cx);
        let status_bar = frame_options::shows_status_bar(cx).then(|| self.render_status_bar(window, cx));
        let workbench = cx.weak_entity();
        let on_widget: main_toolbar::WidgetClick = std::rc::Rc::new(move |widget, bounds, window, cx| {
            workbench.update(cx, |this, cx| this.toolbar_widget_clicked(widget, bounds, window, cx)).ok();
        });
        // `MacToolbarFrameHeader.createView`.
        let rows = view_modes::top_rows(window, cx);
        // It is in the first one.
        let menu = rows.first().and_then(|&row| main_toolbar::MenuPlace::new(row, Some(&self.toolbar), window, cx));
        let title = self.frame_title.as_ref().map_or("", |(_, title)| title);
        let shown_rows: Vec<_> = rows
            .iter()
            .enumerate()
            .map(|(index, &row)| {
                let (menu, on_widget) = (menu.as_ref().filter(|_| index == 0), on_widget.clone());
                let shown = match row {
                    TopRow::Toolbar { .. } => {
                        main_toolbar::render(&self.toolbar, row, menu, on_widget, &self.toolbar_focus, window, cx).into_any_element()
                    }
                    TopRow::Title => main_toolbar::render_compact(title, menu, on_widget, window, cx).into_any_element(),
                    TopRow::Menu { .. } | TopRow::MenuBar => main_toolbar::render_menu_row(row, menu, title, window, cx).into_any_element(),
                };
                (row, shown)
            })
            .collect();
        // `isIslandsGradientEnabled`.
        let opacity = self.frame_opacity(window, cx);
        let toolbar_at = rows.iter().position(|row| matches!(row, TopRow::Toolbar { .. }));
        if toolbar_at.is_none() {
            self.toolbar_focus.update(cx, |focus, cx| focus.set_stops(Vec::new(), window, cx));
        }
        let gradient = toolbar_at.filter(|_| cx.theme().is_islands() && self.toolbar.gradient).and_then(|index| {
            let left = main_toolbar::toolbar_left(rows[index], menu.as_ref().filter(|_| index == 0), window, cx);
            main_toolbar::FrameGradient::new(&self.toolbar, left, opacity, cx.theme())
        });
        let color = self.toolbar.gradient.then(|| self.toolbar.color_index());
        let menu_header = menu.as_ref().map(|menu| main_toolbar::menu_header(menu, color, gradient, opacity, window, cx));
        self.menu_bar.update(cx, |menu, _| menu.set_header(menu_header));
        menu::update_floating_menu_bar(&mut self.floating_menu_bar, window, cx);
        let toolbar_row = toolbar_at.map(|index| (rows[index], menu.as_ref().filter(|_| index == 0)));
        let list_buttons = toolbar_row.map(|(row, menu)| main_toolbar::sidebar_part(row, menu, cx));
        let list_frame = SidebarFrame {
            corners: IslandCorners { window: window_theme::background(cx.theme()), gradient },
            opacity,
            has_header: list_buttons.is_some_and(|part| part != project_sidebar::ToolbarPart::None),
            on_widget: on_widget.clone(),
        };
        let toolbar_left = toolbar_row.map_or(0., |(row, menu)| main_toolbar::toolbar_left(row, menu, window, cx));
        self.sidebar.update(cx, |sidebar, _| sidebar.set_frame(list_frame));
        let cx: &Context<Self> = cx;
        let theme = cx.theme();
        let background = window_theme::background(theme);
        let font_family = theme.ui_font_family.clone();
        let font_size = theme.ui_font_size;
        let foreground = window_theme::foreground(theme);

        let corners = IslandCorners { window: background, gradient };
        let left = self.render_docked(Anchor::Left, corners, window, cx);
        let right = self.render_docked(Anchor::Right, corners, window, cx);
        let bottom = self.render_docked(Anchor::Bottom, corners, window, cx);
        // Stretched by its row: a full height plus the island's margins would overflow the row and
        // push the bottom corners under the status bar.
        let record = self.island_bounds.clone();
        let editor = editor_island(
            cx.theme(),
            jolt_ui::current_theme::editor_tabs::background(cx.theme()),
            self.editors.read(cx).fills(),
            corners,
            self.editors.clone(),
        )
        .flex_1()
        .min_w_0()
        .child(
            gpui::canvas(move |bounds, _, _| _ = record.borrow_mut().insert(stripe_drag::EDITOR, bounds), |_, _, _, _| {})
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
        );
        let left_divider = left.is_some().then(|| docked_areas::area_divider(Anchor::Left, cx));
        let right_divider = right.is_some().then(|| docked_areas::area_divider(Anchor::Right, cx));
        let bottom_divider = bottom.is_some().then(|| docked_areas::area_divider(Anchor::Bottom, cx));
        // `ToolWindowPane`'s splitters, one in the other: the areas at the sides are as high as the editors, or in the
        // widescreen layout as the frame, with the bottom one between them.
        let row = || div().flex().flex_1().min_h_0().min_w_0();
        let column = || div().flex().flex_col().flex_1().min_h_0().min_w_0();
        let docked = if docked_areas::Arrangement::get(cx).is_widescreen() {
            let middle = column().child(row().child(editor)).children(bottom_divider).children(bottom);
            row().children(left).children(left_divider).child(middle).children(right_divider).children(right)
        } else {
            let middle = row().children(left).children(left_divider).child(editor).children(right_divider).children(right);
            column().child(middle).children(bottom_divider).children(bottom)
        };
        // The islands keep their gap from an edge without a bar.
        let (left_side, right_side) = self.side_widths(cx);
        self.update_stripe_buttons(cx);
        let left_stripe = self.shows_stripe(Anchor::Left, cx).then(|| self.render_stripe(Anchor::Left, window, cx));
        let right_stripe = self.shows_stripe(Anchor::Right, cx).then(|| self.render_stripe(Anchor::Right, window, cx));
        let bottom_gap = if status_bar.is_some() { px(0.) } else { status_bar_height(cx) };

        div()
            .id("workbench")
            .size_full()
            .flex()
            .flex_col()
            .bg(background)
            // From now on the docked areas keep their sizes.
            .capture_any_mouse_down(cx.listener(|this, _, _, _| this.opening_size = None))
            .capture_key_down(cx.listener(|this, _, _, _| this.opening_size = None))
            // `ToolWindowDragHelper`: a tool window dragged by its stripe button or header, dropped
            // anywhere in the frame, or outside it.
            .on_drag_move(cx.listener(|this, event: &gpui::DragMoveEvent<docking::ToolDrag>, window, cx| {
                let id = event.drag(cx).0;
                this.stripe_drag_moved(id, event.event.position, window, cx)
            }))
            .on_drop(cx.listener(|this, _: &docking::ToolDrag, window, cx| this.stripe_drag_dropped(None, window, cx)))
            .on_drag_move(cx.listener(|this, event: &gpui::DragMoveEvent<stripe_drag::MoreDrag>, window, cx| {
                this.more_button_dragged(event.event.position.x, window, cx)
            }))
            .on_drop(cx.listener(|this, _: &stripe_drag::MoreDrag, _, cx| this.more_button_dropped(cx)))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseUpEvent, window, cx| {
                    this.more_button_dropped(cx);
                    this.stripe_drag_dropped(Some(event.position), window, cx)
                }),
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
                this.tool_window_balloon.update(cx, |balloon, cx| balloon.mouse_down(event, cx));
            }))
            // `ModifierKeyDoubleClickHandler`: double Shift opens Search Everywhere.
            .on_modifiers_changed(cx.listener(|this, event: &gpui::ModifiersChangedEvent, window, cx| {
                jolt_ui::UiSettings::drag_keys_changed(window, cx);
                jolt_ui::mnemonic::keys_changed(window, cx);
                if this.double_shift.modifiers_changed(event.modifiers) && !NO_DOUBLE_MODIFIERS.is_on() {
                    this.announce("SearchEverywhere", cx);
                    this.show_search_everywhere("AllTab", window, cx);
                }
                this.stripe_keys_changed(event.modifiers, this.stripe_press.is_some(), cx);
                menu::keys_changed(&this.menu_bar, this.floating_menu_bar.as_ref(), window, cx);
            }))
            .capture_action(cx.listener(|this, action: &jolt_ui::PerformAction, _, cx| this.announce(&action.id, cx)))
            .capture_any_mouse_down(|_, _, _| jolt_ui::menu_bar::other_pressed())
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                this.double_shift.key_pressed();
                jolt_ui::menu_bar::other_pressed();
                // `dispatchKeyEvent`: a key without modifiers.
                if !event.keystroke.modifiers.modified() && this.stripe_keys.reset() {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if this.key_left_over(&event.keystroke, window, cx)
                    || menu::open_by_letter(&this.menu_bar, this.floating_menu_bar.as_ref(), &event.keystroke, window, cx)
                {
                    cx.stop_propagation();
                }
            }))
            .on_modifiers_changed(crate::diff_viewer::follow_control_key)
            .on_action(cx.listener(|this, action: &crate::annotate::ShowRevisionInLog, window, cx| this.show_in_log(action, window, cx)))
            .on_action(cx.listener(|this, action: &crate::annotate::ShowFileHistory, window, cx| {
                this.show_file_history(&action.path, action.revision.clone(), action.commit.as_deref(), window, cx);
            }))
            .on_action(cx.listener(|this, action: &crate::annotate::AnnotateRevision, window, cx| {
                this.editors.update(cx, |editors, cx| editors.annotate_revision(action.clone(), window, cx));
            }))
            .on_action(cx.listener(|this, action: &crate::annotate::menu::ShowCommittedChange, window, cx| {
                let crate::annotate::menu::ShowCommittedChange { chain, index, start } = action.clone();
                this.editors.update(cx, |editors, cx| editors.show_change_diff_at(chain, index, DiffSource::Chain, start, window, cx));
            }))
            .on_action(cx.listener(|this, action: &jolt_ui::PerformAction, window, cx| {
                if !this.perform_action(action, window, cx) {
                    cx.propagate();
                }
            }))
            .child(self.tool_window_balloon.clone())
            .children(gradient.map(main_toolbar::FrameGradient::render))
            .font_family(font_family)
            .font_features(jolt_ui::fonts::ui_font_features())
            .text_size(font_size)
            .text_color(foreground)
            // `MyActionToolbarImpl.installPopupHandler`: the customization menu on every part of
            // the main toolbar.
            .children(shown_rows.into_iter().map(|(row, shown)| {
                div()
                    .flex_none()
                    .opacity(opacity)
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                            if !matches!(row, TopRow::Toolbar { .. }) {
                                return;
                            }
                            // Over the list of projects and its button.
                            if event.position.x < px(toolbar_left) && project_sidebar::state(cx).is_some() {
                                let chosen = |_: &mut Self, id: SharedString, _: &mut Window, cx: &mut Context<Self>| {
                                    project_sidebar::state_chosen(&id, cx)
                                };
                                let (entries, at) = (project_sidebar::state_menu(cx), event.position);
                                return jolt_ui::popup_menu::ContextMenu::show(
                                    this,
                                    |this| &mut this.context_menu,
                                    entries,
                                    at,
                                    chosen,
                                    window,
                                    cx,
                                );
                            }
                            let color = this.toolbar.color_index();
                            let entries = main_toolbar_menu(color, cx);
                            jolt_ui::popup_menu::ContextMenu::show(
                                this,
                                |this| &mut this.context_menu,
                                entries,
                                event.position,
                                |_, id, window, cx| {
                                    if !customizing::customize(&id, window, cx) {
                                        choose_frame_option(&id, cx);
                                    }
                                },
                                window,
                                cx,
                            );
                            let entries = move |_: &mut Self, _: &mut Window, cx: &mut Context<Self>| main_toolbar_menu(color, cx);
                            jolt_ui::popup_menu::ContextMenu::keep_for_toggles(this, |this| &mut this.context_menu, entries, window, cx);
                        }),
                    )
                    .child(shown)
            }))
            .child(project_sidebar::beside_list(
                self.sidebar.clone(),
                waiting.unwrap_or_else(|| {
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .children(self.top_nav_bar(cx).map(|bar| bar.opacity(opacity)))
                        .child(
                            div()
                                .flex()
                                .flex_1()
                                .min_h_0()
                                .pb(bottom_gap)
                                .when(left_stripe.is_none(), |row| row.pl(left_side - project_sidebar::width(cx)))
                                .when(right_stripe.is_none(), |row| row.pr(right_side))
                                .children(left_stripe)
                                .child(
                                    div()
                                        .relative()
                                        .flex()
                                        .flex_1()
                                        .min_w_0()
                                        .child(docked)
                                        // The balloons, at the bottom right of the tool window pane.
                                        .child(self.notifications.clone()),
                                )
                                .children(right_stripe),
                        )
                        .children(status_bar)
                        .into_any_element()
                }),
                cx,
            ))
            .children(self.render_stripe_drag_overlay(window, cx))
            .child(self.process_balloons.clone())
            .child(self.scale_indicator.clone())
            .children(self.rename_popup_in(window))
            .child(self.got_it_tooltips.clone())
            .children(self.context_menu.render(window))
            .child(self.menu_bar.clone())
            // `installMenuBar`: over the frame's rows.
            .children(self.floating_menu_bar.clone().map(|bar| div().absolute().top_0().left_0().w_full().child(bar)))
            .children(self.modal_progress.clone())
            .children(blocker)
            .map(|frame| jolt_ui::window_header::bordered(frame, window, cx))
            .children(resize)
    }
}

/// Where a popup under a toolbar button shows, on the screen (`AbstractPopup.defaultPointUnderneathOf`: 2 to the right of its
/// bottom left; buttons don't align their popups by content).
pub(crate) fn under_button(bounds: gpui::Bounds<Pixels>, window: &Window) -> gpui::Point<Pixels> {
    const DEFAULT_OFFSET_X: f32 = 2.;
    window.bounds().origin + gpui::point(bounds.left() + px(DEFAULT_OFFSET_X), bounds.bottom())
}

/// `SettingsEntryPointAction`: its update actions, the settings entry point's group, then the main toolbar's customization.
/// `enabled` tells whether an action can be chosen, none for one that isn't ported.
pub(crate) fn settings_entries(enabled: impl Fn(&str) -> Option<bool>, cx: &App) -> Vec<jolt_ui::popup_menu::MenuEntry> {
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
            "RunAnything" => item.shortcut = Some(if cfg!(target_os = "macos") { "\u{2303}\u{2303}" } else { "Ctrl Ctrl" }.into()),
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
    let mut customize = ActionGroups::entries("CustomizeMainToolbarGroup", cx);
    for entry in &mut customize {
        if let MenuEntry::Item(item) = entry
            && customizing::is_customizing(&item.id)
        {
            (item.enabled, item.unported) = (true, false);
        }
    }
    entries.push(MenuEntry::Item(MenuItem {
        submenu: Some(customize),
        ..MenuItem::new("CustomizeMainToolbarGroup", "Customize Main Toolbar")
    }));
    // `SmartUpdateAction` hides itself without an update to make, and Backup and Sync needs a
    // JetBrains account service, which Jolt leaves out.
    entries
        .retain(|entry| !matches!(entry, MenuEntry::Item(item) if matches!(item.id.as_ref(), "smart.update" | "SettingsSyncStatusAction")));
    for entry in &mut entries {
        if let MenuEntry::Item(item) = entry {
            item.set_enabled(enabled(&item.id).unwrap_or(false));
            // The rest (Plugins, Run Anything and the others) aren't ported.
            item.unported = item.id != "ShowSettings" && quick_switch::is_enabled(&item.id, cx).is_none();
        }
    }
    entries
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

/// The Settings page of notifications (`NotificationsConfigurable`).
/// The project property with the tool windows' places and the window's.
const LAYOUT: &str = "layout";

/// The layout of the project's window. A worktree that is opened for the first time has that of the repository's own folder.
pub(crate) fn kept_layout(root: &MachinePath) -> Option<serde_json::Value> {
    jolt_settings::ProjectProperties::get_own(root, LAYOUT).or_else(|| jolt_settings::ProjectProperties::get(root, LAYOUT))
}

const NOTIFICATIONS_PAGE: &str = "reference.settings.ide.settings.notifications";
/// The project property listing the notifications not to show in the project again
/// (`DoNotAskProjectManager`).
const DO_NOT_ASK_PROPERTY: &str = "notifications.doNotAsk";

fn project_do_not_ask(root: &MachinePath) -> Vec<String> {
    jolt_settings::ProjectProperties::get(root, DO_NOT_ASK_PROPERTY)
        .and_then(|value| value.as_array().map(|ids| ids.iter().filter_map(|id| id.as_str().map(str::to_owned)).collect()))
        .unwrap_or_default()
}

/// The stripe buttons' bounds in the window, by tool window.
type StripeBounds = std::rc::Rc<std::cell::RefCell<HashMap<&'static str, gpui::Bounds<Pixels>>>>;

/// A tool window's button for what is told in the window: its stripe, and whether it has one at all.
struct StripeButton {
    anchor: Anchor,
    on_stripe: bool,
}

/// Each tool window's button.
type StripeButtons = std::rc::Rc<std::cell::RefCell<HashMap<&'static str, StripeButton>>>;

/// Whether the Git window's console has anything, for those that can't ask the workbench as it is at work itself.
type ConsoleHasLines = std::rc::Rc<std::cell::Cell<bool>>;

/// What a project shows notifications in.
#[derive(Clone)]
pub(crate) struct ProjectNotifications {
    workbench: gpui::WeakEntity<Workbench>,
    balloons: gpui::WeakEntity<NotificationBalloons>,
    root: MachinePathBuf,
    tool_window_balloon: gpui::WeakEntity<ToolWindowBalloon>,
    stripe_bounds: StripeBounds,
    stripe_buttons: StripeButtons,
    console_has_lines: ConsoleHasLines,
}

/// The notifications of each open project, by its workbench.
#[derive(Default)]
struct OpenNotifications(HashMap<gpui::EntityId, ProjectNotifications>);

impl gpui::Global for OpenNotifications {}

/// Whom a notification is for: a project, by its workbench or its folder, or the one that a window shows. What is told after a
/// wait names its project, as the window may show another one by then.
pub(crate) trait NotificationTarget {
    fn notifications(&self, cx: &App) -> Option<ProjectNotifications>;
}

impl NotificationTarget for gpui::WeakEntity<Workbench> {
    fn notifications(&self, cx: &App) -> Option<ProjectNotifications> {
        cx.try_global::<OpenNotifications>()?.0.get(&self.entity_id()).cloned()
    }
}

impl NotificationTarget for MachinePath {
    fn notifications(&self, cx: &App) -> Option<ProjectNotifications> {
        cx.try_global::<OpenNotifications>()?.0.values().find(|project| project.root == self).cloned()
    }
}

impl NotificationTarget for Window {
    fn notifications(&self, cx: &App) -> Option<ProjectNotifications> {
        crate::front_workbench(self, cx)?.downgrade().notifications(cx)
    }
}

/// `Notification.notify(project)`: shows the notification in the window's balloons, unless the
/// user chose not to see it again (`Notification.canShowFor`).
/// `GitUpdateExecutionProcess.launchUpdate`: the update in the background, its notifications, and
/// the summary of what it brought (`VcsUpdateTask.handleResult`).
pub(crate) fn run_update(
    repository: crate::git::Repository,
    method: crate::update_process::UpdateMethod,
    workbench: gpui::WeakEntity<Workbench>,
    cx: &mut App,
) {
    run_update_from(repository, method, None, workbench, cx);
}

/// The update from `upstream` rather than the branch's own, as a pull with `--rebase` asks.
fn run_update_from(
    repository: crate::git::Repository,
    method: crate::update_process::UpdateMethod,
    upstream: Option<GitRemoteBranch>,
    workbench: gpui::WeakEntity<Workbench>,
    cx: &mut App,
) {
    let tags = jolt_git::FetchTagsMode::from_index(crate::update_process::git_options(cx).fetch_tags);
    let check_tracked = upstream.is_none();
    let paths = received_commits::wanted_paths(&workbench, cx);
    let saved_as = crate::update_process::saved_as("Update");
    let task = cx.background_spawn(async move {
        let outcome = crate::update_process::update_from(&repository, method, tags, check_tracked, upstream, saved_as).await;
        let received = match &outcome.range {
            Some((start, end)) => Received::between(&repository, start, end, paths.as_deref()).await,
            None => None,
        };
        (outcome, received)
    });
    cx.spawn(async move |cx| {
        let (outcome, received) = task.await;
        cx.update(|cx| {
            let result = outcome.result;
            for notice in outcome.notifications {
                notice.show(&workbench, cx);
            }
            received_commits::tell_updated(result, received, &workbench, cx);
            workbench.update(cx, |this, cx| this.refresh_vcs(cx)).ok();
        });
    })
    .detach();
}

/// `GitPull.perform`: with `--rebase` the update rebasing onto the chosen branch; else `git pull`
/// (`GitMergeAction.perform`), reported as the update reports what it brought, or what stopped it
/// (`handleResult`).
pub(crate) fn run_pull(
    repository: crate::git::Repository,
    request: crate::pull_dialog::PullRequest,
    workbench: gpui::WeakEntity<Workbench>,
    cx: &mut App,
) {
    use crate::pull_dialog::PullOption;
    let upstream = format!("{}/{}", request.remote, request.branch);
    if request.options.contains(&PullOption::Rebase) {
        let method = crate::update_process::UpdateMethod::Rebase;
        run_update_from(repository, method, Some(GitRemoteBranch { remote: request.remote.clone(), branch: upstream }), workbench, cx);
        return;
    }
    // `getOverwrittenByMergeMessage`: what the save policy would do with the changes.
    let save = if crate::update_process::git_options(cx).save_with_stash { "stash" } else { "shelve" };
    let paths = received_commits::wanted_paths(&workbench, cx);
    let options = request.options.iter().filter_map(|option| option.in_merge()).collect();
    let merged = GitMerged::Pull(GitRemoteBranch { remote: request.remote.clone(), branch: upstream });
    let commit_after_merge = !request.options.contains(&PullOption::NoCommit);
    let task = cx.background_spawn(async move { merge_with_received(&repository, merged, options, paths).await });
    cx.spawn(async move |cx| {
        let (result, received) = task.await;
        cx.update(|cx| report_merge(result, received, commit_after_merge, "Pull", save, workbench, cx));
    })
    .detach();
}

/// Merges, and finds what came with it.
async fn merge_with_received(
    repository: &crate::git::Repository,
    merged: GitMerged,
    options: Vec<GitMergeOption>,
    paths: Option<Vec<String>>,
) -> (Result<(), jolt_git::UpdateFailure>, Option<Received>) {
    let GitMerge { failure, range } = repository.merge(merged, options).await;
    let received = match range {
        Some(GitRange { start, end }) => Received::between(repository, &start, &end, paths.as_deref()).await,
        None => None,
    };
    (failure, received)
}

/// `GitMergeAction.handleResult` for Pull and Merge (`operation`): what the merge brought, or what
/// stopped it, and the views refreshed.
fn report_merge(
    result: Result<(), jolt_git::UpdateFailure>,
    received: Option<Received>,
    commit_after_merge: bool,
    operation: &'static str,
    save: &'static str,
    workbench: gpui::WeakEntity<Workbench>,
    cx: &mut App,
) {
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
                notify(&workbench, notification, cx);
            }
            if commit_after_merge {
                received_commits::tell_merged(received, &workbench, cx);
            }
        }
        // `LocalChangesWouldBeOverwrittenHelper.showErrorNotification`.
        Err(UpdateFailure::LocalChangesOverwritten(_)) => notify(
            &workbench,
            important(
                failed_id,
                format!("Git {operation} Failed"),
                format!("Your local changes will be overwritten by merge.\nCommit, {save}, or revert them to proceed."),
            ),
            cx,
        ),
        Err(UpdateFailure::UntrackedOverwritten(_)) => notify(
            &workbench,
            important(
                "untracked.files.overwritten",
                format!("Untracked Files Prevent {operation}"),
                format!("Move or commit them before {}", operation.to_lowercase()),
            ),
            cx,
        ),
        // `merge.action.operation.failed`.
        Err(failure @ (UpdateFailure::Error(_) | UpdateFailure::InUse { .. } | UpdateFailure::Unmerged)) => {
            let content = match &failure {
                UpdateFailure::Unmerged => "There are pending unresolved conflicts.".to_owned(),
                _ => escape_html(&failure.presentable()),
            };
            notify(&workbench, important(failed_id, format!("Git {operation} failed"), content), cx)
        }
    }
    workbench.update(cx, |this, cx| this.refresh_vcs(cx)).ok();
}

/// `GitMerge`: `git merge` with the dialog's options, the commit message after `-m`, and the
/// branch, reported as a pull is.
fn run_merge(
    repository: crate::git::Repository,
    request: crate::merge_dialog::MergeRequest,
    workbench: gpui::WeakEntity<Workbench>,
    cx: &mut App,
) {
    use crate::merge_dialog::MergeOption;
    let save = if crate::update_process::git_options(cx).save_with_stash { "stash" } else { "shelve" };
    let paths = received_commits::wanted_paths(&workbench, cx);
    let options = request.options.iter().filter_map(|option| option.in_merge(&request.message)).collect();
    let commit_after_merge = !request.options.contains(&MergeOption::NoCommit);
    let merged = GitMerged::Revision(request.branch);
    let task = cx.background_spawn(async move { merge_with_received(&repository, merged, options, paths).await });
    cx.spawn(async move |cx| {
        let (result, received) = task.await;
        cx.update(|cx| report_merge(result, received, commit_after_merge, "Merge", save, workbench, cx));
    })
    .detach();
}

/// `GitUpdateOptionsDialog.ResetToRemoteBranchAction`: with the current branch's upstream, asks
/// before resetting the branch to it, then updates by resetting.
fn reset_to_remote(
    repository: crate::git::Repository,
    handle: gpui::AnyWindowHandle,
    workbench: gpui::WeakEntity<Workbench>,
    cx: &mut App,
) {
    cx.spawn(async move |cx| {
        let info = repository.info().await;
        cx.update(|cx| ask_reset_to_remote(repository, info, handle, workbench, cx));
    })
    .detach();
}

fn ask_reset_to_remote(
    repository: crate::git::Repository,
    info: GitInfo,
    handle: gpui::AnyWindowHandle,
    workbench: gpui::WeakEntity<Workbench>,
    cx: &mut App,
) {
    let Some(branch) = info.head.branch else {
        notify_error(
            &workbench,
            "git.update.detached.head.error",
            "Cannot Update: No Current Branch",
            "You are in the 'detached HEAD' state, which means that you're not on any branch",
            cx,
        );
        return;
    };
    let is_current = |r: &&jolt_git::Ref| r.kind == jolt_git::RefKind::LocalBranch && r.name == branch;
    let upstream = info.refs.iter().find(is_current).and_then(|r| r.upstream.clone()).map(|(_, upstream)| upstream);
    let Some(upstream) = upstream else {
        notify_error(&workbench, "git.update.no.tracked.branch.error", "Cannot update", &format!("{branch} has no tracked branch"), cx);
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
        help: None,
    };
    cx.update_window(handle, |_, window, cx| {
        jolt_ui::alert_dialog::AlertDialog::show(
            alert,
            window,
            move |choice, cx| {
                if choice == Some(0) {
                    run_update(repository, crate::update_process::UpdateMethod::Reset, workbench, cx);
                }
            },
            cx,
        );
    })
    .ok();
}

pub(crate) fn notify(target: &(impl NotificationTarget + ?Sized), notification: Notification, cx: &mut App) {
    let Some(target) = target.notifications(cx) else { return };
    if !can_show(&notification, &target.root, cx) {
        return;
    }
    target.balloons.update(cx, |balloons, cx| balloons.notify(notification, cx)).ok();
}

/// Hides the project's notifications with this id.
pub(crate) fn hide_notifications(target: &(impl NotificationTarget + ?Sized), display_id: &str, cx: &mut App) {
    if let Some(target) = target.notifications(cx) {
        target.balloons.update(cx, |balloons, cx| balloons.expire_id(display_id, |_| true, cx)).ok();
    }
}

/// Hides those of them that told of a problem.
pub(crate) fn hide_problem_notifications(target: &(impl NotificationTarget + ?Sized), display_id: &str, cx: &mut App) {
    if let Some(target) = target.notifications(cx) {
        let is_problem = |notification: &Notification| notification.kind != NotificationType::Information;
        target.balloons.update(cx, |balloons, cx| balloons.expire_id(display_id, is_problem, cx)).ok();
    }
}

/// Hides this notification (`Notification.expire`).
pub(crate) fn expire_notification(target: &(impl NotificationTarget + ?Sized), handle: &NotificationHandle, cx: &mut App) {
    if let Some(target) = target.notifications(cx) {
        target.balloons.update(cx, |balloons, cx| balloons.expire(handle, cx)).ok();
    }
}

/// `Notification.canShowFor`: unless the user chose not to see it again, here or anywhere.
fn can_show(notification: &Notification, root: &MachinePath, cx: &App) -> bool {
    let id = notification.do_not_ask_id();
    !jolt_settings::DoNotAsk::contains(&id, cx) && !project_do_not_ask(root).iter().any(|ignored| *ignored == *id)
}

/// The tool window that `VcsNotifier.toolWindowNotification`'s group ("Vcs Messages") shows in.
const VCS_TOOL_WINDOW: &str = "Version Control";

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
pub(crate) fn notify_error(target: &(impl NotificationTarget + ?Sized), display_id: &str, title: &str, message: &str, cx: &mut App) {
    notify(target, error_notification(display_id, title, message), cx);
}

/// [`notify_error`] with "Show details in console" (`showDetailsAction`).
pub(crate) fn notify_error_with_details(
    target: &(impl NotificationTarget + ?Sized),
    display_id: &str,
    title: &str,
    message: &str,
    cx: &mut App,
) {
    let mut notification = error_notification(display_id, title, message);
    offer_details(target, &mut notification, cx);
    notify(target, notification, cx);
}

fn error_notification(display_id: &str, title: &str, message: &str) -> Notification {
    let mut notification = Notification::new(
        "Vcs Important Notifications",
        title.to_owned(),
        jolt_ui::notification_balloon::escape_html(message),
        jolt_ui::notification_balloon::NotificationType::Error,
    );
    notification.display_id = Some(display_id.to_owned().into());
    notification.sticky = true;
    notification
}

/// `ShowNotificationCommitResultHandler.reportResult`: in the important group's balloon, how many
/// files the commit took and its message, or that it failed and why. A commit that was made has a hash.
pub(crate) fn notify_commit_result(
    target: &(impl NotificationTarget + ?Sized),
    files: usize,
    message: &str,
    result: Result<Option<String>, String>,
    cx: &mut App,
) {
    let vcs = |key: &str, args: &[&str]| {
        jolt_ui::popup_menu::ActionTexts::message("messages.VcsBundle", key, args, cx).map(|text| text.to_string()).unwrap_or_default()
    };
    let commit = result.as_ref().ok().cloned().flatten();
    let has_failed = result.is_err();
    let (title, content, kind, display_id) = match result {
        Ok(_) => (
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
    if let (Some(commit), Some(project)) = (commit, target.notifications(cx)) {
        commit_editing::offer_reword(&mut notification, commit, project.workbench, cx);
    }
    if has_failed {
        offer_details(target, &mut notification, cx);
    }
    notify(target, notification, cx);
}

/// `VcsNotifier.notifySuccess`: a message in the Version Control tool window's balloon ("Vcs
/// Messages", `TOOL_WINDOW`): the title and the content on lines of their own
/// (`NotificationsManagerImpl`), pointing at the tool window's stripe button; in a balloon of its
/// own when the tool window has no button.
pub(crate) fn notify_success(target: &(impl NotificationTarget + ?Sized), display_id: &str, title: &str, message: &str, cx: &mut App) {
    notify_success_with_links(target, display_id, title, message, Vec::new(), cx);
}

/// [`notify_success`] with the notification's actions as links under the message
/// (`NotificationsManagerImpl`'s `TOOL_WINDOW` balloon).
pub(crate) fn notify_success_with_links(
    target: &(impl NotificationTarget + ?Sized),
    display_id: &str,
    title: &str,
    message: &str,
    links: Vec<jolt_ui::tool_window_balloon::BalloonLink>,
    cx: &mut App,
) {
    let kind = jolt_ui::notification_balloon::NotificationType::Information;
    notify_in_tool_window(target, kind, display_id, title, message, links, cx);
}

/// A message of a kind of its own in the Version Control tool window's balloon.
fn notify_in_tool_window(
    target: &(impl NotificationTarget + ?Sized),
    kind: jolt_ui::notification_balloon::NotificationType,
    display_id: &str,
    title: &str,
    message: &str,
    links: Vec<jolt_ui::tool_window_balloon::BalloonLink>,
    cx: &mut App,
) {
    use jolt_ui::notification_balloon::NotificationType;
    use jolt_ui::tool_window_balloon::MessageType;
    // A blank message takes the title (`VcsNotifier.createNotification`).
    let (title, message) = if message.trim().is_empty() { ("", title) } else { (title, message) };
    let mut notification = Notification::new("Vcs Messages", title.to_owned(), message.to_owned(), kind);
    notification.display_id = Some(display_id.to_owned().into());
    let Some(target) = target.notifications(cx) else { return };
    if !can_show(&notification, &target.root, cx) {
        return;
    }
    // `canShowNotification`: only a tool window with a stripe button.
    if !target.stripe_buttons.borrow().get(VCS_TOOL_WINDOW).is_some_and(|button| button.on_stripe) {
        target.balloons.update(cx, |balloons, cx| balloons.notify(notification, cx)).ok();
        return;
    }
    let text = if title.is_empty() { message.to_owned() } else { format!("{title}\n{message}") };
    let kind = match kind {
        NotificationType::Error => MessageType::Error,
        NotificationType::Warning => MessageType::Warning,
        _ => MessageType::Info,
    };
    let place = stripes::balloon_target(VCS_TOOL_WINDOW, &target.stripe_bounds, &target.stripe_buttons);
    target.tool_window_balloon.update(cx, |balloon, cx| balloon.show(None, text.into(), kind, links, place, cx)).ok();
}

/// Saves the files of all projects. `then` hears whether all is saved.
pub fn save_all(cx: &mut App, then: impl FnOnce(bool, &mut App) + 'static) {
    // The last one to answer goes on.
    use std::cell::Cell;
    use std::rc::Rc;
    let (is_saved, then) = (Rc::new(Cell::new(true)), Rc::new(Cell::new(Some(then))));
    let waiting = Rc::new(Cell::new(1));
    let answered: Rc<dyn Fn(bool, &mut App)> = {
        let waiting = waiting.clone();
        Rc::new(move |saved, cx| {
            is_saved.set(is_saved.get() && saved);
            waiting.set(waiting.get() - 1);
            if waiting.get() == 0
                && let Some(then) = then.take()
            {
                let is_saved = is_saved.get();
                cx.defer(move |cx| then(is_saved, cx));
            }
        })
    };
    let asked = crate::open_projects::update_projects(cx, |this, window, cx| {
        waiting.set(waiting.get() + 1);
        let answered = answered.clone();
        let saved = move |_: &mut EditorArea, saved: bool, _: &mut Window, cx: &mut Context<EditorArea>| answered(saved, cx);
        this.editors.update(cx, |editors, cx| editors.save_all_then(crate::editor_area::SaveReason::Asked, window, cx, saved));
    });
    // A project whose window can't be reached isn't saved.
    answered(asked.iter().all(Option::is_some), cx);
}

impl Workbench {
    fn save_workspace(&self, cx: &mut App) {
        self.editors.read(cx).persist(cx);
        self.commit_view.update(cx, |view, cx| view.store_message(cx));
        crate::find_files::save(&self.root, cx);
        // On the screen, whatever the UI's scale is when it comes back.
        let b = area_to_screen(self.frame.get_bounds());
        let bounds = [b.origin.x, b.origin.y, b.size.width, b.size.height].map(|side| f32::from(side).round());
        let mut layout = self.window_layout().to_json();
        layout["frame"] = serde_json::json!(bounds);
        layout["full_screen"] = serde_json::json!(matches!(self.frame, gpui::WindowBounds::Fullscreen(_)));
        layout["maximized"] = serde_json::json!(matches!(self.frame, gpui::WindowBounds::Maximized(_)));
        // `ToolWindowManagerState.LAYOUT_TO_RESTORE`.
        if let Some(restore) = &self.layout_to_restore {
            layout["restore"] = restore.to_json();
        }
        jolt_settings::ProjectProperties::set_own(&self.root, LAYOUT, layout);
    }
    fn restore_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editors.update(cx, |ed, cx| {
            ed.restore(window, cx);
            ed.open_readme_once(window, cx);
        });
        let Some(data) = kept_layout(&self.root) else {
            // A project opened for the first time gets the active one of the named layouts.
            let layouts = jolt_settings::window_layouts::get(cx);
            return self.start_with_layout(window_layout::WindowLayout::named(layouts.active_layout()), window, cx);
        };
        let layout = window_layout::WindowLayout::from_json(&data, self.window_layout());
        self.layout_to_restore = data.get("restore").map(|restore| window_layout::WindowLayout::from_json(restore, self.window_layout()));
        self.start_with_layout(layout, window, cx);
        for tool in self.tool_windows.iter_mut().filter(|tool| layout::needs_tab(tool.id)) {
            tool.on_stripe = false;
        }
        // Saved before floating was kept per tool window: the floating ones, then shown.
        if let Some(floats) = data["floating"].as_array() {
            for t in self.tool_windows.iter_mut().filter(|t| floats.iter().any(|name| name == t.id)) {
                t.floating = true;
                t.visible = true;
            }
        }
        for id in self.tool_windows.iter().filter(|t| t.floating && t.visible).map(|t| t.id).collect::<Vec<_>>() {
            cx.defer_in(window, move |this, window, cx| this.open_floating(id, window, cx));
        }
    }
}

/// `ActionPlaces.TOOLWINDOW_TITLE`, where a tool window header's toolbar presents its actions.
const TOOLWINDOW_TITLE: &str = "ToolwindowTitle";

/// Select File in Project View, which is Select Opened File in the Project view.
pub(crate) const SELECT_IN_PROJECT_VIEW: &str = "SelectInProjectView";
pub(crate) const SAVE_AS_TEMPLATE: &str = "SaveAsTemplate";

/// Select Opened File's text (`SelectFileActionServiceImpl.update`): without a shortcut of its
/// own, it names Select In's and the Project view's place among Select In's targets, the first.
pub(crate) fn select_opened_file_text(cx: &App) -> String {
    // In the Project view the action presents itself as `SelectOpenedFileInProjectView`
    // (`ActionsBundle.actionText`).
    let id = "SelectOpenedFileInProjectView";
    let mut text = ActionTexts::message("messages.ActionsBundle", &format!("action.{id}.text"), &[], cx).unwrap_or_default().to_string();
    if ActionShortcuts::text(id, cx).is_none()
        && let Some(select_in) = ActionShortcuts::text("SelectIn", cx)
    {
        text = format!("{text} ({select_in}, 1)");
    }
    text
}

/// Its tooltip; the button's shortcut is the registered action's.
fn select_opened_file_tooltip(cx: &App) -> HelpTooltip {
    HelpTooltip::new(select_opened_file_text(cx)).shortcut(ActionShortcuts::text(SELECT_IN_PROJECT_VIEW, cx))
}
