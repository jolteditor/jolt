//! The IDE frame: the window of an open project.

mod action_list;
mod actions_on_save;
mod affected_files;
mod amend_commit;
mod annotate;
mod app_update;
mod autosave;
mod background_processes;
mod bar_focus;
mod bookmarks;
mod branch_actions;
mod branch_widget;
mod branches_popup;
mod cannot_undo_dialog;
mod change_diff;
mod change_patches;
mod change_preview;
mod changes_comparator;
mod changes_tree;
mod changes_ui;
mod changes_window;
mod clipboard_diff;
mod clone_dialog;
mod cloning;
mod closing;
mod code_lens;
mod command_actions;
mod commit_changes_browser;
mod commit_details;
mod commit_details_list;
mod commit_files;
mod commit_input_border;
mod commit_links;
mod commit_message;
mod commit_signatures;
mod commit_table;
mod commit_view;
mod compared_changes;
mod connect_dialog;
mod connection_popup;
mod console_view;
mod content_chooser;
mod contents;
mod context_menus;
mod create_patch;
mod date_filter_dialog;
mod diagnostics;
mod dialogs;
mod diff_places;
mod diff_viewer;
mod diff_window;
mod document_links;
mod documentation_popup;
mod edit_source;
mod editor_actions;
mod editor_area;
mod editor_config;
mod encodings;
mod external_files;
mod file_documentation;
mod file_history;
mod file_history_view;
mod file_path_popup;
mod file_statuses;
mod file_structure_popup;
mod file_type;
mod file_watcher;
mod files;
mod filter_popups;
mod find_files;
mod folding;
mod frame_bounds;
mod full_commit_details;
mod git;
mod git_operations;
mod git_options;
mod go_to_ref;
mod goto_line_dialog;
mod groups;
mod hierarchy_view;
mod inlay_hints;
mod intention_preview;
mod interactive_rebase;
mod island;
mod labeled_message;
mod language_servers;
mod language_service_widget;
mod layout_code;
mod line_status_popup;
mod loading_changes;
mod log_changes;
mod log_data;
mod log_filters;
mod log_layout;
mod log_refs;
mod log_view;
pub mod main_menu;
mod main_toolbar;
mod merge_dialog;
mod merged_worktrees;
mod message_history;
mod multiline_popup;
mod nav_bar;
mod navigation;
mod new_branch_dialog;
mod new_commit_message_dialog;
mod new_worktree_dialog;
mod no_project;
mod open_folder_dialog;
mod open_projects;
mod opened_files;
mod partial_changes;
mod picked_commits;
mod pinned;
mod place_history;
mod presentation_assistant;
mod problem_files;
mod problems_view;
mod process_popup;
mod progress_panel;
mod project_branches;
mod project_files;
mod project_sidebar;
mod project_view;
mod project_widget;
mod projects_window;
mod pull_dialog;
mod push_dialog;
mod push_divergence;
mod push_operation;
mod push_targets;
mod quick_definition;
mod read_only_status;
mod rebase_dialog;
mod rebase_help_popup;
mod rebase_process;
mod rebase_todo;
mod recent_locations;
mod ref_dialog;
mod refactor_this;
mod refactoring;
mod remotes_dialog;
mod rename_dialog;
mod repository_browser;
mod repository_colors;
mod reset_dialog;
mod reset_to_commit_dialog;
mod revision_tooltips;
mod rollback_dialog;
mod scratches;
mod search_everywhere;
mod select_files_dialog;
mod semantic_colors;
mod smart_operation;
mod specific_files_dialog;
mod stage_tree;
mod stash_dialog;
mod status_bar;
mod structure;
mod structure_chooser;
mod structure_view;
mod surround_with;
mod switcher;
mod tab_navigation;
mod table_properties;
mod tag_dialog;
mod target_chooser;
mod target_popup;
pub mod terminal;
#[cfg(test)]
mod test_support;
mod tool_window;
mod transfer_dialogs;
mod trusted_projects;

mod unstash_dialog;
mod unwrap;
mod update_info_filter;
mod update_process;
mod update_project;
mod usage_preview;
mod usage_view;
mod workbench;
mod workers;
mod worktree_operations;

use anyhow::Context as _;
use gpui::{App, AppContext as _, Bounds, Task, TitlebarOptions, WindowBounds, WindowHandle, WindowOptions, point, px, size};
use jolt_util::machine_path::{Machine, MachinePathBuf};

pub use app_update::AppUpdate;
pub use bookmarks::BookmarkType;
pub use commit_view::VcsSettings;
pub use editor_area::breadcrumbs::place_breadcrumbs;
pub use external_files::{ExternalPath, Origin, open_external, show_error, show_last_project};
pub use jolt_worker::use_test_trash;
pub use main_toolbar::contents::update as update_main_toolbar;
pub use open_projects::{OpenProject, OpenProjects, open_project_folders, projects_to_reopen};
pub(crate) use open_projects::{WorktreesChanged, front_workbench, project_window, project_windows};
pub use project_sidebar::{SidebarState, set_state as set_sidebar_state, state as sidebar_state, width as sidebar_width};
pub(crate) use projects_window::close_projects;
pub use projects_window::{
    LastOpen, ProjectsWindow, Showing, clone_repository, describe_empty, describe_project_view, describe_sidebar, last_open,
    restore_projects,
};
pub use projects_window::{focus_project_list, new_group as new_project_group, quit};
pub use workbench::app_updates::{check_for_updates, check_for_updates_over, tell_update_failed, updates_itself};
pub use workbench::customizing::code_toolbar_name;
pub use workbench::{Workbench, choose_frame_option, frame_option, save_all};

/// The key contexts of components with a speed search, which keep plain typing keys for it.
pub const SPEED_SEARCH_KEY_CONTEXTS: [&str; 1] = [filter_popups::FILTER_POPUP_KEY_CONTEXT];

/// The keymap actions components register on themselves, by the key context they are bound in
/// while the component has the focus.
pub fn component_keymap_actions() -> Vec<(&'static str, Vec<&'static str>)> {
    vec![
        (jolt_ui::list_selection::SCROLLING_KEY_CONTEXT, jolt_ui::list_selection::ACTIONS.iter().map(|(id, _)| *id).collect()),
        ("ChangesTree > Tree", changes_tree::ACTIONS_BELOW_THE_TREE.to_vec()),
        (editor_area::image_viewer::KEY_CONTEXT, editor_area::image_viewer::ACTIONS.to_vec()),
        (terminal::KEY_CONTEXT, terminal::ACTIONS.to_vec()),
        (jolt_ui::tree::KEY_CONTEXT, jolt_ui::tree::ACTIONS.to_vec()),
        (jolt_ui::tree::ERROR_STRIPES_KEY_CONTEXT, jolt_ui::tree::ERROR_ACTIONS.to_vec()),
        (jolt_ui::jb_list::KEY_CONTEXT, jolt_ui::jb_list::ACTIONS.iter().map(|(id, _)| *id).collect()),
        (jolt_ui::table::KEY_CONTEXT, jolt_ui::table::ACTIONS.iter().map(|(id, _)| *id).collect()),
        (jolt_ui::filter_component::KEY_CONTEXT, jolt_ui::filter_component::ACTIONS.to_vec()),
        (jolt_editor::SEARCH_BAR_KEY_CONTEXT, jolt_editor::SEARCH_BAR_ACTIONS.to_vec()),
        (jolt_editor::SEARCH_BAR_FIELD_KEY_CONTEXT, jolt_editor::SEARCH_BAR_ACTIONS.to_vec()),
        // Bound at the tree itself: gpui takes a shortcut without a context, as the menus' are, for the innermost one's.
        ("ChangesTree > Tree", changes_tree::ACTIONS.to_vec()),
        ("DiffPanel > Editor", clipboard_diff::ACTIONS.to_vec()),
        (commit_table::TABLE_KEY_CONTEXT, commit_table::TABLE_ACTIONS.to_vec()),
        (go_to_ref::KEY_CONTEXT, vec![go_to_ref::GO_TO_REF]),
        (log_view::BRANCHES_SHORTCUTS_CONTEXT, vec![log_view::FIND]),
        (filter_popups::FILTER_POPUP_KEY_CONTEXT, filter_popups::FILTER_POPUP_ACTIONS.to_vec()),
        (jolt_settings::PATTERNS_LIST_KEY_CONTEXT, jolt_settings::PATTERNS_LIST_ACTIONS.to_vec()),
    ]
}

