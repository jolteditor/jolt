//! What the Jolts of an install and the helper tell each other, in a folder of the install's own.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use semver::Version;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::install::Install;

const POLL: Duration = Duration::from_millis(50);
/// How long a Jolt waits at its start for a helper that is just replacing it.
const LONGEST_START: Duration = Duration::from_secs(10);

/// How an update went.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub from: Version,
    pub to: Version,
    /// Why the version is still, or again, the old one.
    pub failure: Option<String>,
    /// Whether the user has read that already.
    #[serde(default)]
    pub told: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct State {
    pub folder: PathBuf,
}

impl State {
    /// Two installs, such as stable and canary, have nothing to do with each other.
    pub fn of(install: &Install, caches: PathBuf) -> Result<Self> {
        let hash = Sha256::digest(install.root.as_os_str().as_encoded_bytes());
        let folder = caches.join("updates").join(crate::download::hexadecimal(&hash[..8]));
        fs::create_dir_all(&folder).with_context(|| format!("Cannot make the folder {}", folder.display()))?;
        Ok(Self { folder })
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.folder.join(name)
    }

    pub fn package(&self, version: &Version) -> PathBuf {
        self.path("package").join(format!("jolt-{version}{}", crate::replace::PACKAGE_SUFFIX))
    }

    fn lock_file(&self, name: &str) -> Result<File> {
        let path = self.path(&format!("{name}.lock"));
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .with_context(|| format!("Cannot open {}", path.display()))
    }

    /// Nothing if another process has it. The system lets go of it when a process ends, however that happens.
    pub fn lock(&self, name: &str) -> Result<Option<File>> {
        let file = self.lock_file(name)?;
        Ok(locked(file.try_lock())?.then_some(file))
    }

    /// Waits until no Jolt of the install runs, and keeps new ones from starting.
    pub fn wait_for_exit(&self, longest: Duration) -> Result<File> {
        self.wait_for_lock(RUNNING, longest)?.context("Jolt was still open")
    }

    pub fn wait_for_lock(&self, name: &str, longest: Duration) -> Result<Option<File>> {
        let start = Instant::now();
        loop {
            let lock = self.lock(name)?;
            if lock.is_some() || start.elapsed() >= longest {
                return Ok(lock);
            }
            std::thread::sleep(POLL);
        }
    }

    /// Whether any Jolt of the install runs.
    pub fn is_running(&self) -> Result<bool> {
        Ok(self.lock(RUNNING)?.is_none())
    }

    pub fn write(&self, name: &str, value: &impl Serialize) -> Result<()> {
        // All of it or nothing, as the other side may be reading.
        let mut file = tempfile::NamedTempFile::new_in(&self.folder)?;
        serde_json::to_writer(&mut file, value)?;
        file.persist(self.path(name)).with_context(|| format!("Cannot write {name}"))?;
        Ok(())
    }

    fn read<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        serde_json::from_slice(&fs::read(self.path(name)).ok()?).ok()
    }

    /// The version that didn't start here.
    pub fn broken(&self) -> Option<Version> {
        self.read("broken.json")
    }

    pub fn set_broken(&self, version: &Version) -> Result<()> {
        self.write("broken.json", version)
    }

    pub fn set_outcome(&self, outcome: &Outcome) -> Result<()> {
        self.write("outcome.json", outcome)
    }

    pub fn take_outcome(&self) -> Option<Outcome> {
        let outcome = self.read("outcome.json")?;
        remove(&self.path("outcome.json")).ok()?;
        Some(outcome)
    }

    pub fn report_started(&self) -> Result<()> {
        if self.path(crate::helper::PLAN).exists() { self.write(STARTED, &()) } else { Ok(()) }
    }

    pub fn has_started(&self) -> bool {
        self.path(STARTED).exists()
    }

    pub fn forget_started(&self) -> Result<()> {
        remove(&self.path(STARTED))
    }
}

const RUNNING: &str = "running";
const STARTED: &str = "started";

/// Removes a file or a folder, if there is one.
pub fn remove(path: &Path) -> Result<()> {
    let result = match path.symlink_metadata() {
        Ok(data) if data.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(_) => return Ok(()),
    };
    result.with_context(|| format!("Cannot remove {}", path.display()))
}

fn locked(result: Result<(), TryLockError>) -> Result<bool> {
    match result {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(error).context("Cannot lock a file of the updater"),
    }
}

/// A lock that every Jolt of the install shares while it runs.
pub struct Running(File);

impl Running {
    pub fn register(state: &State) -> Result<Self> {
        let file = state.lock_file(RUNNING)?;
        let start = Instant::now();
        while !locked(file.try_lock_shared())? {
            if start.elapsed() > LONGEST_START {
                bail!("An update is being installed");
            }
            std::thread::sleep(POLL);
        }
        Ok(Self(file))
    }

    /// Whether another Jolt has the lock too.
    pub fn others(&self) -> Result<bool> {
        self.0.unlock()?;
        let alone = locked(self.0.try_lock())?;
        if alone {
            self.0.unlock()?;
        }
        self.0.lock_shared()?;
        Ok(!alone)
    }
}
