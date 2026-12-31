// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/ide/CommandLineProcessor.kt
// - platform/platform-impl/bootstrap/src/com/intellij/idea/IdeStarter.kt

//! What Jolt opens: what its command line names, what another start of the program or the system's file manager asks for
//! while it runs, or else the last project.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::StreamExt as _;
use futures::channel::mpsc::{self, UnboundedReceiver};
use gpui::{App, AsyncApp};
use jolt_workbench::{ExternalPath, Origin, Showing};

use crate::instance::{Answer, Request, Requests};
use crate::{crash, updates};

/// The command line's options.
#[derive(Debug, Default, PartialEq)]
pub struct CommandLine {
    /// The crash dialog that waits for this Jolt's window ([`crash::WAITS`]).
    pub dialog: Option<OsString>,
    /// The paths are the projects that were open before ([`updates::REOPEN`]).
    pub reopens: bool,
    pub paths: Vec<ExternalPath>,
}

impl CommandLine {
    /// `CommandLineProcessor.parseArgs`, for a command line given in `folder`. A path that isn't in that folder can also be
    /// one in the project named before it.
    pub fn parse(arguments: &[OsString], folder: &Path) -> Self {
        let mut parsed = Self::default();
        let (mut line, mut column) = (None, None);
        let mut arguments = arguments.iter().peekable();
        if arguments.next_if(|argument| *argument == crash::WAITS).is_some() {
            parsed.dialog = arguments.next().cloned();
        }
        parsed.reopens = arguments.next_if(|argument| *argument == updates::REOPEN).is_some();
        let number = |argument: Option<&OsString>| argument.and_then(|number| number.to_str()?.parse::<usize>().ok());
        while let Some(argument) = arguments.next() {
            match argument.to_str() {
                Some("--line" | "-l") => line = number(arguments.next()),
                Some("--column" | "-c") => column = number(arguments.next()),
                // The default, which IntelliJ has an option for as well.
                Some("--project" | "-p") => {}
                _ => {
                    let mut path = folder.join(argument);
                    let project = parsed.paths.iter().rev().map(|path| &path.path).find(|path| path.is_dir());
                    if let Some(in_project) = project.map(|project| project.join(argument))
                        && !path.exists()
                        && in_project.exists()
                    {
                        path = in_project;
                    }
                    parsed.paths.push(ExternalPath { path, line: line.take(), column: column.take().unwrap_or(0) });
                }
            }
        }
        parsed
    }

    /// The same for a Jolt that isn't started in `folder`. Without a path it is `folder`, if someone chose it.
    #[cfg(target_os = "macos")]
    pub fn absolute(&self, folder: &Path) -> Vec<OsString> {
        let mut arguments = Vec::new();
        for ExternalPath { path, line, column } in &self.paths {
            if let Some(line) = line {
                arguments.extend(["--line".into(), line.to_string().into()]);
            }
            if *column > 0 {
                arguments.extend(["--column".into(), column.to_string().into()]);
            }
            arguments.push(path.into());
        }
        if arguments.is_empty() {
            arguments.extend(crate::start::chosen(folder).map(OsString::from));
        }
        arguments
    }
}

/// `file:` addresses from the system, as paths.
fn paths(urls: &[String]) -> Vec<ExternalPath> {
    let path = |url: &String| {
        let path = url.strip_prefix("file://")?;
        // The host may be named.
        let path: Vec<u8> = percent_encoding::percent_decode_str(&path[path.find('/')?..]).collect();
        #[cfg(unix)]
        let path: OsString = std::os::unix::ffi::OsStringExt::from_vec(path);
        #[cfg(not(unix))]
        let path = String::from_utf8(path).ok()?;
        Some(ExternalPath::from(PathBuf::from(path)))
    };
    urls.iter().filter_map(path).collect()
}

/// What the system's file manager opens with Jolt (`MacOSApplicationProvider`'s open file handler). Call it before the
/// application runs: macOS tells what it was started with before it has started.
pub fn listen(application: &gpui::Application) -> UnboundedReceiver<Vec<String>> {
    let (sender, urls) = mpsc::unbounded();
    application.on_open_urls(move |urls| {
        let _ = sender.unbounded_send(urls);
    });
    urls
}

/// Opens what Jolt was started for, or else the last project (`IdeStarter.openProjectIfNeeded`), and from then on what
/// others ask for.
pub fn start(command_line: CommandLine, mut urls: UnboundedReceiver<Vec<String>>, requests: Option<Requests>, focus: bool, cx: &mut App) {
    let CommandLine { reopens, paths: named, .. } = command_line;
    let mut from_system = Vec::new();
    while let Ok(urls) = urls.try_recv() {
        from_system.extend(paths(&urls));
    }
    let (reopened, mut named) = if reopens { (named, Vec::new()) } else { (Vec::new(), named) };
    let last = crate::start::last(
        reopened.into_iter().map(|ExternalPath { path, .. }| dunce::canonicalize(&path).unwrap_or(path).into()).collect(),
    );
    // They are in the list whatever opens, and load once they are selected.
    jolt_workbench::restore_projects(last.clone(), cx);
    if !reopens && named.is_empty() {
        named.extend(std::env::current_dir().ok().and_then(|folder| crate::start::chosen(&folder)).map(ExternalPath::from));
    }
    if !from_system.is_empty() {
        open(from_system, Origin::FileManager, focus, cx);
    } else if !named.is_empty() {
        open(named, Origin::CommandLine, focus, cx);
    } else if let Some(front) = last.front {
        jolt_workbench::open_project(front, if focus { Showing::Active } else { Showing::InFront }, |_, _, _| {}, cx);
    } else {
        // Where IntelliJ shows its welcome screen.
        jolt_workbench::show_window(focus, cx);
    }

    cx.spawn(async move |cx| {
        while let Some(urls) = urls.next().await {
            settled(cx).await;
            let paths = paths(&urls);
            if !paths.is_empty() {
                cx.update(|cx| open(paths, Origin::FileManager, focus, cx));
            }
        }
    })
    .detach();
    if let Some(mut requests) = requests {
        cx.spawn(async move |cx| {
            while let Some(request) = requests.next().await {
                settled(cx).await;
                cx.update(|cx| answer(request, focus, cx));
            }
        })
        .detach();
    }
}