/// Registers key bindings. Call once at startup.
pub fn init(cx: &mut App) {
    // The worker is told what is trusted when it starts.
    jolt_settings::trusted_projects::init(cx);
    workers::start(cx);
    cx.set_global(jolt_ui::path_completion::FileTypes { icon: file_type::file_icon_for, is_ignored: jolt_worker::is_ignored });
    annotate::follow_log_options(cx);
    update_info_filter::init(cx);
    presentation_assistant::init(cx);
    let follow_mark_height =
        |cx: &mut App| jolt_ui::error_stripe::set_mark_min_height(jolt_editor::CodeEditingSettings::get(cx).mark_height, cx);
    follow_mark_height(cx);
    cx.observe_global::<jolt_editor::CodeEditingSettings>(follow_mark_height).detach();
    // `TooltipActionProvider.SHOW_FIXES_KEY`.
    const SHOW_FIXES_KEY: &str = "tooltips.show.actions.in.key";
    cx.set_global(jolt_editor::ShowQuickFixes {
        shown: jolt_settings::AppProperties::get(SHOW_FIXES_KEY).and_then(|value| value.as_bool()).unwrap_or(true),
        save: |shown| jolt_settings::AppProperties::set(SHOW_FIXES_KEY, shown.into()),
    });
    // `EditorSettingsExternalizable.SHOW_INSPECTION_WIDGET` and `DaemonCodeAnalyzerSettings`.
    const COMPACT_KEY: &str = "inspection.widget.compact";
    const ERRORS_FIRST_KEY: &str = "next.error.action.goes.to.errors.first";
    let flag = |key, default| jolt_settings::AppProperties::get(key).and_then(|value| value.as_bool()).unwrap_or(default);
    cx.set_global(jolt_editor::InspectionWidget {
        compact: flag(COMPACT_KEY, false),
        errors_first: flag(ERRORS_FIRST_KEY, true),
        save: |setting| {
            jolt_settings::AppProperties::set(COMPACT_KEY, setting.compact.into());
            jolt_settings::AppProperties::set(ERRORS_FIRST_KEY, setting.errors_first.into());
        },
    });
    editor_config::install();
    encodings::install(cx);
    external_files::init(cx);
    actions_on_save::init(cx);
    jolt_ui::tree::bind_keys(cx);
    jolt_ui::list_selection::bind_keys(cx);
    jolt_ui::jb_list::bind_keys(cx);
    jolt_ui::filter_component::bind_keys(cx);
    jolt_ui::speed_search::bind_keys(commit_table::TABLE_KEY_CONTEXT, cx);
    jolt_ui::speed_search::bind_keys(switcher::KEY_CONTEXT, cx);
    jolt_ui::speed_search::bind_keys(recent_locations::KEY_CONTEXT, cx);
    jolt_ui::speed_search::bind_keys(project_sidebar::KEY_CONTEXT, cx);
    jolt_ui::table::bind_keys(cx);
    jolt_ui::text_field::bind_keys(cx);
    find_files::load_settings(cx);
    autosave::init(cx);
    cx.set_global(jolt_settings::ProjectFrame(open_projects::project_frame));
}

/// `OpenFileAction` on macOS: the native chooser of a folder, whose project then opens (or
/// comes to the front where it is open already).
pub fn open_project_with_chooser(cx: &mut App) {
    let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: None,
        // `getPathToSelect`.
        directory: std::env::home_dir(),
    });
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(paths))) = paths.await
            && let Some(path) = paths.into_iter().next()
        {
            cx.update(|cx| open_or_activate(path.into(), cx));
        }
    })
    .detach();
}

/// Brings the project at `root` to the front, after opening it if it isn't open (`ProjectUtil.openOrImport`,
/// `focusProjectWindow`).
pub fn open_or_activate(root: MachinePathBuf, cx: &mut App) {
    if !projects_window::activate(&root, cx) {
        open_project(root, Showing::Active, |_, _, _| {}, cx);
    }
}

/// `ReopenProjectAction`: opens a recent project, or says over `frame` that its folder is gone and offers to forget it.
pub(crate) fn reopen_project(path: MachinePathBuf, frame: gpui::AnyWindowHandle, cx: &mut App) {
    cx.defer(move |cx| {
        if files::exists(&path, cx) {
            return open_or_activate(path, cx);
        }
        let message = |key: &str, args: &[&str], cx: &App| {
            jolt_ui::popup_menu::ActionTexts::message("messages.IdeBundle", key, args, cx).unwrap_or_default()
        };
        let options = jolt_ui::alert_dialog::AlertOptions {
            title: message("dialog.title.reopen.project", &[], cx),
            message: message("message.the.path.0.does.not.exist.maybe.on.remote", &[&path.display().to_string()], cx),
            options: vec!["OK".into(), message("button.remove.from.list", &[], cx)],
            default: 0,
            icon: jolt_ui::alert_dialog::AlertIcon::Error,
            do_not_ask: None,
            help: None,
        };
        let removed = path.clone();
        let shown = frame.update(cx, |_, window, cx| {
            let chosen = move |choice, cx: &mut App| {
                if choice == Some(1) {
                    if OpenProjects::is_waiting(&removed, cx) {
                        close_projects(vec![removed.clone()], cx);
                    }
                    forget_project(&removed, cx);
                    projects_window::give_up_place(removed, cx);
                }
            };
            jolt_ui::alert_dialog::AlertDialog::show(options, window, chosen, cx)
        });
        if let Err(error) = shown {
            log::error!("cannot tell that {} is gone: {error}", path.display());
        }
    });
}

/// Takes the project at `path` off the recent ones.
pub(crate) fn forget_project(path: &jolt_util::machine_path::MachinePath, cx: &mut App) {
    jolt_settings::recent_projects::remove(path);
    main_menu::refresh_recent_projects(cx);
    // The list of projects counts it.
    cx.default_global::<OpenProjects>();
}

/// The distance from one of macOS's window buttons to the next in a title bar of the app's own, in the system's units
/// (see `traffic_light_position`).
pub const WINDOW_BUTTON_SPACING: f32 = 20.;

/// Where the window buttons go in a title bar row of `height`: the first one's center is as far from the row's left as from
/// its top and bottom. They are the system's, which places them in its own units. The runtime IntelliJ runs on places them
/// (`WindowDecorations.CustomTitleBar`).
pub(crate) fn traffic_light_position(height: gpui::Pixels) -> gpui::Point<gpui::Pixels> {
    /// How large macOS draws them.
    const BUTTON: gpui::Pixels = px(14.);
    let inset = (height * jolt_ui::ide_scale::factor() - BUTTON) / 2.;
    point(inset, inset)
}

/// Puts the window's buttons in the middle of a header `height` high. Only macOS has them there.
pub(crate) fn place_window_buttons(window: &gpui::Window, height: gpui::Pixels) {
    #[cfg(target_os = "macos")]
    window.set_traffic_light_position(traffic_light_position(height));
    #[cfg(not(target_os = "macos"))]
    let _ = (window, height);
}

