// Copyright 2000-2024 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from platform/platform-impl/src/com/intellij/openapi/options/newEditor/SettingsDialog.java.

//! The Settings dialog (`com.intellij.openapi.options.newEditor`) and its pages.

pub mod actions_on_save;
mod annotations;
mod app_flags;
mod change_theme;
pub mod commit_message_inspections;
mod console_options;
pub mod customization;
pub mod customize_toolbar;
pub mod default_exclusions;
mod dialog;
pub mod encoding_choice;
pub mod encodings;
mod filter_field;
mod font_families;
mod form;
mod kept_splitter;
mod keyboard_shortcut_dialog;
pub mod keymap;
pub mod keymap_schemes;
mod live_template_files;
mod log_options;
pub mod log_properties;
mod pages;
mod paths_filter;
mod patterns_panel;
pub mod presentation_assistant;
pub use keymap::{Keymaps, Overrides};
pub use keymap_schemes::KeymapSchemes;
#[cfg(test)]
mod random_input;
pub mod recent_projects;
pub mod recents;
pub mod registry;
mod schemes_panel;
mod search;
mod shortcut_filtering_panel;
mod shortcut_text_field;
mod single_page;
mod spotlight;
mod storage;
pub mod system_shortcuts;
mod text;
pub use text::file_manager_name;
pub mod servers;
mod text_diff;
mod theme_sync;
pub mod trusted_projects;
mod vcs_app_options;
pub mod vcs_configuration;
pub mod view_modes;
pub mod window_layouts;
pub mod window_state;

use gpui::{App, AppContext as _, Bounds, Global, SharedString, TitlebarOptions, WindowBounds, WindowHandle, WindowOptions, point, size};
use jolt_util::machine_path::MachinePathBuf;

pub use annotations::{AnnotationColors, AnnotationSettings, ShortNameType};
pub use app_flags::AppFlags;
pub use change_theme::change_theme_if_necessary;
pub use console_options::ConsoleOption;
pub use dialog::SettingsDialog;
pub use kept_splitter::{kept_proportion, kept_splitter};
pub use log_options::{LogOption, LogOptions};
pub use log_properties::{LogColumn, LogProperties, LogPropertiesChanged};
pub use pages::{
    AppearanceOptions, DiffSettings, FileIcons, GeneralOptions, GitOptions, GitSigning, LIVE_TEMPLATES, MainMenuMode, NavBarLocation,
    PRESENTATION_ASSISTANT, ReadGitSigning, STICKY_LINES, UPDATES, UpdateOptions, UpdateService, edit_live_template, edit_postfix_template,
    save_as_live_template, set_shows_intention_preview, shows_breadcrumbs_for, shows_intention_preview,
};
pub use paths_filter::{PathsFilter, PathsFilterUi};
#[cfg(feature = "test-support")]
pub use storage::use_test_folder;
pub use storage::{
    AppProperties, DoNotAsk, PreviewTabs, ProjectProperties, SearchEverywherePreview, TreePresentation, caches_dir, config_dir, logs_dir,
    product_name, save, saved_theme, scratch_folder, search_history, set_advanced, set_editor_settings, set_tab_options,
    use_canary_folders,
};
pub use text_diff::{
    BreadcrumbsPlacement, CONTEXT_RANGES, DiffPlace, HighlightPolicy, IgnorePolicy, TextDiffSettings, TextDiffSettingsHolder,
};
pub use theme_sync::ThemeSync;
pub use vcs_app_options::VcsAppOption;

/// How often to look for the dialog's window, 20 ms apart, once asked to open.
const OPEN_TRIES: usize = 250;

/// The open Settings window, if any: `ShowSettings` brings it forward rather than opening another.
#[derive(Default)]
struct OpenDialog(Option<WindowHandle<SettingsDialog>>);

impl Global for OpenDialog {}

/// `FLOAT_MODE_KEY`.
const FLOATS: &str = "ide.settings.window.float";

