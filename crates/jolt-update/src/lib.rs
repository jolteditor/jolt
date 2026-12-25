//! Looks for new versions of Jolt and installs them; `docs/distribution.md` has the reasons.
//!
//! [`Updates::of_running`] tells who updates this install. If that is Jolt, an [`Updater`] looks at the [`feed`], downloads
//! the new version's package and gets it ready, all while Jolt is open. Then a copy of the running program, the [`helper`],
//! waits for Jolt to quit, puts the new version in place and starts it. If that one doesn't get as far as showing a window,
//! the helper puts the old version back.
//!
//! Everything here blocks, so call it away from the UI's thread.

mod download;
pub mod feed;
mod helper;
mod install;
#[cfg_attr(windows, path = "installer.rs")]
#[cfg_attr(not(windows), path = "folders.rs")]
mod replace;
mod state;

use std::ffi::OsString;
use std::fs::File;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use semver::Version;

pub use feed::{Channel, Source, Update};
pub use helper::run_if_asked;
pub use install::{Install, Updates};
pub use state::Outcome;

use state::{Running, State};

/// Updates the install that is running. Every Jolt has one from its start on, as it also tells others that this one runs.
pub struct Updater {
    install: Install,
    version: Version,
    source: Option<Source>,
    state: State,
    running: Running,
}

/// A new version's package, downloaded and checked. As long as it is there, nothing else updates or cleans up the install.
pub struct Package {
    pub version: Version,
    path: PathBuf,
    lock: File,
}

/// A new version that only needs Jolt to quit. What it takes is removed by a later [`Updater::clean_up`] if it never does.
pub struct Ready {
    pub version: Version,
    lock: File,
    plan: helper::Plan,
}

impl Updater {
    /// For the `install` that runs with this `version`. The `caches` folder is Jolt's own, for what can be downloaded again.
    /// Without a `source` it finds no updates, but still tells the helper that the version works.
    pub fn new(install: Install, version: Version, source: Option<Source>, caches: PathBuf) -> Result<Self> {
        let state = State::of(&install, caches)?;
        let running = Running::register(&state)?;
        Ok(Self { install, version, source, state, running })
    }

    fn source(&self) -> Result<&Source> {
        self.source.as_ref().context("This build does not know where to look for updates")
    }

    /// The version to update to, if there is one for this system that has not failed here already.
    pub fn check(&self) -> Result<Option<Update>> {
        let source = self.source()?;
        let update = source.read(&download::feed(source, &self.version)?, &self.version)?;
        Ok(update.filter(|update| {
            let broken = self.state.broken().as_ref() == Some(&update.version);
            if broken {
                log::info!("Jolt {} is out, but did not start here", update.version);
            }
            !broken
        }))
    }

    /// Gets the package of `update`. `progress` hears how many of its bytes are there.
    pub fn download(&self, update: &Update, progress: impl FnMut(u64), cancelled: &AtomicBool) -> Result<Package> {
        // Better to know before the download than after.
        self.install.check_writable()?;
        // Another Jolt may just be cleaning up, as each does after its start.
        let lock = self.lock(Duration::from_secs(1))?;
        let path = self.state.package(&update.version);
        download::package(self.source()?, update, &path, &self.version, progress, cancelled)?;
        Ok(Package { version: update.version.clone(), path, lock })
    }

    /// Does all of the update that can be done, and can fail, while Jolt is still open.
    pub fn prepare(&self, package: Package, update: &Update) -> Result<Ready> {
        let Package { version, path, lock } = package;
        // Of an update that was got ready before and not installed.
        helper::clean_up(&self.install, &self.state)?;
        let step = replace::Step::prepare(&self.install, &path, update, &self.state)?;
        let plan = helper::Plan::new(&self.install, &self.version, &version, step, &self.state);
        Ok(Ready { version, lock, plan })
    }

    /// Whether a Jolt of this install runs other than this one: the update has to wait for it.
    pub fn others_run(&self) -> Result<bool> {
        self.running.others()
    }

    /// Starts the helper, which waits for this Jolt to quit: do that right away. The new version, or this one again if the
    /// update fails, gets `arguments`.
    pub fn install(&self, ready: Ready, arguments: Vec<OsString>) -> Result<()> {
        if self.others_run()? {
            bail!("Another Jolt is still open");
        }
        ready.plan.start(arguments, &self.state).context("Cannot start the update")?;
        // The helper takes it over once this process has ended, however long that takes.
        std::mem::forget(ready.lock);
        Ok(())
    }

    /// Tells the helper that this version works, once a window shows. Without a helper waiting nothing happens.
    pub fn report_started(&self) -> Result<()> {
        self.state.report_started()
    }

    /// How the update went that ended with this start, the first time it is asked.
    pub fn take_outcome(&self) -> Option<Outcome> {
        self.state.take_outcome()
    }

    /// Removes what an earlier update left. Fails while there is one under way, in this Jolt or another.
    pub fn clean_up(&self) -> Result<()> {
        let _lock = self.lock(Duration::ZERO)?;
        helper::clean_up(&self.install, &self.state)
    }

    fn lock(&self, longest: Duration) -> Result<File> {
        self.state.wait_for_lock(helper::LOCK, longest)?.context("Another update is under way")
    }
}