/// The width such a row keeps for them (`CustomTitleBar.getLeftInset`, which `macTitleBarGeometry` takes): as much after the
/// last one as before the first.
pub(crate) fn window_buttons_inset(height: gpui::Pixels) -> gpui::Pixels {
    (height + px(2. * WINDOW_BUTTON_SPACING / jolt_ui::ide_scale::factor())).ceil()
}

/// The projects on their way to a window: asked about, or their window opening. Each keeps what is here until then. The window
/// without a project counts too.
#[derive(Default)]
struct Opening(Vec<std::rc::Weak<()>>);

impl gpui::Global for Opening {}

impl Opening {
    /// Something is about to open, until what this returns is dropped.
    fn one(cx: &mut App) -> std::rc::Rc<()> {
        let on_its_way = std::rc::Rc::new(());
        let opening = &mut cx.default_global::<Self>().0;
        opening.retain(|project| project.strong_count() > 0);
        opening.push(std::rc::Rc::downgrade(&on_its_way));
        on_its_way
    }
}

/// Quits after the last window was closed. Its views are still there.
pub fn quit_without_window(cx: &App) {
    workers::prepare_to_leave(cx);
    cx.quit();
}

/// Whether a project is about to open: the app doesn't quit without a window then.
pub fn is_opening(cx: &App) -> bool {
    cx.try_global::<Opening>().is_some_and(|opening| opening.0.iter().any(|project| project.strong_count() > 0))
}

/// Opens the project at `root` (`ProjectManagerImpl.openProjectAsync`) and gives it to `opened`. It goes into the window with the
/// other projects, where IntelliJ has a window for each. IntelliJ first asks whether the user trusts it (`checkTrustedState`); here it
/// opens in safe mode, and the user is asked in its window.
pub fn open_project(
    root: MachinePathBuf,
    showing: Showing,
    opened: impl FnOnce(&mut Workbench, &mut gpui::Window, &mut gpui::Context<Workbench>) + 'static,
    cx: &mut App,
) {
    let on_its_way = Opening::one(cx);
    jolt_settings::trusted_projects::opened(&root, cx);
    let placed = place(root.clone(), showing, cx);
    cx.spawn(async move |cx| {
        let result =
            placed.await.and_then(|(window, workbench)| window.update(cx, |this, window, cx| this.run(&workbench, window, cx, opened)));
        drop(on_its_way);
        cx.update(|cx| {
            OpenProjects::ask_about_worktree(root, cx);
            if let Err(error) = result {
                log::error!("cannot open the project: {error:#}");
                show_window(false, cx);
            }
        });
    })
    .detach();
}

/// Opens the window without a project, unless there is a window, or one is about to open.
pub fn show_window(focus: bool, cx: &mut App) {
    if ProjectsWindow::find(cx).is_some() || is_opening(cx) {
        return;
    }
    let on_its_way = Opening::one(cx);
    let window = open_window(None, focus, cx);
    cx.spawn(async move |cx| {
        let opened = window.await;
        drop(on_its_way);
        if let Err(error) = opened {
            log::error!("cannot open a window: {error:#}");
            cx.update(|cx| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            });
        }
    })
    .detach();
}

/// Whose turn it is to look for the window with projects: one that opens it has the others wait for it.
#[derive(Default)]
struct Turn(std::rc::Rc<futures::lock::Mutex<()>>);

impl gpui::Global for Turn {}

/// Opens the project at `root` in the window with projects, or in a new one if there is none yet.
fn place(
    root: MachinePathBuf,
    showing: Showing,
    cx: &mut App,
) -> Task<anyhow::Result<(WindowHandle<ProjectsWindow>, gpui::Entity<Workbench>)>> {
    let turn = cx.default_global::<Turn>().0.clone();
    cx.spawn(async move |cx| {
        let _turn = turn.lock().await;
        if let Some(window) = cx.update(|cx| ProjectsWindow::find(cx)) {
            let workbench = window.update(cx, |this, window, cx| {
                if showing == Showing::Active {
                    window.activate_window();
                }
                this.open(root, showing, window, cx)
            })?;
            return Ok((window, workbench));
        }
        let window = cx.update(|cx| open_window(Some(root), showing == Showing::Active, cx)).await?;
        let workbench = window.read_with(cx, |this, _| this.front())?;
        Ok((window, workbench.context("the window has no project")?))
    })
}

/// `createIdeFrame`: a frame's least width, and its least height, that of its title bar on macOS.
pub(crate) const MIN_FRAME_SIZE: (f32, f32) = (340., 28.);

/// The window for projects, with the one at `root` if there is one to show.
fn open_window(root: Option<MachinePathBuf>, focus: bool, cx: &mut App) -> Task<anyhow::Result<WindowHandle<ProjectsWindow>>> {
    let title = match &root {
        Some(root) => root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
        None => jolt_settings::product_name().to_owned(),
    };
    let layout = root.as_ref().and_then(|root| workbench::kept_layout(root));
    let toolbar_height = workbench::header_height(cx);
    // Wayland has no first among its screens.
    let screen = cx.primary_display().or_else(|| cx.displays().into_iter().next()).map(|display| display.visible_bounds());
    let mut bounds = frame_bounds::first(screen.unwrap_or_else(|| Bounds::new(Default::default(), size(px(1440.), px(1080.)))));
    if let Some(layout) = &layout
        && let Ok(frame) = serde_json::from_value::<[f32; 4]>(layout["frame"].clone())
    {
        let [x, y, w, h] = frame.map(|side| px(side / jolt_ui::ide_scale::factor()));
        let screens = cx.displays().into_iter().chain(cx.primary_display()).map(|display| (display.bounds(), display.visible_bounds()));
        bounds = frame_bounds::fit_to_screen(Bounds::new(point(x, y), size(w, h)), screens).unwrap_or(bounds);
    }
    log::debug!("opening frame {bounds:?}");
    // `FrameInfo.fullScreen` and `extendedState`.
    let was = |state| layout.as_ref().is_some_and(|layout| layout[state] == true);
    let window_bounds = match () {
        () if was("full_screen") => WindowBounds::Fullscreen(bounds),
        () if was("maximized") => WindowBounds::Maximized(bounds),
        () => WindowBounds::Windowed(bounds),
    };
    let options = WindowOptions {
        focus,
        window_bounds: Some(window_bounds),
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            appears_transparent: true,
            traffic_light_position: Some(traffic_light_position(toolbar_height)),
        }),
        app_owns_titlebar_drag: true,
        window_decorations: jolt_ui::window_header::frame_decorations(cx),
        // On the screen, whatever the UI's scale.
        window_min_size: Some(size(px(MIN_FRAME_SIZE.0), px(MIN_FRAME_SIZE.1)).map(|side| side / jolt_ui::ide_scale::factor())),
        ..Default::default()
    };
    cx.open_window(options, |window, cx| {
        jolt_ui::owned_window::decorate_window_header(window, cx);
        cx.new(|cx| ProjectsWindow::new(root, window, cx))
    })
}

/// The Git log table's selection, for the debug port: the selected rows, the anchor, the lead,
/// the rows in view and the view's offset, as the reference's `tablesel` reports a table's.
pub fn log_selection(window: &gpui::Window, cx: &App) -> Option<String> {
    let workbench = front_workbench(window, cx)?;
    Some(workbench.read(cx).shown_commit_table(cx).read(cx).describe_selection(cx))
}

/// The files with unsaved changes in a window's workbench, and those whose staged text is unsaved, for development tools; none
/// when the window holds no workbench.
pub fn unsaved_files(window: &gpui::Window, cx: &App) -> Option<Vec<MachinePathBuf>> {
    let workbench = front_workbench(window, cx)?;
    Some(workbench.read(cx).unsaved_files(cx))
}

