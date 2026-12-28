//! Replacing the install on Windows. The new version's installer writes the files into a folder while Jolt is open, as that
//! takes long: virus scanners look through each. Then they are moved over the old ones, and the installer does the rest. So the
//! list of installed programs, by which winget goes, has the new version too.

use std::fs;
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};

use crate::feed::{File, Update};
use crate::install::Install;
use crate::state::{State, remove};

pub const PREFIX: &str = ".jolt-update-";
pub const PACKAGE_SUFFIX: &str = ".exe";
/// The new version's folder, in the install's: files can't be moved from one volume to another.
const NEW: &str = ".update";
/// The system, or a virus scanner, may hold a program's file for a while after it has ended.
const LONGEST_HOLD: Duration = Duration::from_secs(30);

#[derive(Serialize, Deserialize)]
pub struct Step {
    installer: PathBuf,
    file: File,
    program: PathBuf,
    /// A copy of the old version.
    backup: PathBuf,
}

impl Step {
    pub fn prepare(install: &Install, package: &Path, update: &Update, state: &State) -> Result<Self> {
        crate::download::check(package, &update.file)?;
        let backup = state.path("backup");
        remove(&backup)?;
        copy_folder(&install.root, &backup).context("Cannot keep a copy of the old version")?;
        let new = install.at(&install.root.join(NEW));
        // Running it once has it looked through, which counts for the file at its later place too.
        let unpacked = run(package, "/UNPACK", &new.root).and_then(|()| crate::helper::check_new(&new, &update.version));
        if unpacked.is_err() {
            _ = remove(&new.root);
        }
        unpacked?;
        Ok(Self { installer: package.to_owned(), file: update.file.clone(), program: install.program.clone(), backup })
    }

    /// Puts the new version in place, or leaves the old one there.
    pub fn apply(&self, root: &Path, note: &dyn Fn(&str)) -> Result<()> {
        crate::download::check(&self.installer, &self.file)?;
        self.install(root, note).inspect_err(|_| {
            _ = self.undo(root);
        })
    }

    fn install(&self, root: &Path, note: &dyn Fn(&str)) -> Result<()> {
        // A file that is in use can't be replaced.
        retry(|| fs::OpenOptions::new().write(true).open(root.join(&self.program)).map(drop)).context("Jolt is still in use")?;
        note("Jolt's file is free");
        move_files(&root.join(NEW), root)?;
        note("the files are in place");
        run(&self.installer, "/PLACED", root)
    }

    /// The files that only the new version has stay, which does no harm.
    pub fn undo(&self, root: &Path) -> Result<()> {
        copy_folder(&self.backup, root).context("Cannot put the old version back")
    }

    pub fn clean_up(&self, install: &Install) -> Result<()> {
        remove(&install.root.join(NEW))?;
        remove(&self.backup)
    }
}

/// Removes what is left of an update that was got ready and never installed.
pub fn remove_leftovers(install: &Install, state: &State) -> Result<()> {
    remove(&install.root.join(NEW))?;
    remove(&state.path("backup"))
}

/// Runs the installer for one of its two parts, which windows.nsi describes.
fn run(installer: &Path, part: &str, folder: &Path) -> Result<()> {
    let mut command = Command::new(installer);
    // NSIS's options: without questions, and the folder, which has to come last and without quotes.
    command.args(["/S", part]).raw_arg(format!("/D={}", folder.display()));
    let status = retry(|| command.status()).context("Cannot start the installer")?;
    if !status.success() {
        bail!("The installer failed ({status})");
    }
    Ok(())
}

/// Moves files over those with the same names, each in one step.
fn move_files(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            move_files(&entry.path(), &target)?;
        } else {
            retry(|| fs::rename(entry.path(), &target)).with_context(|| format!("Cannot replace {}", target.display()))?;
        }
    }
    Ok(())
}

fn copy_folder(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_folder(&entry.path(), &target)?;
        } else {
            retry(|| fs::copy(entry.path(), &target)).with_context(|| format!("Cannot write {}", target.display()))?;
        }
    }
    Ok(())
}

fn retry<T>(mut action: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let start = Instant::now();
    loop {
        match action() {
            Err(error) if is_held(&error) && start.elapsed() < LONGEST_HOLD => std::thread::sleep(Duration::from_millis(100)),
            result => return result,
        }
    }
}

fn is_held(error: &std::io::Error) -> bool {
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    matches!(error.raw_os_error(), Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION))
}
