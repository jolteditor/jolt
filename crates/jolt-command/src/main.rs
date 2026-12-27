//! The `jolt` command for terminals on Windows, which the installer puts into the `PATH`. A terminal neither waits for Jolt
//! itself, a program without a console, nor shows what it writes. This starts it, shows what it tells and ends with its
//! exit code, or once Jolt goes on by itself.
//!
//! The installer runs it to change the `PATH` too: a string in NSIS is too short for a long one, which would be cut off.

#[cfg(any(windows, test))]
mod path_list;

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    windows::main()
}

/// Elsewhere Jolt does this itself (`crates/jolt/src/terminal.rs`).
#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
mod windows;