/// The same of all open projects, in front or not.
pub fn all_unsaved_files(cx: &App) -> Vec<MachinePathBuf> {
    let projects = cx.try_global::<OpenProjects>().map(|open| open.0.as_slice()).unwrap_or_default();
    projects.iter().filter_map(|project| project.workbench.upgrade()).flat_map(|workbench| workbench.read(cx).unsaved_files(cx)).collect()
}

/// For the debug port: opens the file at `path` in `window`. False without a project in it.
pub fn open_in(window: &mut gpui::Window, path: MachinePathBuf, cx: &mut App) -> bool {
    let Some(workbench) = front_workbench(window, cx) else { return false };
    workbench.update(cx, |workbench, cx| workbench.open_file(path, window, cx));
    true
}

/// For the debug port: shows made-up problems in the selected editor of `window` and tells its counts.
pub fn debug_diagnose(window: &gpui::Window, spec: &str, cx: &mut App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let area = workbench.read(cx).editors.clone();
    let path = area.read(cx).active_tab().map(jolt_util::machine_path::MachinePath::to_path_buf).ok_or("no editor")?;
    let diagnostics = diagnostics::parse(spec)?;
    for editor in area.read(cx).editors_of(&path) {
        editor.update(cx, |editor, cx| editor.set_diagnostics(diagnostics.clone(), cx));
    }
    Ok(format!("ok {}", diagnostics.len()))
}

/// For the debug port: shows that the log of `window` is busy, or no longer: the `strip` over it, the `dots` under it, or the icon of
/// its open `goto` popup.
pub fn debug_log_busy(window: &gpui::Window, part: &str, on: bool, cx: &mut App) -> Result<(), String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let log = workbench.read(cx).log_view.clone();
    log.update(cx, |log, cx| log.show_busy(part, on, cx))
}

/// For the debug port: logical Wasm bytes shared by all projects and the
/// client components instantiated for the front project.
pub fn debug_client_plugins(window: &gpui::Window, cx: &App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let area = workbench.read(cx).editors.read(cx);
    let stats = cx.global::<editor_area::ClientPlugins>().0.statistics();
    let mut lines = vec![format!("client bytes={} peak={} denials={}", stats.bytes, stats.peak, stats.denials)];
    for status in area.plugins.borrow().statistics() {
        let memory = status.memory;
        lines.push(format!(
            "{} starts={} failures={} bytes={} peak={} denials={} snapshots={} updates={} source_bytes={}",
            status.id,
            status.starts,
            status.failures,
            memory.bytes,
            memory.peak,
            memory.denials,
            status.transfers.snapshots,
            status.transfers.updates,
            status.transfers.bytes
        ));
    }
    Ok(lines.join("\n"))
}

/// For the debug port: where the editor tabs of `window` are.
pub fn debug_tabs(window: &gpui::Window, cx: &App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let area = workbench.read(cx).editors.read(cx);
    let target = area.drop_target().map(|target| format!("\ntarget {target}")).unwrap_or_default();
    Ok(area.describe_labels(window, cx) + &target)
}

/// For the debug port: drops the connection to the worker (`drop`), or has the worker forget what it was asked for (`forget`).
pub fn disturb_worker(how: &str, cx: &App) -> Result<String, String> {
    workers::disturb(how, cx).then(|| "ok".into()).ok_or_else(|| "worker drop|forget, once there is one".into())
}

/// For the debug port: what the language servers have found in the project of `window`, by file and server.
pub fn debug_problems(window: &gpui::Window, cx: &App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let servers = workbench.read(cx).language_servers.read(cx);
    let mut lines = Vec::new();
    for client in servers.clients() {
        for (path, found) in client.published() {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            lines.extend(found.iter().map(|info| {
                let (start, severity) = (info.range.start, info.severity.map_or("none".into(), |severity| format!("{severity:?}")));
                let message = info.message.lines().next().unwrap_or_default();
                format!("{name}:{}:{} {severity} [{}] {message}", start.line + 1, start.character + 1, client.config().name)
            }));
        }
    }
    lines.sort();
    Ok(if lines.is_empty() { "none".into() } else { lines.join("\n") })
}

/// For the debug port: takes `files` of the project as those with errors.
pub fn debug_problem_files(window: &gpui::Window, files: &[&str], cx: &mut App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let root = workbench.read(cx).root().to_owned();
    let files: std::collections::HashSet<_> = files.iter().map(|file| root.join(file)).collect();
    let count = files.len();
    problem_files::ProblemFiles::set(&root, files, cx);
    Ok(format!("{count} files"))
}

/// For the debug port: makes `spec`, `E:TEXT ;; W:TEXT ;; O:TEXT ...`, what can be done everywhere in
/// the selected editor of `window`: fixes of errors and warnings, and other actions. Each says so when
/// done. For `loading`, the answer never comes.
pub fn debug_fixes(window: &gpui::Window, spec: &str, cx: &mut App) -> Result<String, String> {
    use jolt_editor::{ActionProvider, ActionRequest, ContextAction, Severity};
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let area = workbench.read(cx).editors.clone();
    let path = area.read(cx).active_tab().map(jolt_util::machine_path::MachinePath::to_path_buf).ok_or("no editor")?;
    let editors = area.read(cx).editors_of(&path);
    let mut actions = Vec::new();
    for item in spec.split(" ;; ").filter(|item| !item.trim().is_empty() && *item != "loading") {
        let (kind, text) = item.split_once(':').ok_or("expected KIND:TEXT")?;
        let text = text.replace("\\n", "\n");
        let mut parts = text.split(" => ");
        let text = parts.next().unwrap_or_default();
        let replacements: Vec<_> = parts.map(str::to_owned).collect();
        let fixes = match kind {
            "E" => Some(Severity::Error),
            "W" => Some(Severity::Warning),
            "O" => None,
            _ => return Err(format!("not a kind: {kind}")),
        };
        let (editor, done) = (editors.first().ok_or("no editor")?.downgrade(), format!("Done: {text}"));
        let run = move |_: &mut gpui::Window, cx: &mut App| {
            editor.update(cx, |editor, cx| editor.information_hint(done.clone(), cx)).ok();
        };
        let editor = editors.first().ok_or("no editor")?.downgrade();
        let changed = (!replacements.is_empty()).then(|| {
            std::rc::Rc::new(move |cx: &mut App| {
                let text = editor.read_with(cx, |editor, _| editor.document().contents()).unwrap_or_default();
                let change = |text: String, pair: &[String]| text.replacen(&pair[0], pair.get(1).map_or("", String::as_str), 1);
                Task::ready(Some(replacements.chunks(2).fold(text, change)))
            }) as jolt_editor::ChangedText
        });
        actions.push(ContextAction { fixes, changed, ..ContextAction::new(text.to_owned(), run) });
    }
    let loading = spec == "loading";
    let provider: ActionProvider = std::rc::Rc::new(move |request, cx| {
        let mut found = actions.clone();
        if matches!(request, ActionRequest::Fixes(_) | ActionRequest::Problem(..)) {
            found.retain(|action| action.fixes.is_some());
        }
        Some(if loading { cx.spawn(async |_| std::future::pending().await) } else { gpui::Task::ready(found) })
    });
    for editor in editors {
        editor.update(cx, |editor, _| editor.set_action_provider(Some(provider.clone())));
    }
    Ok("ok".into())
}

/// For the debug port: how far the selected editor is scrolled, and its caret.
/// For the debug port: the breadcrumbs of the selected editor, or of the sides of the selected comparison.
pub fn debug_breadcrumbs(window: &mut gpui::Window, cx: &mut App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    Ok(workbench.read(cx).editors.read(cx).describe_breadcrumbs(cx))
}

