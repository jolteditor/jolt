//! Jolt: `jolt [project] [[--line N] [--column N] file]...` opens the project and the files, like IntelliJ's command-line
//! launcher, in the Jolt that runs already if there is one (see `opening`). `jolt --version` tells the version.

// Without it, Windows opens a console window beside Jolt's. Development builds keep it for the log.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod about;
mod crash;
#[cfg(feature = "debug-port")]
mod debug_port;
mod instance;
mod log_file;
mod menus;
mod opening;
#[cfg(test)]
mod random_input;
#[cfg(test)]
mod several_projects;
mod start;
mod system;
mod terminal;
mod update_window;
mod updates;

use std::process::ExitCode;

use gpui::App;
use jolt_platform as platform;

fn main() -> ExitCode {
    // `ssh` has this program ask the user.
    if let Some(code) = jolt_remote::answer_ssh() {
        return code;
    }
    // Each terminal has its own process, which also runs this program.
    if let Some(code) = jolt_worker::run_terminal_if_asked() {
        return code;
    }
    // A copy of this program installs updates.
    if let Some(code) = jolt_update::run_if_asked() {
        return code;
    }
    if std::env::args_os().nth(1).is_some_and(|argument| argument == "--version") {
        println!("Jolt {}", updates::VERSION);
        return ExitCode::SUCCESS;
    }
    if updates::is_canary() {
        jolt_settings::use_canary_folders();
    }
    if jolt_update::window::is_asked_to_show() {
        update_window::show();
        return ExitCode::SUCCESS;
    }
    if crash::is_asked_to_show() {
        log_file::init_console();
        return crash::show();
    }
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let folder = std::env::current_dir().unwrap_or_default();
    let command_line = opening::CommandLine::parse(&arguments, &folder);
    let waiting = terminal::Waiting::find();
    #[cfg(unix)]
    if waiting.is_none()
        && let Some(code) = terminal::hand_over(&command_line, &folder)
    {
        return code;
    }
    // Those that the debug port controls run beside each other, with the same folders.
    let is_alone =
        cfg!(feature = "debug-port") && std::env::var_os("JOLT_DEBUG_SOCKET").is_some() && std::env::var_os("JOLT_HANDS_OVER").is_none();
    let started = if is_alone { None } else { Some(instance::lock_or_activate(&folder, &arguments)) };
    let lock = match started {
        None => None,
        Some(Ok(instance::Start::First(lock))) => Some(lock),
        Some(Ok(instance::Start::Other(answer))) => {
            if !answer.message.is_empty() {
                eprintln!("{}", answer.message);
            }
            return ExitCode::from(answer.code);
        }
        Some(Ok(instance::Start::Stuck { process })) => {
            let message = instance::still_running(process);
            eprintln!("{message}");
            if waiting.is_none() {
                tell_start_failed(message);
            }
            return ExitCode::FAILURE;
        }
        // Better two of them than none.
        Some(Err(error)) => {
            eprintln!("cannot tell whether {} is running: {error}", updates::product());
            None
        }
    };
    if let Some(command) = waiting {
        command.let_go();
    }
    log_file::init();
    crash::watch();

    // The shell's environment, for the programs run later: reading it takes a while.
    jolt_env::load();

    // The lock stays until the process ends, so that another Jolt starts only once this one has saved everything.
    let (_lock, mut listening, requests) =
        lock.map_or((None, None, None), |lock| (Some(lock.file), Some(lock.listening), Some(lock.requests)));
    let application = application();
    let urls = opening::listen(&application);
    application.run(move |cx: &mut App| {
        init_ui(cx);
        cx.observe_global::<jolt_workbench::OpenProjects>(crash::remember_projects).detach();
        cx.on_app_quit(move |_| {
            crash::quitting();
            drop(listening.take());
            log_file::end();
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

        // Not by itself, as gpui does on Windows and Linux: a project may be about to open while there is no window.
        cx.set_quit_mode(gpui::QuitMode::Explicit);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() && !jolt_workbench::is_opening(cx) {
                jolt_workbench::quit_without_window(cx);
            }
        })
        .detach();

        let focus = takes_focus();
        let dialog = command_line.dialog.clone();
        opening::start(command_line, urls, requests, focus, cx);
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

/// `StartupErrorReporter.showError`: a dialog without a frame.
fn tell_start_failed(message: String) {
    application().run(move |cx: &mut App| {
        init_ui(cx);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let options = jolt_ui::alert_dialog::AlertOptions {
            // `bootstrap.error.title.start.failed`.
            title: "Start Failed".into(),
            message: message.into(),
            options: vec!["OK".into()],
            default: 0,
            icon: jolt_ui::alert_dialog::AlertIcon::Error,
            do_not_ask: None,
            help: None,
        };
        jolt_ui::alert_dialog::AlertDialog::show_over(options, None, |_, _, _| {}, cx);
        #[cfg(feature = "debug-port")]
        debug_port::start(cx);
        if takes_focus() {
            cx.activate(true);
        }
    });
}

/// Development restarts can leave the current application in front.
fn takes_focus() -> bool {
    !(cfg!(feature = "debug-port") && std::env::var("JOLT_BACKGROUND").as_deref() == Ok("1"))
}

/// gpui on its platform, laying UI text out with IntelliJ's integer metrics (`platform`).
fn application() -> gpui::Application {
    application_in_dock(true)
}

/// One that isn't `in_dock` has no place in macOS's Dock.
fn application_in_dock(in_dock: bool) -> gpui::Application {
    let options = platform::PlatformOptions {
        app_id: updates::app_id(),
        // As the runtime IntelliJ runs on places them (`WindowDecorations.CustomTitleBar`) whatever the title bar's height. The
        // system's own distance differs between its versions.
        window_button_spacing: Some(jolt_workbench::WINDOW_BUTTON_SPACING),
        // For pictures of what only an active window shows, without taking the focus.
        always_active: cfg!(feature = "debug-port") && std::env::var_os("JOLT_ALWAYS_ACTIVE").is_some(),
        isolated: false,
    };
    let system = gpui_platform::current_platform(false);
    // Too late once it runs: the Dock would show the program for a moment.
    #[cfg(target_os = "macos")]
    if !in_dock {
        system.set_activation_policy(gpui::ActivationPolicy::Accessory);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = in_dock;
    gpui::Application::with_platform(std::rc::Rc::new(platform::JoltPlatform::new(system, options)))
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
    jolt_git::set_executable((!executable.is_empty()).then(|| std::path::PathBuf::from(executable)));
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
