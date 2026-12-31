// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - plugins/terminal/src/org/jetbrains/plugins/terminal/TerminalProjectOptionsProvider.kt (findDefaultShellPath)
// - plugins/terminal/src/org/jetbrains/plugins/terminal/runner/LocalOptionsConfigurer.java
// - plugins/terminal/src/org/jetbrains/plugins/terminal/runner/LocalTerminalStartCommandBuilder.java
// - plugins/terminal/src/org/jetbrains/plugins/terminal/util/TerminalEnvironment.kt

//! The command and environment of the user's shell.

use std::path::{Path, PathBuf};
use std::process::Command;

/// `LocalOptionsConfigurer` and the emulator use the same value.
pub const TERM: &str = "xterm-256color";

/// Variables of the terminal that Jolt was started from, which describe that one.
const OF_OTHER_TERMINALS: [&str; 4] = ["TERM_PROGRAM_VERSION", "TMUX", "TMUX_PANE", "VTE_VERSION"];

pub fn command(folder: &Path, id: &str) -> Command {
    let shell = default_shell();
    let mut command = Command::new(&shell);
    // `convertShellPathToCommand`. On macOS, terminals start login shells. The worker already has the environment of one elsewhere.
    let name = shell.file_name().unwrap_or_default();
    if ["bash", "zsh", "fish"].iter().any(|known| name == *known) || cfg!(target_os = "macos") && name == "sh" {
        if cfg!(target_os = "macos") {
            command.arg("--login");
        }
        command.arg("-i");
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