/// For the debug port: the scroll offsets, caret and sticky lines of the selected editor.
pub fn debug_view(window: &mut gpui::Window, cx: &mut App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let area = workbench.read(cx).editors.clone();
    let path = area.read(cx).active_tab().map(jolt_util::machine_path::MachinePath::to_path_buf).ok_or("no editor")?;
    let editor = area.read(cx).editors_of(&path).into_iter().next().ok_or("no editor")?;
    Ok(format!("{} sticky: {}", editor.read(cx).view_state(cx), editor.read(cx).debug_sticky_lines()))
}

/// For the debug port: the same of the side of the selected comparison that is at a point.
pub fn debug_comparison_view(window: &mut gpui::Window, at: gpui::Point<gpui::Pixels>, cx: &mut App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let area = workbench.read(cx).editors.clone();
    let viewer = area.read(cx).shown_comparison(cx).ok_or("no comparison")?;
    let mut editors = viewer.read(cx).editors().iter().map(|editor| editor.read(cx));
    let editor = editors.find(|editor| editor.painted_bounds().contains(&at)).ok_or("no editor there")?;
    let (scroll, caret) = (editor.scroll_position(), editor.caret());
    Ok(format!("offset={} x={} caret={}:{}", f32::from(scroll.y), f32::from(scroll.x), caret.line, caret.column))
}

/// For the debug port: the rows and columns of the selected editor's carets.
pub fn debug_shown_carets(window: &mut gpui::Window, cx: &mut App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let area = workbench.read(cx).editors.clone();
    let path = area.read(cx).active_tab().map(jolt_util::machine_path::MachinePath::to_path_buf).ok_or("no editor")?;
    let editor = area.read(cx).editors_of(&path).into_iter().next().ok_or("no editor")?;
    Ok(editor.read(cx).shown_carets(cx))
}

/// For the debug port: what can be folded in the selected editor, or other regions for it.
pub fn debug_folding(window: &mut gpui::Window, found: &str, cx: &mut App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let area = workbench.read(cx).editors.clone();
    let path = area.read(cx).active_tab().map(jolt_util::machine_path::MachinePath::to_path_buf).ok_or("no editor")?;
    let editor = area.read(cx).editors_of(&path).into_iter().next().ok_or("no editor")?;
    Ok(editor.update(cx, |editor, cx| editor.debug_folding(found, cx)))
}

/// For the debug port: the lenses above the selected editor's lines, or shows others.
pub fn debug_code_lenses(window: &mut gpui::Window, lenses: &str, cx: &mut App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let area = workbench.read(cx).editors.clone();
    let path = area.read(cx).active_tab().map(jolt_util::machine_path::MachinePath::to_path_buf).ok_or("no editor")?;
    let editor = area.read(cx).editors_of(&path).into_iter().next().ok_or("no editor")?;
    Ok(editor.update(cx, |editor, cx| editor.debug_code_lenses(lenses, cx)))
}

/// For the debug port: the hints of the selected editor, or shows others.
pub fn debug_inlay_hints(window: &mut gpui::Window, hints: &str, cx: &mut App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let area = workbench.read(cx).editors.clone();
    let path = area.read(cx).active_tab().map(jolt_util::machine_path::MachinePath::to_path_buf).ok_or("no editor")?;
    let editor = area.read(cx).editors_of(&path).into_iter().next().ok_or("no editor")?;
    Ok(editor.update(cx, |editor, cx| editor.debug_inlay_hints(hints, cx)))
}

/// For the debug port: the main menu's names in the window's header.
pub fn debug_menu_bar(window: &mut gpui::Window, cx: &mut App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let workbench = workbench.read(cx);
    let floating = workbench.floating_menu_bar.as_ref().map(|bar| format!(" || in full screen: {}", bar.read(cx).debug_state(window, cx)));
    Ok(workbench.menu_bar.read(cx).debug_state(window, cx) + &floating.unwrap_or_default())
}

/// For the debug port: the selected editor's text and carets, as [`debug_typing`] with actions gives them.
pub fn debug_carets(window: &mut gpui::Window, cx: &mut App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let area = workbench.read(cx).editors.clone();
    let path = area.read(cx).active_tab().map(jolt_util::machine_path::MachinePath::to_path_buf).ok_or("no editor")?;
    let editor = area.read(cx).editors_of(&path).into_iter().next().ok_or("no editor")?;
    Ok(text_and_carets(&editor, window, cx))
}

/// For the debug port: the Commit window's message and its carets.
pub fn debug_commit_message(window: &mut gpui::Window, cx: &mut App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let message = workbench.read(cx).commit_view.read(cx).message().clone();
    Ok(text_and_carets(&message, window, cx))
}

fn text_and_carets(editor: &gpui::Entity<jolt_editor::Editor>, window: &mut gpui::Window, cx: &mut App) -> String {
    editor.update(cx, |editor, cx| {
        let mut carets = editor.perform_all(&[], window, cx);
        let own = carets.pop();
        carets.sort_by_key(|caret| caret[1]);
        serde_json::json!([editor.text(), carets, own]).to_string()
    })
}

/// For the debug port: the project's lists of bookmarks, after making one of `lines` of the selected file.
pub fn debug_bookmarks(window: &mut gpui::Window, lines: Option<&str>, cx: &mut App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let area = workbench.read(cx).editors.clone();
    let manager = area.read(cx).bookmarks().clone();
    if let Some(lists) = lines.filter(|lines| lines.starts_with('{')) {
        let lists = serde_json::from_str(lists).map_err(|error| error.to_string())?;
        manager.update(cx, |manager, cx| manager.change(cx, |model| model.replace(&lists)));
    } else if let Some(lines) = lines {
        let path = area.read(cx).active_tab().map(jolt_util::machine_path::MachinePath::to_path_buf).ok_or("no file")?;
        let lines: Vec<(usize, String, Option<String>)> = serde_json::from_str(lines).map_err(|error| error.to_string())?;
        manager.update(cx, |manager, cx| manager.change(cx, |model| model.set_only("t", &path, lines)));
    }
    Ok(manager.read(cx).bookmarks().describe().to_string())
}

/// For the debug port: puts the caret of the selected editor at the bar in the first `text` of the file, or after it.
pub fn debug_put_caret(window: &gpui::Window, text: &str, cx: &mut App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let area = workbench.read(cx).editors.clone();
    let path = area.read(cx).active_tab().map(jolt_util::machine_path::MachinePath::to_path_buf).ok_or("no editor")?;
    let editor = area.read(cx).editors_of(&path).into_iter().next().ok_or("no editor")?;
    editor.update(cx, |editor, cx| {
        let (before, after) = text.split_once('|').unwrap_or((text, ""));
        let whole = editor.text();
        let at = whole.find(&format!("{before}{after}")).ok_or("no such text")? + before.len();
        let offset = whole[..at].chars().count();
        editor.move_caret_and_center(offset, cx);
        Ok(format!("ok {offset}"))
    })
}

