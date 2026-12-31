// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/terminal/src/org/jetbrains/plugins/terminal/TerminalProjectOptionsProvider.kt (findDefaultShellPath)
// - plugins/terminal/src/org/jetbrains/plugins/terminal/runner/LocalOptionsConfigurer.java
// - plugins/terminal/src/org/jetbrains/plugins/terminal/runner/LocalShellIntegrationInjector.java
// - plugins/terminal/src/org/jetbrains/plugins/terminal/runner/LocalTerminalStartCommandBuilder.java
// - plugins/terminal/src/org/jetbrains/plugins/terminal/util/TerminalEnvironment.kt

//! The command and environment of the user's shell.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{fs, io};

/// `LocalOptionsConfigurer` and the emulator use the same value.
pub const TERM: &str = "xterm-256color";

/// Variables of the terminal that Jolt was started from, which describe that one.
const OF_OTHER_TERMINALS: [&str; 4] = ["TERM_PROGRAM_VERSION", "TMUX", "TMUX_PANE", "VTE_VERSION"];

/// The scripts of the shell integration. They run after the user's own and mark prompts and commands in the output.
const SCRIPTS: [(&str, &str); 8] = [
    ("zsh/.zshenv", include_str!("../../shell/zsh/.zshenv")),
    ("zsh/.zprofile", include_str!("../../shell/zsh/.zprofile")),
    ("zsh/.zshrc", include_str!("../../shell/zsh/.zshrc")),
    ("zsh/.zlogin", include_str!("../../shell/zsh/.zlogin")),
    ("zsh/source-original.zsh", include_str!("../../shell/zsh/source-original.zsh")),
    ("zsh/integration.zsh", include_str!("../../shell/zsh/integration.zsh")),
    ("bash/integration.bash", include_str!("../../shell/bash/integration.bash")),
    ("bash/blocks.bash", include_str!("../../shell/bash/blocks.bash")),
];

/// `scripts` is where the shell integration is written to.
pub fn command(folder: &Path, id: &str, scripts: &Path) -> Command {
    let shell = default_shell();
    let mut command = Command::new(&shell);
    // `convertShellPathToCommand`. On macOS, terminals start login shells. The worker already has the environment of one elsewhere.
    let name = shell.file_name().unwrap_or_default();
    // `sh` is bash on macOS.
    let is_bash = name == "bash" || cfg!(target_os = "macos") && name == "sh";
    let is_login = cfg!(target_os = "macos");
    let scripts = if is_bash || name == "zsh" { write_scripts(scripts) } else { None };
    match &scripts {
        // `--login` would ignore the file.
        Some(scripts) if is_bash => {
            command.arg("--rcfile").arg(scripts.join("bash/integration.bash"));
            if is_login {
                command.env("JOLT_LOGIN_SHELL", "1");
            }
        }
        _ if is_login && (is_bash || name == "zsh" || name == "fish") => drop(command.arg("--login")),
        _ => {}
    }
    if is_bash || name == "zsh" || name == "fish" {
        command.arg("-i");
    }
    if let Some(scripts) = scripts {
        if name == "zsh" {
            if let Some(original) = std::env::var_os("ZDOTDIR").filter(|folder| !folder.is_empty()) {
                command.env("JOLT_ORIGINAL_ZDOTDIR", original);
            }
            command.env("ZDOTDIR", scripts.join("zsh")).env("JOLT_ZSH_DIR", scripts.join("zsh"));
        }
        command.env("JOLT_SHELL_INTEGRATION", "1");
        // Fig, CodeWhisperer and Amazon Q start another shell inside this one, without these variables.
        command.env("FIG_TERM", "1").env("PROCESS_LAUNCHED_BY_CW", "1").env("PROCESS_LAUNCHED_BY_Q", "1");
    }
    // `getTerminalEnvironment`
    for variable in OF_OTHER_TERMINALS {
        command.env_remove(variable);
    }
    command.env("TERM", TERM).env("COLORTERM", "truecolor");
    command.env("TERMINAL_EMULATOR", "Jolt").env("TERM_PROGRAM", "Jolt").env("TERM_SESSION_ID", id);
    if cfg!(target_os = "macos") {
        command.env("LC_CTYPE", "UTF-8");
    }
    if let Some(folder) = working_directory(folder) {
        command.current_dir(folder);
    }
    command
}

/// Writes the scripts to a folder named after their contents, because other versions of Jolt can use theirs at the same time.
fn write_scripts(folder: &Path) -> Option<PathBuf> {
    // FNV-1a
    let bytes = SCRIPTS.iter().flat_map(|(name, text)| name.bytes().chain(text.bytes()));
    let hash = bytes.fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3));
    let folder = folder.join(format!("{hash:016x}"));
    let write = |name: &str, text: &str| -> io::Result<()> {
        let path = folder.join(name);
        if fs::read(&path).is_ok_and(|bytes| bytes == text.as_bytes()) {
            return Ok(());
        }
        fs::create_dir_all(path.parent().expect("a folder"))?;
        // Another terminal can read it at the same time.
        let new = path.with_extension(format!("{}.new", std::process::id()));
        fs::write(&new, text)?;
        fs::rename(&new, &path)
    };
    match SCRIPTS.iter().try_for_each(|(name, text)| write(name, text)) {
        Ok(()) => Some(folder),
        Err(error) => {
            log::warn!("The shell integration could not be written to {}: {error}", folder.display());
            None
        }
    }
}

/// `findDefaultShellPath`
fn default_shell() -> PathBuf {
    let shell = std::env::var_os("SHELL").map(PathBuf::from).filter(|shell| shell.exists());
    shell.unwrap_or_else(|| if Path::new("/bin/bash").exists() { "/bin/bash".into() } else { "/bin/sh".into() })
}

/// The folder, or its parent if it doesn't exist (`findValidWorkingDirectory`), or the home folder.
fn working_directory(folder: &Path) -> Option<PathBuf> {
    let valid = [Some(folder), folder.parent()].into_iter().flatten().find(|folder| folder.is_absolute() && folder.is_dir());
    valid.map(Path::to_path_buf).or_else(std::env::home_dir)
}
