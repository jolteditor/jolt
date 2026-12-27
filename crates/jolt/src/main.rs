//! Jolt: `jolt [project] [file...]` opens the project (see `start` for the default) and the
//! given files in it, like IntelliJ's command-line launcher. `jolt --version` tells the version.

// Without it, Windows opens a console window beside Jolt's. Development builds keep it for the log.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod crash;
#[cfg(feature = "debug-port")]
mod debug_port;
mod menus;
mod start;
mod updates;

use std::path::PathBuf;
use std::process::ExitCode;

use gpui::App;
use jolt_platform as platform;

fn main() -> ExitCode {
    // A copy of this program installs updates.
    if let Some(code) = jolt_update::run_if_asked() {
        return code;
    }
    if std::env::args_os().nth(1).is_some_and(|argument| argument == "--version") {
        println!("Jolt {}", updates::VERSION);
        return ExitCode::SUCCESS;
    }
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    if updates::is_canary() {
        jolt_settings::use_canary_folders();
    }
    if let Some(code) = crash::show_if_asked() {
        return code;
    }
    crash::watch();

    // The shell's environment, for the programs run later: reading it takes a while.
    jolt_env::load();

    let mut args = std::env::args_os().skip(1).map(PathBuf::from).peekable();
    let dialog = args.next_if(|argument| argument.as_os_str() == crash::WAITS).and_then(|_| args.next());
    let reopens = args.next_if(|argument| argument.as_os_str() == updates::REOPEN).is_some();
    let root = args.next().or_else(start::project).map(|root| dunce::canonicalize(&root).unwrap_or(root));
    // The files to open in the project, or the other projects.
    let (projects, files) = if reopens { (args.collect(), Vec::new()) } else { (Vec::new(), args.collect::<Vec<_>>()) };
    let files: Vec<PathBuf> = files.into_iter().map(|file| root.as_ref().map_or(file.clone(), |root| root.join(file))).collect();

    application().run(move |cx: &mut App| {
        init_ui(cx);
        // By now, the projects of closed windows are gone too.
        cx.observe_new(|_: &mut jolt_workbench::Workbench, _, cx| cx.defer(crash::remember_projects)).detach();
        cx.on_window_closed(|cx, _| cx.defer(crash::remember_projects)).detach();
        cx.on_app_quit(|_| {
            crash::quitting();
            async {}
        })
        .detach();
        jolt_workbench::init(cx);
        jolt_settings::init(cx);
        // `MacUIUtil.hideCursor`: typing a character into an editor or a text field hides the
        // pointer until it moves; other keys don't.
        cx.set_cursor_hide_mode(gpui::CursorHideMode::OnTyping);
        menus::init(cx);
        sync_vcs_settings(cx);
        cx.observe_global::<jolt_settings::GitOptions>(sync_vcs_settings).detach();
        // The list of suggestions has its order in its own menu, and the documentation's when it shows.
        cx.observe_global::<jolt_editor::CompletionSettings>(|cx| jolt_settings::save(cx)).detach();
        cx.observe_global::<jolt_editor::CodeEditingSettings>(|cx| jolt_settings::save(cx)).detach();

        // Not by itself, as gpui does on Windows and Linux: between the question whether a project is trusted and the project's
        // window there is none.
        cx.set_quit_mode(gpui::QuitMode::Explicit);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() && !jolt_workbench::is_opening(cx) {
                cx.quit();
            }
        })
        .detach();

        // Development restarts can leave the current application in front.
        let focus = !(cfg!(feature = "debug-port") && std::env::var("JOLT_BACKGROUND").as_deref() == Ok("1"));
        let files = files.clone();
        let open_files = move |workbench: &mut jolt_workbench::Workbench, window: &mut gpui::Window, cx: &mut gpui::Context<_>| {
            for file in files {
                workbench.open_file(file, window, cx);
            }
        };
        match root.clone() {
            Some(root) => jolt_workbench::open_project(root, focus, open_files, cx),
            // Where IntelliJ shows its welcome screen.
            None => jolt_workbench::open_project_with_chooser(cx),
        }
        for project in &projects {
            jolt_workbench::open_project(project.clone(), false, |_, _, _| {}, cx);
        }
        updates::init(cx);
        if let Some(dialog) = &dialog {
            crash::tell_window(dialog, cx);
        }
        #[cfg(feature = "debug-port")]
        debug_port::start(cx);
        if focus {
            cx.activate(true);
        }
    });
    ExitCode::SUCCESS
}

/// gpui on its platform, laying UI text out with IntelliJ's integer metrics (`platform`).
fn application() -> gpui::Application {
    let options = platform::PlatformOptions {
        app_id: updates::app_id(),
        // As the runtime IntelliJ runs on places them (`WindowDecorations.CustomTitleBar`) whatever the title bar's height. The
        // system's own distance differs between its versions.
        window_button_spacing: Some(jolt_workbench::WINDOW_BUTTON_SPACING),
        always_active: false,
        isolated: false,
    };
    gpui::Application::with_platform(std::rc::Rc::new(platform::JoltPlatform::new(gpui_platform::current_platform(false), options)))
}

/// What every window needs.
fn init_ui(cx: &mut App) {
    // `JOLT_THEME` overrides the theme saved in the settings.
    let theme = std::env::var("JOLT_THEME")
        .ok()
        .or_else(jolt_settings::saved_theme)
        .unwrap_or_else(|| jolt_theme::default_theme_id(true).to_owned());
    if let Err(error) = jolt_ui::init(&theme, cx) {
        log::error!("cannot load theme {theme:?}: {error}");
        jolt_ui::init(jolt_theme::default_theme_id(true), cx).expect("the default theme loads");
    }
    jolt_ui::window_header::init(updates::window_icons(), cx);
    #[cfg(feature = "debug-port")]
    imitate_window_buttons(cx);
}

/// The workbench follows the Git settings: the Commit tool window shows the staging area when it
/// is enabled. Git runs the executable the settings name, or the one on the `PATH`.
fn sync_vcs_settings(cx: &mut App) {
    let options = cx.try_global::<jolt_settings::GitOptions>().cloned().unwrap_or_default();
    let executable = options.executable.trim();
    jolt_git::set_executable((!executable.is_empty()).then(|| PathBuf::from(executable)));
    cx.set_global(jolt_workbench::VcsSettings { staging_area: options.staging_area });
}

/// `JOLT_WINDOW_BUTTONS`: shows the window buttons of another system, `windows`, `gnome` or `kde`, for the last two also with
/// GNOME's setting for them (`gnome:close,minimize:`); with `none` the windows are those of a tiling window manager.
#[cfg(feature = "debug-port")]
fn imitate_window_buttons(cx: &mut App) {
    use jolt_ui::window_header::{Buttons, Look};
    let Ok(wanted) = std::env::var("JOLT_WINDOW_BUTTONS") else { return };
    let (look, setting) = wanted.split_once(':').unwrap_or((&wanted, ""));
    let look = match look {
        "none" => None,
        "windows" => Some(Look::Windows),
        "kde" => Some(Look::Kde),
        _ => Some(Look::Gnome),
    };
    jolt_ui::window_header::imitate(look, Buttons::parse(setting).unwrap_or_default(), cx);
}