/// For the debug port: puts `text` in the selected editor, types `keys` at its bar (Enter, Backspace and Tab as `\n`, `\u{8}` and
/// `\t`) and gives the text with the bar where the caret is.
pub fn debug_typing(
    window: &mut gpui::Window,
    (text, mark): (&str, char),
    keys: &str,
    actions: &[String],
    cx: &mut App,
) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let area = workbench.read(cx).editors.clone();
    let path = area.read(cx).active_tab().map(jolt_util::machine_path::MachinePath::to_path_buf).ok_or("no editor")?;
    let editor = area.read(cx).editors_of(&path).into_iter().next().ok_or("no editor")?;
    // Two bars are a selection, with the caret at the second.
    let bars: Vec<_> = text.chars().enumerate().filter(|(_, c)| *c == mark).map(|(at, _)| at).collect();
    let (caret, anchor) = match bars[..] {
        [] => (0, None),
        [caret] => (caret, None),
        [anchor, caret] => (caret - 1, Some(anchor)),
        _ => return Err("one or two carets expected".into()),
    };
    Ok(editor.update(cx, |editor, cx| {
        if !bars.is_empty() {
            let length = editor.document().len_chars();
            editor.replace_text(0, length, &text.replace(mark, ""), cx);
            editor.type_at(caret, anchor, keys, window, cx);
        } else {
            editor.type_keys(keys, window, cx);
        }
        if !actions.is_empty() {
            let mut carets = editor.perform_all(actions, window, cx);
            let own = carets.pop();
            carets.sort_by_key(|caret| caret[1]);
            return serde_json::json!([editor.text(), carets, own]).to_string();
        }
        let mut text: Vec<char> = editor.text().chars().collect();
        let (start, end) = editor.selected_range();
        text.insert(end, '|');
        if start != end {
            text.insert(start, '|');
        }
        serde_json::json!(text.into_iter().collect::<String>()).to_string()
    }))
}

/// For the debug port: the navigation bar's items, and what its popup lists; the floating bar's in its window.
pub fn debug_nav_bar(window: &mut gpui::Window, cx: &mut App) -> Result<String, String> {
    if let Some(bar) = window.root::<nav_bar::NavBar>().flatten() {
        return Ok(bar.read(cx).describe());
    }
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    Ok(workbench.read(cx).nav_bar.read(cx).describe())
}

/// For the debug port: the Hierarchy tool window's tabs, and what the selected one lists.
pub fn debug_hierarchy(window: &mut gpui::Window, cx: &mut App) -> Result<String, String> {
    use contents::ContentManager as _;
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let views = workbench.read(cx).hierarchy_views.read(cx).contents();
    let tabs: Vec<_> = views.tabs.iter().map(|tab| serde_json::json!([tab.title.as_ref(), tab.pinned])).collect();
    let shown = views.selected().map(|tab| tab.view.read(cx).describe(cx));
    Ok(serde_json::json!({ "tabs": tabs, "selected": views.selected, "shown": shown }).to_string())
}

/// For the debug port: the Terminal tool window's tabs, and the text and the state of the selected one.
pub fn debug_terminal(window: &mut gpui::Window, cx: &mut App) -> Result<String, String> {
    use contents::ContentManager as _;
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let views = workbench.read(cx).terminals.read(cx).contents();
    let tabs: Vec<_> = views.tabs.iter().map(|tab| tab.title.as_ref()).collect();
    let shown = views.selected().map(|tab| tab.view.read(cx).describe());
    Ok(serde_json::json!({ "tabs": tabs, "selected": views.selected, "shown": shown }).to_string())
}

/// For the debug port: what the branches popup in this window is filtered by, and which of its rows is selected.
pub fn debug_branches_popup(window: &mut gpui::Window, cx: &mut App) -> Result<String, String> {
    Ok(window.root::<branches_popup::BranchesPopup>().flatten().ok_or("no branches popup")?.read(cx).describe(cx))
}

/// For the debug port: hides the tool window `id` or shows it, then names those that show.
pub fn debug_tool_window(window: &mut gpui::Window, id: &str, hides: bool, cx: &mut App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    workbench.update(cx, |workbench, cx| workbench.debug_tool_window(id, hides, window, cx))
}

/// For the debug port: the usages and occurrences highlighted in the selected editor, or shows `made_up`'s START,END,WRITTEN
/// (0 or 1) between `;` as the usages, which stay the answer.
pub fn debug_occurrences(window: &mut gpui::Window, made_up: &str, cx: &mut App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let area = workbench.read(cx).editors.clone();
    let path = area.read(cx).active_tab().map(jolt_util::machine_path::MachinePath::to_path_buf).ok_or("no editor")?;
    let editor = area.read(cx).editors_of(&path).into_iter().next().ok_or("no editor")?;
    if made_up.is_empty() {
        let editor = editor.read(cx);
        return Ok(format!("{:?} kept {:?}", editor.highlighted_occurrences(), editor.kept_occurrences()));
    }
    let usage = |usage: &str| {
        let mut parts = usage.split(',').map(|part| part.trim().parse::<usize>().ok());
        Some((parts.next()??..parts.next()??, parts.next()?? != 0))
    };
    let usages = made_up.split(';').map(usage).collect::<Option<_>>().ok_or("expected START,END,WRITTEN")?;
    let provider = std::rc::Rc::new(language_servers::MadeUpUsages(usages));
    editor.update(cx, |editor, cx| {
        editor.set_occurrence_provider(Some(provider));
        cx.notify();
    });
    Ok("ok".into())
}

/// For the debug port: the parameter info that shows, or shows `made_up`'s LABEL|START|END signatures between `;;`, the bold
/// part in bytes, which stay the answer.
pub fn debug_parameters(window: &mut gpui::Window, made_up: &str, cx: &mut App) -> Result<String, String> {
    use jolt_ui::parameter_info::{ParameterInfo, Signature};
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let area = workbench.read(cx).editors.clone();
    let path = area.read(cx).active_tab().map(jolt_util::machine_path::MachinePath::to_path_buf).ok_or("no editor")?;
    let editor = area.read(cx).editors_of(&path).into_iter().next().ok_or("no editor")?;
    if made_up.is_empty() {
        return Ok(editor.read(cx).parameter_info().map_or("none".into(), |info| format!("{info:?}")));
    }
    let signature = |line: &str| {
        let mut parts = line.rsplitn(3, '|');
        let (end, start, label) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?);
        Some(Signature { label: label.to_owned().into(), current: Some(start..end) })
    };
    let signatures = made_up.split(";;").map(signature).collect::<Option<_>>().ok_or("expected LABEL|START|END")?;
    let provider = language_servers::MadeUpParameters(ParameterInfo { signatures, highlighted: 0 });
    editor.update(cx, |editor, _| editor.set_parameter_info_provider(Some(std::rc::Rc::new(provider))));
    Ok("ok".into())
}

/// For the debug port: what the selected editor's list of suggestions shows, the selected one marked, or `FILE`'s lines
/// (LABEL|TAIL|TYPE|KIND number) as its suggestions from now on.
/// They come `delay` milliseconds after they are asked for.
pub fn debug_completion(window: &gpui::Window, file: Option<&str>, delay: u64, cx: &mut App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let area = workbench.read(cx).editors.clone();
    let path = area.read(cx).active_tab().map(jolt_util::machine_path::MachinePath::to_path_buf).ok_or("no editor")?;
    let editor = area.read(cx).editors_of(&path).into_iter().next().ok_or("no editor")?;
    let Some(file) = file else {
        let Some((items, selected)) = editor.read(cx).completion_state() else { return Ok("none".into()) };
        // The first ones, and all commands.
        let shown = items.iter().enumerate().filter(|(index, (_, is_grouped))| *index < 30 || *is_grouped);
        let mark = |index, is_grouped| {
            if index == selected {
                "> "
            } else if is_grouped {
                "* "
            } else {
                "  "
            }
        };
        let rows = shown.map(|(index, (item, is_grouped))| format!("{}{item}", mark(index, *is_grouped)));
        return Ok(format!("{} items\n{}", items.len(), rows.collect::<Vec<_>>().join("\n")));
    };
    let lines = std::fs::read_to_string(file).map_err(|error| error.to_string())?;
    let lines = lines.lines().map(str::to_owned).collect();
    let provider = std::rc::Rc::new(language_servers::MadeUpSuggestions(lines, std::time::Duration::from_millis(delay)));
    editor.update(cx, |editor, _| editor.set_completion_provider(Some(provider)));
    Ok("ok".into())
}

