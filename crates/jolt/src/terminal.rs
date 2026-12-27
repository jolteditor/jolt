// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from
// platform/platform-impl/src/com/intellij/ide/actions/CreateLauncherScriptAction.java (`show_instructions`; the rest is new).

//! The `jolt` command in a terminal.
//!
//! Lets the terminal go that an installed Jolt is started from: the command tells what there is to tell and ends, while Jolt
//! runs by itself. On Windows, where Jolt has no console, another program does so (`crates/jolt-command`).
//!
//! A build from source stays in its terminal and writes its log there, and so does an installed one with `RUST_LOG`.

use std::path::{Path, PathBuf};

use gpui::App;
use jolt_ui::alert_dialog::{AlertDialog, AlertIcon, AlertOptions};

/// Set for a Jolt that such a command waits for.
const WAITED_FOR: &str = "JOLT_COMMAND";
/// What that Jolt writes last when it goes on by itself.
const GOES_ON: u8 = 0;

/// Does what the command line asks for in another process, if this one is a command in a terminal.
#[cfg(unix)]
pub fn hand_over(command_line: &crate::opening::CommandLine, folder: &std::path::Path) -> Option<std::process::ExitCode> {
    use std::io::IsTerminal as _;
    let in_terminal = std::io::stdin().is_terminal() || std::io::stdout().is_terminal() || std::io::stderr().is_terminal();
    let starts_itself = command_line.dialog.is_some() || command_line.reopens;
    let stays = !in_terminal
        || starts_itself
        || std::env::var_os("RUST_LOG").is_some()
        || jolt_update::Updates::of_running() == jolt_update::Updates::Unknown;
    if stays {
        return None;
    }
    let code = start(command_line, folder).unwrap_or_else(|error| {
        eprintln!("cannot start {}: {error}", crate::updates::product());
        1
    });
    Some(std::process::ExitCode::from(code))
}

/// macOS starts the app as from the Finder, so that it isn't the terminal's: what the terminal may do, such as reading the
/// Documents folder, has nothing to do with Jolt then.
#[cfg(target_os = "macos")]
fn start(command_line: &crate::opening::CommandLine, folder: &std::path::Path) -> std::io::Result<u8> {
    let arguments = command_line.absolute(folder);
    if let Some(answer) = crate::instance::activate(folder, &arguments) {
        if !answer.message.is_empty() {
            eprintln!("{}", answer.message);
        }
        return Ok(answer.code);
    }
    let program = std::env::current_exe().and_then(dunce::canonicalize)?;
    let app = program.ancestors().find(|folder| folder.extension().is_some_and(|extension| extension == "app"));
    let app = app.ok_or_else(|| std::io::Error::other("it is not in an app"))?;
    let status = std::process::Command::new("/usr/bin/open").arg("-a").arg(app).arg("--args").args(arguments).status()?;
    if status.success() {
        crate::instance::wait_until_running();
    }
    Ok(status.code().and_then(|code| u8::try_from(code).ok()).unwrap_or(1))
}

/// Elsewhere the program starts itself again, in a session of its own: closing the terminal doesn't end it, and a program that
/// it runs can't ask for a password there.
#[cfg(all(unix, not(target_os = "macos")))]
fn start(_: &crate::opening::CommandLine, _: &std::path::Path) -> std::io::Result<u8> {
    use std::io::{Read as _, Write as _};
    use std::os::unix::process::CommandExt as _;
    use std::process::{Command, Stdio};
    let (mut output, writer) = std::io::pipe()?;
    let mut command = Command::new(std::env::current_exe()?);
    command.args(std::env::args_os().skip(1)).env(WAITED_FOR, "1").stdin(Stdio::null()).stdout(writer.try_clone()?).stderr(writer);
    // SAFETY: setsid may be called between fork and exec.
    unsafe {
        command.pre_exec(|| if libc::setsid() == -1 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
    }
    let mut jolt = command.spawn()?;
    // It has the pipe's other end as well.
    drop(command);
    let mut buffer = [0; 4096];
    loop {
        let read = output.read(&mut buffer)?;
        let text = &buffer[..read];
        let end = text.iter().position(|byte| *byte == GOES_ON);
        std::io::stderr().write_all(&text[..end.unwrap_or(read)])?;
        if end.is_some() {
            return Ok(0);
        }
        if read == 0 {
            break;
        }
    }
    Ok(jolt.wait()?.code().and_then(|code| u8::try_from(code).ok()).unwrap_or(1))
}

/// The command that waits for this Jolt.
pub struct Waiting(());

impl Waiting {
    /// Whether there is one. Programs that Jolt starts aren't told. Call it before another thread runs.
    pub fn find() -> Option<Self> {
        std::env::var_os(WAITED_FOR)?;
        // SAFETY: there is no other thread.
        unsafe { std::env::remove_var(WAITED_FOR) };
        Some(Self(()))
    }

    /// Ends the command, as Jolt goes on by itself. Call it before another program starts, which would have what is closed here.
    pub fn let_go(self) {
        use std::io::Write as _;
        let _ = std::io::stderr().write_all(&[GOES_ON]);
        #[cfg(unix)]
        if let Ok(nothing) = std::fs::OpenOptions::new().write(true).open("/dev/null") {
            use std::os::fd::AsRawFd as _;
            for output in [libc::STDOUT_FILENO, libc::STDERR_FILENO] {
                // SAFETY: both are open.
                unsafe { libc::dup2(nothing.as_raw_fd(), output) };
            }
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::Foundation::CloseHandle;
            use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle};
            for output in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
                // SAFETY: the handles are this process's own, and nothing uses them afterwards: writing to none is allowed.
                unsafe {
                    let handle = GetStdHandle(output);
                    SetStdHandle(output, std::ptr::null_mut());
                    CloseHandle(handle);
                }
            }
        }
    }
}