/// Whether the dialog stays above the window it was opened from (its pin), unless it is modal.
pub(crate) fn floats() -> bool {
    AppProperties::get(FLOATS) != Some(false.into())
}

/// `SettingsNonModalDialog.switchWindowMode`.
pub(crate) fn set_floats(floats: bool, window: &mut gpui::Window, cx: &mut App) {
    AppProperties::set(FLOATS, floats.into());
    if let Some(owner) = cx.default_global::<DialogOwner>().0 {
        jolt_ui::dialog::set_floating(owner, window, floats, cx);
    }
}

/// The window that shows a project, or that of any project without one (`getIdeJFrame`).
pub struct ProjectFrame(pub fn(Option<&jolt_util::machine_path::MachinePath>, &mut App) -> Option<gpui::AnyWindowHandle>);

impl Global for ProjectFrame {}

/// The window that the dialog belongs to.
#[derive(Default)]
struct DialogOwner(Option<gpui::AnyWindowHandle>);

impl Global for DialogOwner {}

/// The window of the Settings dialog, if it is open.
pub fn dialog_window(cx: &mut App) -> Option<gpui::AnyWindowHandle> {
    let handle = gpui::AnyWindowHandle::from(cx.default_global::<OpenDialog>().0?);
    cx.windows().contains(&handle).then_some(handle)
}

/// The project the dialog edits the settings of: its folder, for project-level pages such as Git's.
#[derive(Clone, Default)]
pub(crate) struct ProjectRoot(pub Option<MachinePathBuf>);

impl Global for ProjectRoot {}

pub use patterns_panel::{LIST_ACTIONS as PATTERNS_LIST_ACTIONS, LIST_CONTEXT as PATTERNS_LIST_KEY_CONTEXT};

/// The dialog's title: "Settings – <project>" (`SettingsNonModalDialog`).
pub(crate) struct DialogTitle(pub SharedString);

impl Global for DialogTitle {}

/// Registers the dialog's key bindings and applies the saved settings (the theme is read before,
/// with [`saved_theme`]). Call once at startup, after the theme is set.
pub fn init(cx: &mut App) {
    dialog::bind_keys(cx);
    storage::load(cx);
    fn sync_tree(cx: &mut App) {
        let options = cx.try_global::<pages::AppearanceOptions>().cloned().unwrap_or_default();
        cx.set_global(jolt_ui::tree::TreeAppearance { guides: options.indent_guides, compact: options.smaller_indents });
        jolt_ui::Theme::set_variant(options.compact_mode, options.different_tool_window_background, cx);
        cx.set_global(jolt_ui::UiSettings {
            keep_popups_for_toggles: options.keep_popups_for_toggles,
            icons_in_menus: options.icons_in_menus,
            mnemonics_in_menus: options.mnemonics_in_menu,
            mnemonics_in_controls: options.mnemonics_in_controls,
            drag_with_alt: options.dnd_with_alt,
            simplified: jolt_ui::UiSettings::get(cx).simplified,
        });
    }
    cx.set_global(jolt_ui::regex_help::RegexHelpPlace(std::rc::Rc::new(|parent, cx| {
        window_state::app_place("RegExHelpPopup", parent, cx)
    })));
    cx.set_global(jolt_ui::got_it_tooltip::SeenGotIts {
        count: |property| storage::AppProperties::get(property).and_then(|count| count.as_u64()).unwrap_or(0),
        set: |property, count| storage::AppProperties::set(property, count.into()),
    });
    sync_tree(cx);
    cx.observe_global::<pages::AppearanceOptions>(sync_tree).detach();
    theme_sync::sync(cx);
    theme_sync::watch(cx);
}

/// Opens the Settings dialog at a page (`ShowSettingsUtil.showSettingsDialog` with a configurable
/// id), or selects it in the open one.
pub fn open_at(project: Option<(SharedString, MachinePathBuf)>, page: &'static str, cx: &mut App) {
    open_filtered(project, page, "", cx)
}