/// For the debug port: makes the changes of a server's edit, given in JSON.
pub fn debug_changes(window: &mut gpui::Window, name: &str, edit: &str, cx: &mut App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let edit = serde_json::from_str(edit).map_err(|error| error.to_string())?;
    let (area, changes) = (workbench.read(cx).editors.clone(), jolt_lsp::file_changes(edit, &Machine::Local)?);
    let edited = read_only_status::edited_files(&changes);
    let name = name.to_owned();
    area.update(cx, |area, cx| {
        let make =
            move |area: &mut editor_area::EditorArea, answer: Result<(), String>, window: &mut gpui::Window, cx: &mut gpui::Context<_>| {
                if let Err(error) = answer {
                    return log::error!("cannot make the changes: {error}");
                }
                area.make_changes(&name, true, changes, window, cx, |_, made, _, _| {
                    if let Err(error) = made {
                        log::error!("cannot make the changes: {error}");
                    }
                });
            };
        area.read_only_handler(cx.weak_entity()).ensure_writable(edited, area, make, window, cx);
    });
    Ok("ok".into())
}

/// For the debug port: the list of places a name leads to, at the caret of the selected editor, from
/// `file`'s TEXT|CONTAINER|LOCATION lines; with `implementations` as Go to Implementation shows it.
/// Without a file, the text that is a link now.
pub fn debug_targets(window: &mut gpui::Window, file: Option<&str>, implementations: bool, cx: &mut App) -> Result<String, String> {
    use target_popup::{TargetPresentation, TargetRows};
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let area = workbench.read(cx).editors.clone();
    let path = area.read(cx).active_tab().map(jolt_util::machine_path::MachinePath::to_path_buf).ok_or("no editor")?;
    let editor = area.read(cx).editors_of(&path).into_iter().next().ok_or("no editor")?;
    let Some(file) = file else {
        let editor = editor.read(cx);
        return Ok(editor.link().map_or("none".into(), |range| editor.document().text(range.start, range.end)));
    };
    let lines = std::fs::read_to_string(file).map_err(|error| error.to_string())?;
    let targets = lines.lines().map(|line| {
        let mut parts = line.split('|').map(str::to_owned).map(|part| Some(part).filter(|part| !part.is_empty()));
        let mut next = || parts.next().flatten();
        let (text, container, location) = (next().unwrap_or_default(), next(), next());
        let location_icon = location.as_ref().filter(|_| implementations).map(|_| "expui/nodes/module.svg");
        TargetPresentation { icon: project_view::file_icon("a.txt"), text, container, location, location_icon }
    });
    let targets: Vec<_> = targets.collect();
    let (title, rows) = match implementations {
        true => (format!("Choose Implementation of name ({} found)", targets.len()), TargetRows::Implementations),
        false => ("Choose Declaration".into(), TargetRows::Declarations),
    };
    area.update(cx, |area, cx| target_popup::show(area, &editor, title.into(), rows, &targets, None, |_, _, _, _| {}, window, cx));
    Ok("ok".into())
}

/// For the debug port: shows the places in `file` (`PATH|LINE|COLUMN|LENGTH`, from 0) as the usages
/// of the word at the caret of the selected editor.
pub fn debug_usages(window: &mut gpui::Window, file: &str, cx: &mut App) -> Result<String, String> {
    use jolt_lsp::types::{Position, Range};
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let (area, servers) = (workbench.read(cx).editors.clone(), workbench.read(cx).language_servers.downgrade());
    let path = area.read(cx).active_tab().map(jolt_util::machine_path::MachinePath::to_path_buf).ok_or("no editor")?;
    let editor = area.read(cx).editors_of(&path).into_iter().next().ok_or("no editor")?;
    let lines = std::fs::read_to_string(file).map_err(|error| error.to_string())?;
    let place = |line: &str| {
        let parts: Vec<_> = line.split('|').collect();
        let [path, line, column, length] = parts[..] else { return None };
        let (line, column, length): (u32, u32, u32) = (line.parse().ok()?, column.parse().ok()?, length.parse().ok()?);
        Some(jolt_lsp::Target { path: path.into(), range: Range::new(Position::new(line, column), Position::new(line, column + length)) })
    };
    let places = lines.lines().map(place).collect::<Option<Vec<_>>>().ok_or("expected PATH|LINE|COLUMN|LENGTH")?;
    let usages = usage_view::LanguageUsages::at_caret(servers, &path, &editor, cx).ok_or("no word at the caret")?;
    let source = area.read(cx).search_everywhere(cx).0;
    let scope = usage_view::popup::default_scope(&source);
    usage_view::popup::show(usages.showing(places, String::new()), source, scope, area.downgrade(), editor, window, cx);
    Ok("ok".into())
}

/// For the debug port: makes the Markdown in `file` the documentation of everything in the selected
/// editor of `window`, as a server would answer it; without a file there is none.
pub fn debug_docs(window: &gpui::Window, file: Option<&str>, cx: &mut App) -> Result<String, String> {
    use jolt_lsp::types::{HoverContents, MarkupContent, MarkupKind};
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let area = workbench.read(cx).editors.clone();
    let path = area.read(cx).active_tab().map(jolt_util::machine_path::MachinePath::to_path_buf).ok_or("no editor")?;
    let provider = match file {
        None => None,
        Some(file) => {
            // The milliseconds after which it comes may follow.
            let (file, delay) = file.split_once('|').unwrap_or((file, "0"));
            let delay = std::time::Duration::from_millis(delay.parse().map_err(|_| "expected milliseconds")?);
            let value = std::fs::read_to_string(file).map_err(|error| error.to_string())?;
            let contents = HoverContents::Markup(MarkupContent { kind: MarkupKind::Markdown, value });
            let documentation = language_servers::shown_documentation(jolt_lsp::Documentation::new(
                contents,
                jolt_lsp::DocumentationLayout::SignatureFirst,
            ));
            let provider: jolt_editor::DocumentationProvider = std::rc::Rc::new(move |offset, cx| {
                let found = jolt_editor::HoverDocumentation { range: offset..offset, documentation: documentation.clone() };
                if delay.is_zero() {
                    return Some(gpui::Task::ready(Some(found)));
                }
                let timer = cx.background_executor().timer(delay);
                Some(cx.spawn(async move |_| {
                    timer.await;
                    Some(found)
                }))
            });
            Some(provider)
        }
    };
    for editor in area.read(cx).editors_of(&path) {
        editor.update(cx, |editor, _| editor.set_documentation_provider(provider.clone()));
    }
    Ok("ok".into())
}

