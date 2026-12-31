//! What the program for servers does. It has a folder for itself, with:
//!
//! - `jolt-worker`: the program.
//! - `socket`: where the one that serves takes connections.
//! - `lock`: is locked for as long as that runs.
//! - `log`: what it says.
//! - `used`: is written each time that it starts. The folder is deleted once that is long ago.

pub mod connection;
pub mod service;

use std::io;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

fn folder(program: &Path) -> io::Result<&Path> {
    program.parent().ok_or_else(|| io::Error::other("the program has no folder"))
}

/// A socket's path may have about 100 bytes, which a home folder's can take up. So it is reached from its folder.
fn from_folder(folder: &Path) -> io::Result<&'static Path> {
    std::env::set_current_dir(folder)?;
    Ok(Path::new("socket"))
}

fn connect(folder: &Path) -> io::Result<UnixStream> {
    UnixStream::connect(from_folder(folder)?)
}

fn listen(folder: &Path) -> io::Result<UnixListener> {
    let socket = from_folder(folder)?;
    // Of one that was killed.
    drop(std::fs::remove_file(socket));
    UnixListener::bind(socket)
}