/// `CreateLauncherScriptAction.showInstructions`: tells how to start Jolt in a terminal, or that the command is there.
pub fn show_instructions(cx: &mut App) {
    let message = |key: &str, arguments: &[&str], cx: &App| {
        jolt_ui::popup_menu::ActionTexts::message("messages.ApplicationBundle", key, arguments, cx).unwrap_or_default()
    };
    let command = crate::updates::command();
    let text = match find_command(command) {
        // After `cli.launcher.message.snap`.
        Ok(place) => format!("The '{command}' command is available in new terminals. It is in '{}'.", place.display()),
        Err((folder, name)) => {
            let key = if cfg!(windows) { "cli.launcher.message.windows" } else { "cli.launcher.message.unix" };
            let text = message(key, &[&folder.display().to_string(), &name, ""], cx);
            // Its second paragraph is a link to the online help.
            format!("{}</html>", text.split("<br><br>").next().unwrap_or_default())
        }
    };
    let options = AlertOptions {
        title: message("cli.launcher.message.title", &[], cx),
        message: text.into(),
        options: vec!["OK".into()],
        default: 0,
        icon: AlertIcon::Information,
        do_not_ask: None,
        help: None,
    };
    let frame = cx.active_window().and_then(|window| window.update(cx, |_, window, _| window.bounds()).ok());
    AlertDialog::show_over(options, frame, |_, _, _| {}, cx);
}

/// The folder in the `PATH` where `command` starts this Jolt, or else the folder to add and the command's name there.
fn find_command(command: &str) -> Result<PathBuf, (PathBuf, String)> {
    let program = std::env::current_exe().and_then(dunce::canonicalize).unwrap_or_default();
    let folder = program.parent().unwrap_or(&program);
    let (own, name) = if cfg!(target_os = "macos") {
        (folder.with_file_name("Resources").join("bin"), command.to_owned())
    } else if cfg!(windows) {
        (folder.join("bin"), format!("{command}.exe"))
    } else {
        // Where install.sh puts it.
        (std::env::home_dir().unwrap_or_default().join(".local/bin"), command.to_owned())
    };
    let target = if cfg!(windows) { own.join(&name) } else { program.clone() };
    let is_this = |file: &Path| dunce::canonicalize(file).is_ok_and(|file| file == target);
    if let Some(found) = folders_in_path().into_iter().find(|folder| is_this(&folder.join(&name))) {
        return Ok(found);
    }
    if is_this(&own.join(&name)) {
        return Err((own, name));
    }
    // A build from source.
    Err((folder.to_owned(), program.file_name().unwrap_or_default().to_string_lossy().into_owned()))
}

fn folders_in_path() -> Vec<PathBuf> {
    let variables = jolt_env::variables();
    let path = variables.iter().find(|(name, _)| name.eq_ignore_ascii_case("PATH")).map(|(_, path)| path.clone()).unwrap_or_default();
    #[cfg(windows)]
    let path = {
        // Jolt itself may have been started before the installer changed it.
        let mut both = path;
        both.push(";");
        both.push(user_path().unwrap_or_default());
        both
    };
    std::env::split_paths(&path).collect()
}

/// The user's own part of the `PATH`, for programs that start from now on.
#[cfg(windows)]
fn user_path() -> Option<std::ffi::OsString> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (key, name) = (wide("Environment"), wide("Path"));
    let mut text = vec![0u16; 32768];
    let mut bytes = (text.len() * 2) as u32;
    // SAFETY: the names end with a zero, and the buffer has as many bytes as it is told. It expands the variables in it.
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            text.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if code != 0 {
        return None;
    }
    let text = &text[..bytes as usize / 2];
    let end = text.iter().position(|unit| *unit == 0).unwrap_or(text.len());
    Some(std::os::windows::ffi::OsStringExt::from_wide(&text[..end]))
}