/// Waits for the projects that are about to open, so that none opens twice.
async fn settled(cx: &mut AsyncApp) {
    while cx.update(|cx| jolt_workbench::is_opening(cx)) {
        cx.background_executor().timer(Duration::from_millis(50)).await;
    }
}

/// Opens `paths`, and tells the user what is wrong with them if something is. Returns that text too.
fn open(paths: Vec<ExternalPath>, origin: Origin, focus: bool, cx: &mut App) -> Option<String> {
    let error = jolt_workbench::open_external(paths, origin, focus, cx).err()?;
    log::warn!("{error}");
    jolt_workbench::show_error(error.clone(), cx);
    Some(error)
}

/// `CommandLineProcessor.processExternalCommandLine`.
fn answer(request: Request, focus: bool, cx: &mut App) {
    log::info!("another start of the program in {}: {}", request.folder.display(), listed(&request.arguments));
    let CommandLine { dialog, mut paths, .. } = CommandLine::parse(&request.arguments, &request.folder);
    if paths.is_empty() {
        paths.extend(crate::start::chosen(&request.folder).map(ExternalPath::from));
    }
    // Before a project's window comes to the front: on Windows, this brings up the window that was active last.
    if focus {
        cx.activate(true);
    }
    let error = if paths.is_empty() {
        if focus && !jolt_workbench::show_last_project(cx) {
            log::info!("there is no project's window to show");
        }
        None
    } else {
        open(paths, Origin::CommandLine, focus, cx)
    };
    if let Some(dialog) = dialog {
        crash::tell_window(&dialog, cx);
    }
    request.answer(error.map_or_else(Answer::default, |message| Answer { code: 1, message }));
}

fn listed(arguments: &[OsString]) -> String {
    let arguments: Vec<_> = arguments.iter().map(|argument| OsStr::to_string_lossy(argument)).collect();
    if arguments.is_empty() { "no arguments".into() } else { arguments.join(" ") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(arguments: &[&str], folder: &Path) -> CommandLine {
        CommandLine::parse(&arguments.iter().map(OsString::from).collect::<Vec<_>>(), folder)
    }

    #[test]
    fn a_line_and_a_column_go_with_the_next_path() {
        let folder = Path::new("/some/where");
        let path = |name: &str, line, column| ExternalPath { path: folder.join(name), line, column };
        let paths = |arguments: &[&str]| parse(arguments, folder).paths;
        assert_eq!(paths(&["--line", "3", "--column", "2", "a b", "c"]), [path("a b", Some(3), 2), path("c", None, 0)]);
        assert_eq!(paths(&["-p", "-c", "x", "-l", "7", "a"]), [path("a", Some(7), 0)]);
        assert_eq!(paths(&["a", "-l"]), [path("a", None, 0)]);
        assert!(paths(&[]).is_empty());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_command_line_means_the_same_in_another_folder() {
        let parsed = parse(&["-l", "3", "-c", "2", "a b", "/c"], Path::new("/some"));
        assert_eq!(CommandLine::parse(&parsed.absolute(Path::new("/some")), Path::new("/")), parsed);
        assert_eq!(parse(&[], Path::new("/some")).absolute(Path::new("/some")), ["/some"]);
        assert!(parse(&[], Path::new("/")).absolute(Path::new("/")).is_empty());
    }

    #[test]
    fn jolt_starts_itself_with_options_of_its_own() {
        let parsed = parse(&[crash::WAITS, "12", updates::REOPEN, "/a", "/b"], Path::new("/"));
        assert_eq!((parsed.dialog, parsed.reopens, parsed.paths.len()), (Some("12".into()), true, 2));
        let parsed = parse(&[crash::WAITS, "12"], Path::new("/"));
        assert_eq!((parsed.dialog, parsed.reopens, parsed.paths.len()), (Some("12".into()), false, 0));
    }

    #[test]
    fn a_file_can_be_named_from_its_project() {
        let folder = std::env::temp_dir().join(format!("jolt-opening-{}", std::process::id()));
        let project = folder.join("project");
        std::fs::create_dir_all(&project).unwrap();
        for file in [folder.join("both"), project.join("both"), project.join("inner")] {
            std::fs::write(file, "").unwrap();
        }
        let paths = |arguments: &[&str]| parse(arguments, &folder).paths.into_iter().map(|path| path.path).collect::<Vec<_>>();
        assert_eq!(paths(&["project", "inner", "both"]), [project.clone(), project.join("inner"), folder.join("both")]);
        assert_eq!(paths(&["inner"]), [folder.join("inner")]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn addresses_of_files_are_paths() {
        let urls = ["file:///a%20b/%C3%A9", "file://localhost/c", "https://example.com/d", "file://"].map(String::from);
        assert_eq!(paths(&urls), [PathBuf::from("/a b/é"), PathBuf::from("/c")].map(ExternalPath::from));
    }
}
