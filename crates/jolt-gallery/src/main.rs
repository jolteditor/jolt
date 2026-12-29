//! The component gallery: what `jolt-ui` has, each component in its variants, in any theme.
//!
//! - `jolt-gallery [PAGE]`: opens the gallery, on a page (`jolt-gallery buttons`).
//! - `jolt-gallery --list`: the pages, and the modules of `jolt-ui` that each shows.
//! - `jolt-gallery --capture FOLDER [PAGE...] [--theme THEME]...`: saves a picture of every specimen in every state it has, and
//!   an `index.html` with them all. In the Islands themes, or those named; `--theme all` takes every theme.
//! - `jolt-gallery --inputs [PAGE...]`: prints which keys each specimen takes that can have the focus.
//!
//! `JOLT_THEME` picks the theme it opens with, and `JOLT_BACKGROUND=1` leaves the focus where it is, as they do for Jolt.

mod actions;
mod capture;
mod gallery;
mod inputs;
mod owner;
mod pages;
#[cfg(test)]
mod random_input;
mod source;
mod specimen;

use std::path::PathBuf;
use std::process::ExitCode;

use gpui::App;
use jolt_platform::{JoltPlatform, PlatformOptions};

const USAGE: &str =
    "usage: jolt-gallery [PAGE] | --list | --capture FOLDER [PAGE...] [--theme THEME|all]... [--simplified] | --inputs [PAGE...]";

#[derive(Default)]
struct Arguments {
    list: bool,
    inputs: bool,
    simplified: bool,
    capture: Option<PathBuf>,
    themes: Vec<String>,
    pages: Vec<String>,
}

fn arguments() -> Result<Arguments, String> {
    let mut read = Arguments::default();
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--list" => read.list = true,
            "--inputs" => read.inputs = true,
            "--simplified" => read.simplified = true,
            "--capture" => read.capture = Some(arguments.next().ok_or("--capture needs a folder")?.into()),
            "--theme" => read.themes.push(arguments.next().ok_or("--theme needs a theme's id")?),
            option if option.starts_with('-') => return Err(format!("unknown option {option}")),
            page if pages::find(page).is_some() => read.pages.push(argument),
            page => return Err(format!("no page {page}; --list has them")),
        }
    }
    let known = |theme: &str| theme == "all" || jolt_theme::find_bundled_theme(theme).is_some();
    if let Some(theme) = read.themes.iter().find(|theme| !known(theme)) {
        let ids = jolt_theme::BUNDLED_THEMES.iter().map(|theme| theme.id).collect::<Vec<_>>();
        return Err(format!("no theme {theme}; there are {}", ids.join(", ")));
    }
    Ok(read)
}

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let arguments = match arguments() {
        Ok(arguments) => arguments,
        Err(error) => {
            eprintln!("{error}\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    if arguments.list {
        for page in pages::PAGES {
            println!("{:<18} {} ({})", page.id, page.name, page.modules.iter().map(|module| module.name).collect::<Vec<_>>().join(", "));
        }
        return ExitCode::SUCCESS;
    }

    let simplified = arguments.simplified;
    let automatic = arguments.capture.is_some() || arguments.inputs;
    let options = PlatformOptions {
        app_id: "com.jolteditor.Gallery",
        window_button_spacing: None,
        // A capture run stays in the background, where nothing would draw as focused.
        always_active: automatic,
        isolated: automatic,
    };
    let platform = std::rc::Rc::new(JoltPlatform::new(gpui_platform::current_platform(false), options));
    gpui::Application::with_platform(platform).run(move |cx: &mut App| {
        let theme = std::env::var("JOLT_THEME").unwrap_or_else(|_| jolt_theme::default_theme_id(true).to_owned());
        if let Err(error) = jolt_ui::init(&theme, cx) {
            eprintln!("cannot load theme {theme:?}: {error}");
            jolt_ui::init(jolt_theme::default_theme_id(true), cx).expect("the default theme loads");
        }
        cx.set_global(jolt_ui::UiSettings { simplified, ..jolt_ui::UiSettings::get(cx) });
        // For the headers of dialogs on Windows and Linux.
        let icons: [&[u8]; 2] =
            [include_bytes!("../../../packaging/icon/jolt-24.png"), include_bytes!("../../../packaging/icon/jolt-48.png")];
        jolt_ui::window_header::init(icons, cx);
        for bind_keys in [
            jolt_ui::text_field::bind_keys,
            jolt_ui::tree::bind_keys,
            jolt_ui::table::bind_keys,
            jolt_ui::jb_list::bind_keys,
            jolt_ui::filter_component::bind_keys,
            jolt_ui::list_selection::bind_keys,
        ] {
            bind_keys(cx);
        }
        jolt_ui::speed_search::init(cx);
        actions::init(cx);
        match arguments.capture {
            None if arguments.inputs => inputs::run(arguments.pages, cx),
            Some(folder) => capture::run(folder, arguments.pages, arguments.themes, cx),
            None => {
                let window = gallery::open(arguments.pages.first().map(String::as_str), false, cx);
                cx.spawn(async move |cx| {
                    if let Err(error) = window.await {
                        eprintln!("cannot open the window: {error:#}");
                        cx.update(|cx| cx.quit());
                    }
                })
                .detach();
                cx.on_window_closed(|cx, _| {
                    if cx.windows().is_empty() {
                        cx.quit();
                    }
                })
                .detach();
                if !gallery::in_background() {
                    cx.activate(true);
                }
            }
        }
    });
    ExitCode::SUCCESS
}
