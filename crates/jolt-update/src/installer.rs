//! Replacing the install on Windows: the new version's installer runs over the old one, as it does when the user or winget
//! starts it. So the list of installed programs, by which winget goes, has the new version too.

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
        // The installer can't replace a file that is in use.
        retry(|| fs::OpenOptions::new().write(true).open(root.join(&self.program)).map(drop)).context("Jolt is still in use")?;
        note("Jolt's file is free");
        let mut command = Command::new(&self.installer);
        // NSIS's options: without questions, and the folder, which has to come last and without quotes.
        command.arg("/S").raw_arg(format!("/D={}", root.display()));
        let mut installer = retry(|| command.spawn()).context("Cannot start the installer")?;
        note("the installer runs");
        let status = installer.wait()?;
        if !status.success() {
            bail!("The installer failed ({status})");
        }
        if !root.join(&self.program).is_file() {
            bail!("The installer did not install Jolt");
        }
        Ok(())
    }

    /// The files that only the new version has stay, which does no harm.
    pub fn undo(&self, root: &Path) -> Result<()> {
        copy_folder(&self.backup, root).context("Cannot put the old version back")
    }

    pub fn clean_up(&self, _: &Install) -> Result<()> {
        remove(&self.backup)
    }
}

pub fn remove_leftovers(_: &Install, state: &State) -> Result<()> {
    remove(&state.path("backup"))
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