/// The Default Exclusions page with `line` selected and highlighted (`UnmarkRootAction`, for an
/// item a default line excludes).
pub fn open_default_exclusion(project: Option<(SharedString, MachinePathBuf)>, line: String, cx: &mut App) {
    open_at(project, pages::DEFAULT_EXCLUSIONS, cx);
    once_open(move |dialog, cx| dialog.select_default_exclusion(&line, cx), cx);
}

/// The Keymap page with an action selected.
pub(crate) fn open_action(action: &'static str, cx: &mut App) {
    open_at(None, "preferences.keymap", cx);
    once_open(move |dialog, cx| dialog.select_action(action, cx), cx);
}

/// Runs `select` with the dialog once it shows.
fn once_open(select: impl Fn(&mut SettingsDialog, &mut gpui::Context<SettingsDialog>) + 'static, cx: &mut App) {
    // The dialog's window opens in a task of its own, begun before this one.
    cx.spawn(async move |cx| {
        for _ in 0..OPEN_TRIES {
            let shown = cx.update(|cx| {
                let handle = cx.default_global::<OpenDialog>().0?;
                handle.update(cx, |dialog, _, cx| select(dialog, cx)).ok()
            });
            if shown.is_some() {
                return;
            }
            cx.background_executor().timer(std::time::Duration::from_millis(20)).await;
        }
    })
    .detach();
}

/// ShowSettingsUtilImpl.showSettingsDialog with a search filter.
pub fn open_filtered(project: Option<(SharedString, MachinePathBuf)>, page: &'static str, filter: &'static str, cx: &mut App) {
    if let Some(handle) = cx.default_global::<OpenDialog>().0
        && handle
            .update(cx, |dialog, window, cx| {
                dialog.select(page, cx);
                dialog.apply_filter(filter, window, cx);
                window.activate_window();
            })
            .is_ok()
    {
        return;
    }
    cx.set_global(dialog::LastPage(page));
    open_dialog(project, filter, cx);
}

/// `ShowSettingsAction`: opens the Settings dialog centered over the active window, or brings the
/// open one forward.
pub fn open(project: Option<(SharedString, MachinePathBuf)>, cx: &mut App) {
    open_dialog(project, "", cx)
}
fn open_dialog(project: Option<(SharedString, MachinePathBuf)>, filter: &'static str, cx: &mut App) {
    // The window that asks is still handling its action, and can't tell its place until it is done.
    cx.defer(move |cx| open_dialog_now(project, filter, cx));
}

