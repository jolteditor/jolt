// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/src/com/intellij/util/EnvironmentUtil.java
// - platform/platform-util-io/src/com/intellij/util/ShellEnvironmentReader.java
// - platform/platform-impl/bootstrap/src/com/intellij/platform/ide/bootstrap/startup.kt

//! The user's environment variables. macOS starts an app from the Finder or the Dock with hardly
//! any, so `PATH` lacks the user's tools. Then their login shell is asked for them.

pub mod resources;

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};

pub type Variables = HashMap<OsString, OsString>;

/// `DEFAULT_TIMEOUT_MILLIS`.
const TIMEOUT: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(10);
/// Tells the shell's startup files who runs them (`INTELLIJ_ENVIRONMENT_READER`).
const READER: &str = "JOLT_ENVIRONMENT_READER";
/// Oh My Zsh would ask whether to update.
const DISABLE_OMZ_AUTO_UPDATE: &str = "DISABLE_AUTO_UPDATE";

/// The variables to run the user's tools with (`EnvironmentUtil.getEnvironmentMap`). The first call
/// may run a shell and wait for it, so call it in the background.
pub fn variables() -> &'static Variables {
    static VARIABLES: OnceLock<Variables> = OnceLock::new();
    VARIABLES.get_or_init(|| {
        let own: Variables = std::env::vars_os().collect();
        if !should_load(cfg!(target_os = "macos"), own.get(OsStr::new("SHLVL")).map(OsString::as_os_str)) {
            return own;
        }
        let Some(shell) = own.get(OsStr::new("SHELL")).filter(|shell| !shell.is_empty()) else { return own };
        let start = Instant::now();
        match read(Path::new(shell), &own, TIMEOUT) {
            Ok(mut variables) => {
                // Without a locale, tools can't print anything but ASCII.
                if !["LANG", "LC_ALL", "LC_CTYPE"].iter().any(|name| variables.contains_key(OsStr::new(name))) {
                    variables.insert("LC_CTYPE".into(), "en_US.UTF-8".into());
                }
                log::info!("shell environment loaded in {:.1?} ({}, {} variables)", start.elapsed(), shell.display(), variables.len());
                variables
            }
            Err(error) => {
                log::warn!("can't get the shell environment: {error:#}");
                own
            }
        }
    })
}

/// The variables that the user's login shell gives its programs, for a program that was started without them.
pub fn of_login_shell() -> Variables {
    let own: Variables = std::env::vars_os().collect();
    let Some(shell) = own.get(OsStr::new("SHELL")).filter(|shell| !shell.is_empty()).cloned() else { return own };
    read(Path::new(&shell), &own, TIMEOUT).unwrap_or_else(|error| {
        log::warn!("can't get the shell environment: {error:#}");
        own
    })
}

/// Keeps a program for the terminal from opening one: Windows gives each its own window when Jolt, which has no console,
/// starts it.
pub fn without_console(command: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(command, CREATE_NO_WINDOW);
    }
    command
}

/// Ends a process at once. On Windows with all that it started, as in `WinProcessManager.kill`: Git's `git.exe` and npm's
/// scripts there only start another program, which would go on.
pub fn kill_tree(process: &mut Child) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        let id = process.id().to_string();
        let ended = without_console(Command::new("taskkill").args(["/f", "/pid", &id, "/t"])).output();
        if ended.is_ok_and(|output| output.status.success()) {
            return Ok(());
        }
    }
    process.kill()
}

/// Starts [`variables`]' first call, so that later ones need not wait.
pub fn load() {
    thread::spawn(variables);
}

/// `shouldLoadShellEnv`: an app started from a terminal has the variables already.
fn should_load(macos: bool, shell_level: Option<&OsStr>) -> bool {
    let level = shell_level.map(|level| level.to_str().and_then(|level| level.parse().ok()).unwrap_or(1));
    macos && level.is_none_or(|level: i32| level <= 0)
}

/// The arguments that make `shell` write its variables to `file` (`shellCommand`).
fn arguments(shell: &str, file: &Path) -> Vec<OsString> {
    let mut arguments: Vec<OsString> = Vec::new();
    // Csh and tcsh don't allow `-l` with other options.
    if !matches!(shell, "csh" | "tcsh") {
        arguments.push("-l".into());
    }
    // Fish has one configuration file, with conditions.
    if shell != "fish" {
        arguments.push("-i".into());
    }
    arguments.push("-c".into());
    let redirect = if shell == "nu" { "out>" } else { ">" };
    let mut command = OsString::from(format!("/usr/bin/env -0 {redirect} '"));
    command.push(file);
    command.push("'");
    arguments.push(command);
    arguments
}

