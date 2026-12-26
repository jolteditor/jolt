//! Replacing the install on macOS and Linux: the new version is unpacked beside the old one, and the two change places.
//! Nothing writes to the files of a program that may still run, and there is a whole Jolt in place at any time.

use std::ffi::OsString;
use std::fs;
use std::io::{BufReader, Read as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use rustix::fs::{CWD, RenameFlags};
use rustix::io::Errno;
use semver::Version;
use serde::{Deserialize, Serialize};

use crate::feed::Update;
use crate::install::{Install, Updates};
use crate::state::{State, remove};

/// Of the folders beside the install. Hidden, so that nobody takes the app in one for the installed one.
pub const PREFIX: &str = ".jolt-update-";
pub const PACKAGE_SUFFIX: &str = ".tar.gz";
/// macOS looks through a program that it has not seen before.
const LONGEST_ANSWER: Duration = Duration::from_secs(60);

#[derive(Serialize, Deserialize)]
pub struct Step {
    /// The new version, and once they have changed places the old one. In a folder of its own beside the install.
    other: PathBuf,
}

impl Step {
    pub fn prepare(install: &Install, package: &Path, update: &Update, _: &State) -> Result<Self> {
        crate::download::check(package, &update.file)?;
        let parent = install.root.parent().context("no folder")?;
        // On the same volume, so that it can be moved.
        let folder = tempfile::Builder::new().prefix(&prefix(install)?).tempdir_in(parent).context("Cannot unpack the update")?;
        let reader = flate2::read::GzDecoder::new(BufReader::new(fs::File::open(package)?));
        tar::Archive::new(reader).unpack(folder.path()).context("Cannot unpack the update")?;
        let entries: Vec<_> = fs::read_dir(folder.path())?.collect::<std::io::Result<_>>()?;
        let [entry] = &*entries else { bail!("The update has {} folders, not one", entries.len()) };
        let new = install.at(&entry.path());
        // One that doesn't update itself would never be replaced again.
        if Updates::of(&new.program()) != Updates::Itself(new.clone()) {
            bail!("The update is not one that Jolt can install");
        }
        check_version(&new.program(), &update.version)?;
        _ = folder.keep();
        Ok(Self { other: new.root })
    }

    /// Puts the new version in place, or leaves the old one there.
    pub fn apply(&self, root: &Path) -> Result<()> {
        exchange(&self.other, root).context("Cannot replace the old version")
    }

    pub fn undo(&self, root: &Path) -> Result<()> {
        exchange(&self.other, root).context("Cannot put the old version back")
    }

    pub fn clean_up(&self, install: &Install) -> Result<()> {
        let folder = self.other.parent().context("no folder")?;
        if !is_leftover(folder, install) {
            bail!("{} is not a folder of the updater", folder.display());
        }
        remove(folder)
    }
}

/// With the install's name, as another one in the same folder may have an update too. Not the name of what is in the
/// package: the user can call the install anything.
fn prefix(install: &Install) -> Result<OsString> {
    let mut prefix = OsString::from(PREFIX);
    prefix.push(install.root.file_name().context("no folder")?);
    prefix.push("-");
    Ok(prefix)
}

fn is_leftover(folder: &Path, install: &Install) -> bool {
    let (Some(name), Ok(prefix)) = (folder.file_name(), prefix(install)) else { return false };
    // What follows is random letters and digits. With more dashes, it is one of `jolt-nightly` and not of `jolt`.
    let random = name.as_encoded_bytes().strip_prefix(prefix.as_encoded_bytes());
    random.is_some_and(|random| random.iter().all(u8::is_ascii_alphanumeric)) && folder.parent() == install.root.parent()
}

/// Removes the folder of an update that was got ready and never installed.
pub fn remove_leftovers(install: &Install, _: &State) -> Result<()> {
    let Some(parent) = install.root.parent() else { return Ok(()) };
    for entry in fs::read_dir(parent)?.flatten() {
        let path = entry.path();
        if is_leftover(&path, install) && path.is_dir() {
            remove(&path)?;
        }
    }
    Ok(())
}

/// Whether the program runs here at all, and is the version that the feed told of. If not, it would be found out only
/// after Jolt has quit, or offered as an update again and again.
fn check_version(program: &Path, version: &Version) -> Result<()> {
    let mut command = Command::new(program);
    command.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = command.spawn().context("The new version does not run on this system")?;
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if start.elapsed() > LONGEST_ANSWER {
            _ = child.kill();
            _ = child.wait();
            bail!("The new version does not answer");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let mut answer = String::new();
    child.stdout.take().context("no output")?.read_to_string(&mut answer).ok();
    if !status.success() {
        bail!("The new version does not run on this system ({status})");
    }
    if answer.trim() != format!("Jolt {version}") {
        bail!("The update is {:?}, not Jolt {version}", answer.trim());
    }
    Ok(())
}

/// Makes two folders change places in one step, so that nothing can come in between.
fn exchange(one: &Path, other: &Path) -> Result<()> {
    match rustix::fs::renameat_with(CWD, one, CWD, other, RenameFlags::EXCHANGE) {
        // Some file systems, network ones among them, can't.
        Err(Errno::INVAL | Errno::NOSYS | Errno::NOTSUP) => exchange_in_steps(one, other),
        result => Ok(result?),
    }
}

fn exchange_in_steps(one: &Path, other: &Path) -> Result<()> {
    let aside = one.with_file_name("aside");
    fs::rename(other, &aside)?;
    if let Err(error) = fs::rename(one, other) {
        fs::rename(&aside, other).context("Cannot put the old version back")?;
        return Err(error.into());
    }
    fs::rename(&aside, one)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_change_places() {
        for exchange in [exchange, exchange_in_steps] {
            let folder = tempfile::tempdir().unwrap();
            let [one, other] = ["one", "other"].map(|name| folder.path().join(name));
            for path in [&one, &other] {
                fs::create_dir(path).unwrap();
                fs::write(path.join("name"), path.file_name().unwrap().as_encoded_bytes()).unwrap();
            }
            exchange(&one, &other).unwrap();
            assert_eq!(fs::read(one.join("name")).unwrap(), b"other");
            assert_eq!(fs::read(other.join("name")).unwrap(), b"one");
            assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 2);
            // Without the new version, the old one stays.
            fs::remove_dir_all(&one).unwrap();
            assert!(exchange(&one, &other).is_err());
            assert_eq!(fs::read(other.join("name")).unwrap(), b"one");
        }
    }
}