fn open_dialog_now(project: Option<(SharedString, MachinePathBuf)>, filter: &'static str, cx: &mut App) {
    if let Some(handle) = cx.default_global::<OpenDialog>().0
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    let is_modal = !jolt_ui::advanced_settings::NON_MODAL_SETTINGS.is_on();
    let title: SharedString = match &project {
        // `SettingsDialog` leaves out the project.
        Some((project, _)) if !is_modal => format!("{} \u{2013} {project}", dialog::TITLE).into(),
        _ => dialog::TITLE.into(),
    };
    cx.set_global(ProjectRoot(project.map(|(_, root)| root)));
    cx.set_global(DialogTitle(title.clone()));
    let content = size(dialog::WIDTH, dialog::HEIGHT);
    // `NonModalWindowWrapper.loadWindowState`: where it was the last time, or over the frame.
    let root = cx.global::<ProjectRoot>().0.clone();
    let frame = cx.try_global::<ProjectFrame>().map(|frame| frame.0).and_then(|frame| frame(root.as_deref(), cx));
    // The application may be in the background: then the frontmost window.
    let front = frame.or_else(|| cx.active_window()).or_else(|| cx.window_stack()?.into_iter().next());
    cx.set_global(DialogOwner(front));
    let over = front.and_then(|window| {
        window
            .update(cx, |_, window, cx| {
                let place = root.map(|root| window_state::dialog_place(&root, dialog::DIMENSION_KEY, window, cx));
                (window.bounds().center(), window.display(cx).map(|display| display.id()), place)
            })
            .ok()
    });
    let (center, mut display, place) = over.map_or((None, None, None), |(center, display, place)| (Some(center), display, place));
    let mut bounds = match center {
        Some(center) => Bounds::centered_at(center, content),
        None => Bounds::centered(None, content, cx),
    };
    if let Some((last_display, last)) = place.as_ref().and_then(|place| place.last) {
        (bounds, display) = (Bounds::new(last.origin, last.size.max(&content)), Some(last_display));
    }
    // The dialog may not fit where the UI is zoomed.
    let screen = display.and_then(|display| cx.find_display(display)).or_else(|| cx.primary_display());
    if let Some(screen) = &screen {
        jolt_ui::help_tooltip::fit_to_screen(&mut bounds, screen.visible_bounds());
    }
    // A fractional origin makes the window a pixel taller once macOS rounds its frame.
    bounds.origin = point(bounds.origin.x.round(), bounds.origin.y.round());
    let is_dialog = is_modal || floats();
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(title),
            appears_transparent: true,
            // The system places the window buttons and draws the title (`MacWindowTitleBar`).
            traffic_light_position: None,
        }),
        // `SettingsDialog`: the root pane's minimum size.
        window_min_size: Some(jolt_ui::dialog::least_on_screen(content, screen.as_deref())),
        display_id: display,
        // A dialog, unless its pin is off: a frame of its own then, with a minimize button.
        is_minimizable: !is_dialog,
        kind: if is_dialog { jolt_ui::owned_window::kind() } else { gpui::WindowKind::Normal },
        ..Default::default()
    };
    // `SettingsDialog` builds its content in `init`, before it enters the modality.
    let modal = if is_modal { jolt_ui::dialog::ModalGuard::new() } else { jolt_ui::dialog::ModalGuard::not_blocking() };
    let task = cx.open_window(options, move |window, cx| {
        jolt_ui::dialog::show_native_title(window);
        jolt_ui::owned_window::decorate_window_header(window, cx);
        let dialog = cx.new(|cx| SettingsDialog::new(place, is_modal, window, cx));
        let closing = dialog.downgrade();
        jolt_ui::window_header::on_close(window, cx, move |window, cx| closing.update(cx, |dialog, cx| dialog.close(window, cx)).is_err());
        modal.hold_for(&dialog, cx);
        if is_modal {
            jolt_ui::dialog::enter_modal(window, &dialog, cx);
        } else if let Some(owner) = front {
            jolt_ui::dialog::set_floating(owner, window, is_dialog, cx);
            let own = window.window_handle();
            cx.observe_release(&dialog, move |_, cx| jolt_ui::dialog::leave_modeless(own, cx)).detach();
        }
        dialog
    });
    cx.spawn(async move |cx| match task.await {
        Ok(handle) => cx.update(|cx| {
            // The tree has the focus when the dialog opens.
            handle
                .update(cx, |dialog, window, cx| {
                    dialog.focus_tree(window, cx);
                    dialog.apply_filter(filter, window, cx);
                })
                .ok();
            cx.set_global(OpenDialog(Some(handle)));
        }),
        Err(error) => log::error!("cannot open the Settings dialog: {error:#}"),
    })
    .detach();
}
pub use pages::{NextTab, TabOptions};

/// The worktree that the folder at `path` is, if it is one of another folder's. It is looked for on this computer only: a worktree on a
/// server counts as a project of its own here.
pub(crate) fn linked_worktree(path: &jolt_util::machine_path::MachinePath) -> Option<jolt_git::LinkedWorktree> {
    path.as_local().and_then(jolt_git::LinkedWorktree::at)
}