/// For the debug port: shows a made-up notification from `KIND|TITLE|CONTENT|ACTION|...`, whose actions do nothing; those of a
/// `suggestion` start with a button. Without one, gives the actions run since the last time.
pub fn debug_notify(window: &mut gpui::Window, spec: &str, cx: &mut App) -> Result<String, String> {
    use jolt_ui::notification_balloon::{Notification, NotificationAction, NotificationType};
    thread_local! {
        static RUN: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    if spec.is_empty() {
        return Ok(RUN.take().join("|"));
    }
    let parts: Vec<_> = spec.split('|').collect();
    let [kind, title, content, actions @ ..] = &parts[..] else { return Err("expected KIND|TITLE|CONTENT|ACTION|...".into()) };
    let shown_as = match *kind {
        "info" | "suggestion" => NotificationType::Information,
        "warning" => NotificationType::Warning,
        "error" => NotificationType::Error,
        _ => return Err("expected info, suggestion, warning or error".into()),
    };
    let mut notification = Notification::new("debug", title.to_string(), content.to_string(), shown_as);
    notification.suggestion = *kind == "suggestion";
    notification.sticky = true;
    let action = |text: &&str| {
        let name = text.to_string();
        let run = move |_: &mut gpui::Window, _: &mut App| RUN.with_borrow_mut(|run| run.push(name.clone()));
        NotificationAction { expire: false, ..NotificationAction::expiring(text.to_string(), run) }
    };
    // An action "?TITLE=TEXT" is the help icon.
    let (help, actions): (Vec<&str>, Vec<&str>) = actions.iter().partition(|text| text.starts_with('?'));
    let help = help.first().and_then(|text| text[1..].split_once('='));
    notification.help = help.map(|(title, text)| (title.to_owned().into(), text.to_owned().into()));
    notification.actions = actions.iter().map(action).collect();
    workbench::notify(window, notification, cx);
    Ok("ok".into())
}

/// For the debug port: the question after a rejected push, made up from `METHOD|PROBLEM|SOURCE|TARGET|COUNT|FORCE`, or else the
/// Push dialog that a commit opens.
pub fn debug_push(window: &mut gpui::Window, spec: Option<&str>, cx: &mut App) -> Result<String, String> {
    match spec {
        Some(spec) => push_operation::debug_rejected(spec, window, cx)?,
        None => {
            let workbench = front_workbench(window, cx).ok_or("no workbench")?;
            workbench.update(cx, |workbench, cx| workbench.show_or_push(true, window, cx));
        }
    }
    Ok("ok".into())
}

/// For the debug port: what an update that brought the commits `START END` shows, one that stopped halfway if `SUCCESS` is false.
/// Nothing is updated.
pub fn debug_update_info(window: &gpui::Window, args: &[&str], cx: &mut App) -> Result<String, String> {
    let [start, end, success] = args else { return Err("expected START END SUCCESS".into()) };
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let repository = workbench.read(cx).shown_log().read(cx).data().read(cx).repository().cloned().ok_or("no repository")?;
    let paths = update_info_filter::update_paths(repository.root());
    let (start, end) = (start.to_string(), end.to_string());
    let result = if *success == "true" { update_process::UpdateResult::Success } else { update_process::UpdateResult::Error };
    let workbench = workbench.downgrade();
    cx.spawn(async move |cx| {
        let received = workbench::received_commits::Received::between(&repository, &start, &end, paths.as_deref()).await;
        cx.update(|cx| workbench::received_commits::tell_updated(result, received, &workbench, cx));
    })
    .detach();
    Ok("ok".into())
}

/// For the debug port: shows the Git window's console for `show`, else a line `KIND|TEXT` in it.
pub fn debug_vcs_console(window: &mut gpui::Window, spec: &str, cx: &mut App) -> Result<String, String> {
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    if spec == "show" {
        workbench.update(cx, |workbench, cx| workbench.show_console(window, cx));
        return Ok("ok".into());
    }
    let (kind, text) = spec.split_once('|').ok_or("expected KIND|TEXT")?;
    let kind = match kind {
        "system" => jolt_git::ConsoleKind::System,
        "normal" => jolt_git::ConsoleKind::Normal,
        "error" => jolt_git::ConsoleKind::Error,
        _ => return Err("expected system, normal or error".into()),
    };
    let root = workbench.read(cx).root().to_owned();
    jolt_git::print_to_console(&git::plain(&root), kind, &text.replace("\\e", "\u{1b}"));
    Ok("ok".into())
}

/// For the debug port: has the window wait for something that does nothing, or changes how far it is, from
/// `TITLE|TEXT|DETAILS|FRACTION`, or from `TITLE` alone what can't be cancelled; ends it without a title, and does nothing for
/// `?`. Says whether the window waits.
pub fn debug_modal_progress(window: &mut gpui::Window, spec: &str, cx: &mut App) -> Result<String, String> {
    use workbench::modal_progress::ModalProgress;
    thread_local! {
        /// The wait's progress, and what ends it.
        static SHOWN: std::cell::RefCell<Option<(ModalProgress, async_channel::Sender<()>)>> = Default::default();
        /// What ends one that can't be cancelled.
        static FIXED: std::cell::RefCell<Option<async_channel::Sender<()>>> = Default::default();
    }
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    match spec.split('|').collect::<Vec<_>>()[..] {
        ["?"] => {}
        [""] => drop((SHOWN.take(), FIXED.take())),
        [title] => {
            let (end, ended) = async_channel::bounded::<()>(1);
            FIXED.set(Some(end));
            let work = async move |_: &mut gpui::AsyncWindowContext| _ = ended.recv().await;
            let title = title.to_owned();
            workbench.update(cx, |workbench, cx| workbench.run_modally_to_the_end(title, work, |_, _, _, _| {}, window, cx));
        }
        [title, text, details, fraction] => {
            let fraction = (!fraction.is_empty()).then(|| fraction.parse()).transpose().map_err(|_| "expected a fraction")?;
            let (text, details) = (text.to_owned(), details.to_owned());
            let is_shown = SHOWN.with_borrow(|shown| {
                let shown = shown.as_ref().filter(|(progress, _)| !progress.is_cancelled());
                shown.inspect(|(progress, _)| progress.set(text.clone(), details.clone(), fraction)).is_some()
            });
            if !is_shown {
                let (end, ended) = async_channel::bounded(1);
                let work = async move |progress: ModalProgress, _: &mut gpui::AsyncWindowContext| {
                    progress.set(text, details, fraction);
                    SHOWN.set(Some((progress.clone(), end)));
                    progress.unless_cancelled(ended.recv()).await;
                };
                let title = title.to_owned();
                workbench.update(cx, |workbench, cx| workbench.run_modally(title, work, |_, _, _, _| {}, window, cx));
            }
        }
        _ => return Err("expected TITLE|TEXT|DETAILS|FRACTION".into()),
    }
    Ok(if workbench.read(cx).is_waiting() { "waiting" } else { "not waiting" }.to_owned())
}

/// For the debug port: starts, changes or ends a background task of `window`'s project that does
/// nothing, from `ID|CANCELLABLE|TITLE|TEXT|DETAILS|FRACTION` or `ID` alone, then says what the status
/// bar has. Cancelling it leaves it stopping until it is ended.
pub fn debug_progress(window: &gpui::Window, spec: &str, cx: &mut App) -> Result<String, String> {
    use background_processes::{ProcessId, Status};
    thread_local! {
        static STARTED: std::cell::RefCell<std::collections::HashMap<String, ProcessId>> = Default::default();
    }
    let workbench = front_workbench(window, cx).ok_or("no workbench")?;
    let (processes, panel) = (workbench.read(cx).processes.clone(), workbench.read(cx).progress_panel.clone());
    match spec.split('|').collect::<Vec<_>>()[..] {
        [""] => {}
        [id] => {
            let process = STARTED.with_borrow_mut(|started| started.remove(id)).ok_or("no such progress")?;
            processes.update(cx, |processes, cx| processes.finish(process, cx));
        }
        [id, cancellable, title, text, details, fraction] => {
            let fraction = (!fraction.is_empty()).then(|| fraction.parse()).transpose().map_err(|_| "expected a fraction")?;
            let status = Status { text: text.to_owned().into(), details: details.to_owned().into(), fraction };
            let known = STARTED.with_borrow(|started| started.get(id).copied());
            processes.update(cx, |processes, cx| match known {
                Some(process) => processes.set_status(process, status, cx),
                None => {
                    let cancel = (cancellable == "true").then(|| std::rc::Rc::new(|_: &mut App| {}) as std::rc::Rc<dyn Fn(&mut App)>);
                    let process = processes.start(title.to_owned(), cancel, status, cx);
                    STARTED.with_borrow_mut(|started| started.insert(id.to_owned(), process));
                }
            });
        }
        _ => return Err("expected ID or ID|CANCELLABLE|TITLE|TEXT|DETAILS|FRACTION".into()),
    }
    Ok(panel.read(cx).describe(cx))
}