/// `readEnvironment`.
fn read(shell: &Path, own: &Variables, timeout: Duration) -> Result<Variables> {
    let name = shell.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let folder = tempfile::Builder::new().prefix("jolt-shell-env").tempdir()?;
    let (data, log) = (folder.path().join("data"), folder.path().join("log"));
    let output = std::fs::File::create(&log)?;
    let mut command = Command::new(shell);
    command.args(arguments(&name, &data)).env(READER, "true");
    if name == "zsh" {
        command.env(DISABLE_OMZ_AUTO_UPDATE, "true");
    }
    let mut process =
        command.stdin(Stdio::null()).stdout(output.try_clone()?).stderr(output).spawn().with_context(|| shell.display().to_string())?;
    let status = wait(&mut process, timeout)?;
    let text = std::fs::read(&data).unwrap_or_default();
    if !status.success() || text.is_empty() {
        // The log's text may hold secrets, so it isn't logged.
        bail!("{} ended with {status} and wrote {} bytes", shell.display(), text.len());
    }
    let mut variables = parse(&text, own);
    variables.remove(OsStr::new(READER));
    if name == "zsh" {
        variables.remove(OsStr::new(DISABLE_OMZ_AUTO_UPDATE));
    }
    Ok(variables)
}

fn wait(process: &mut Child, timeout: Duration) -> Result<std::process::ExitStatus> {
    let start = Instant::now();
    loop {
        if let Some(status) = process.try_wait()? {
            return Ok(status);
        }
        if start.elapsed() >= timeout {
            let _ = process.kill();
            let _ = process.wait();
            bail!("the shell took more than {timeout:?}");
        }
        thread::sleep(POLL);
    }
}

/// `parseEnv`: the shell's own variables keep Jolt's values.
fn parse(text: &[u8], own: &Variables) -> Variables {
    let mut variables = Variables::new();
    for line in text.split(|byte| *byte == 0) {
        let Some(at) = line.iter().position(|byte| *byte == b'=').filter(|at| *at > 0) else { continue };
        let (name, value) = (os_string(&line[..at]), os_string(&line[at + 1..]));
        if !["_", "PWD", "SHLVL"].iter().any(|ignored| name == *ignored) {
            variables.insert(name, value);
        } else if let Some(value) = own.get(&name) {
            variables.insert(name, value.clone());
        }
    }
    variables
}

#[cfg(unix)]
fn os_string(bytes: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStrExt as _;
    OsStr::from_bytes(bytes).to_owned()
}

#[cfg(not(unix))]
fn os_string(bytes: &[u8]) -> OsString {
    String::from_utf8_lossy(bytes).into_owned().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminals_have_the_variables_already() {
        assert!(should_load(true, None));
        assert!(should_load(true, Some(OsStr::new("0"))));
        assert!(!should_load(true, Some(OsStr::new("1"))));
        assert!(!should_load(true, Some(OsStr::new("x"))));
        assert!(!should_load(false, None));
    }

    #[cfg(windows)]
    #[test]
    fn ends_what_a_process_started() {
        use std::io::Read as _;
        let mut command = Command::new("cmd");
        command.args(["/c", "ping -n 60 127.0.0.1"]).stdin(Stdio::null()).stdout(Stdio::piped());
        let (mut process, start) = (command.spawn().unwrap(), Instant::now());
        let mut output = process.stdout.take().unwrap();
        output.read_exact(&mut [0]).unwrap();
        kill_tree(&mut process).unwrap();
        process.wait().unwrap();
        // It ends with the last process that can write to it.
        output.read_to_end(&mut Vec::new()).unwrap();
        assert!(start.elapsed() < Duration::from_secs(40));
    }

    #[test]
    fn shells_get_their_options() {
        let arguments = |shell| arguments(shell, Path::new("/t/data")).join(OsStr::new(" ")).into_string().unwrap();
        assert_eq!(arguments("zsh"), "-l -i -c /usr/bin/env -0 > '/t/data'");
        assert_eq!(arguments("tcsh"), "-i -c /usr/bin/env -0 > '/t/data'");
        assert_eq!(arguments("fish"), "-l -c /usr/bin/env -0 > '/t/data'");
        assert_eq!(arguments("nu"), "-l -i -c /usr/bin/env -0 out> '/t/data'");
    }

    #[test]
    fn parses_values_with_line_breaks() {
        let own = Variables::from([("PWD".into(), "/own".into())]);
        let variables = parse(b"A=1\0B=x=y\nz\0PWD=/shell\0SHLVL=1\0=x\0", &own);
        assert_eq!(variables, Variables::from([("A".into(), "1".into()), ("B".into(), "x=y\nz".into()), ("PWD".into(), "/own".into())]));
    }

    #[cfg(unix)]
    #[test]
    fn reads_a_shell() {
        let variables = read(Path::new("/bin/sh"), &Variables::new(), TIMEOUT).unwrap();
        assert!(variables.contains_key(OsStr::new("PATH")));
        assert!(!variables.contains_key(OsStr::new(READER)));
        assert!(read(Path::new("/no/such/shell"), &Variables::new(), TIMEOUT).is_err());
    }
}
