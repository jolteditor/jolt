// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/platform-impl/src/com/intellij/openapi/updateSettings/impl/IdeUpdateWidgetState.kt
// - platform/platform-impl/update-checker/src/com/intellij/openapi/updateSettings/impl/UpdateChecker.kt
// - platform/platform-impl/update-checker/src/com/intellij/openapi/updateSettings/impl/UpdateCheckerService.java
// - platform/platform-impl/update-checker/src/com/intellij/openapi/updateSettings/impl/UpdateSettingsEntryPointActionProvider.java
// - platform/platform-impl/update-checker/src/com/intellij/openapi/updateSettings/impl/PlatformUpdateDialog.java (startPatchTask)

//! New versions of Jolt itself: when to look for one, and how far the one that was found is. The main toolbar's button, the
//! settings menu and the dialogs show it; `jolt_update` does the work.

pub(crate) mod dialog;
pub(crate) mod popup;

use std::ffi::OsString;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Result, anyhow};
use gpui::{App, AppContext as _, Context, Entity, Global, SharedString, Task};
use jolt_settings::UpdateOptions;
use jolt_update::{Channel, Ready, Update, Updater};
use jolt_util::machine_path::MachinePathBuf;

/// `CHECK_INTERVAL_MS`.
const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// A canary comes out with every change, so that a day is long for it.
const CANARY_CHECK_INTERVAL: Duration = Duration::from_secs(4 * 60 * 60);
/// `REMIND_LATER_TIMEOUT`, and where the time is kept.
const REMIND_LATER: Duration = Duration::from_secs(3 * 24 * 60 * 60);
const REMIND_LATER_TIME: &str = "IdeUpdateWidget.RemindLaterTime";

/// `IdeUpdateWidgetState.Status`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    None,
    Available,
    Downloading,
    /// The update has been downloaded, and takes a restart. This is final.
    Restart,
}

impl Status {
    /// `updateStatus`.
    fn becomes(self, next: Self) -> Self {
        if self == Self::Restart { self } else { next }
    }
}

/// The app's updates, which every window shows. There is one only if Jolt updates itself.
pub struct AppUpdate {
    updater: Arc<Updater>,
    product: SharedString,
    version: SharedString,
    channel: Channel,
    /// Before the folders of the projects to open again, in the arguments of the version that starts next.
    reopen: OsString,
    status: Status,
    found: Option<Arc<Update>>,
    ready: Option<Ready>,
    /// The bytes that are there of the download.
    downloaded: u64,
    cancelled: Arc<AtomicBool>,
    next_check: Option<Task<()>>,
}

pub(crate) struct Shared(Entity<AppUpdate>);

impl Global for Shared {}

/// What a check found.
pub(crate) enum Found {
    Update(Arc<Update>),
    Nothing,
}

impl AppUpdate {
    /// Starts to look for updates from time to time (`UpdateCheckerService.appStarted`).
    pub fn init(updater: Arc<Updater>, product: SharedString, version: SharedString, channel: Channel, reopen: OsString, cx: &mut App) {
        let updates = cx.new(|cx| {
            // `UpdateSettingsConfigurable`'s `onApply`: checks begin or end with the option.
            let mut checked = UpdateOptions::get(cx).check;
            cx.observe_global::<UpdateOptions>(move |this: &mut Self, cx| {
                let check = UpdateOptions::get(cx).check;
                if std::mem::replace(&mut checked, check) != check {
                    this.next_check = None;
                    if check {
                        this.schedule(this.interval(), cx);
                    }
                }
            })
            .detach();
            Self {
                updater,
                product,
                version,
                channel,
                reopen,
                status: Status::None,
                found: None,
                ready: None,
                downloaded: 0,
                cancelled: Default::default(),
                next_check: None,
            }
        });
        updates.update(cx, |updates, cx| updates.schedule_first(cx));
        cx.set_global(Shared(updates));
    }

    /// For the debug port: tells the state, once with another name and version for the texts, to compare them with another app's.
    pub fn debug_state(names: Option<(&str, &str)>, cx: &mut App) -> Option<String> {
        let updates = Self::get(cx)?;
        updates.update(cx, |this, cx| {
            if let Some((product, version)) = names {
                (this.product, this.version) = (product.to_owned().into(), version.to_owned().into());
                cx.notify();
            }
            let found = this.found.as_ref().map(|update| update.version.to_string()).unwrap_or_default();
            Some(format!("{:?} {found} {}", this.status, this.downloaded))
        })
    }

    pub(crate) fn get(cx: &App) -> Option<Entity<Self>> {
        cx.try_global::<Shared>().map(|shared| shared.0.clone())
    }

    pub(crate) fn status(&self) -> Status {
        self.status
    }

    pub(crate) fn found(&self) -> Option<&Arc<Update>> {
        self.found.as_ref()
    }

    pub(crate) fn product(&self) -> &SharedString {
        &self.product
    }

    pub(crate) fn version(&self) -> &SharedString {
        &self.version
    }

    pub(crate) fn downloaded(&self) -> u64 {
        self.downloaded
    }

    fn interval(&self) -> Duration {
        if self.channel == Channel::Canary { CANARY_CHECK_INTERVAL } else { CHECK_INTERVAL }
    }

    /// `scheduleFirstCheck`: right away for another version than checked last, or if that is long ago.
    fn schedule_first(&mut self, cx: &mut Context<Self>) {
        let options = UpdateOptions::get(cx);
        if options.check {
            self.schedule(first_check_in(self.channel, &options, &self.version, self.interval(), now()), cx);
        }
    }

    /// `queueNextCheck`.
    fn schedule(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.next_check = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let Ok(check) = this.update(cx, |this, cx| this.check(false, cx)) else { return };
            if let Err(error) = check.await {
                log::info!("cannot look for updates: {error:#}");
            }
            // Dropping this task, which is what replacing it does, must be the last thing in it.
            this.update(cx, |this, cx| this.schedule(this.interval(), cx)).ok();
        }));
    }

    /// Looks for an update (`doUpdateAndShowResult`). One that the user `asked` for also finds a version that was put off.
    pub(crate) fn check(&mut self, asked: bool, cx: &mut Context<Self>) -> Task<Result<Found>> {
        // What is being downloaded, or waits for a restart, stays the update.
        if matches!(self.status, Status::Downloading | Status::Restart)
            && let Some(update) = &self.found
        {
            return Task::ready(Ok(Found::Update(update.clone())));
        }
        let updater = self.updater.clone();
        let check = cx.background_spawn(async move { updater.check() });
        cx.spawn(async move |this, cx| {
            let update = check.await?;
            this.update(cx, |this, cx| {
                // `saveLastCheckedInfo`.
                let version = this.version.to_string();
                UpdateOptions::change(
                    |options| {
                        options.last_checked = Some(now());
                        options.last_version = Some(version);
                    },
                    cx,
                );
                let options = UpdateOptions::get(cx);
                let update = update.filter(|update| !options.ignored.contains(&update.version.to_string())).map(Arc::new);
                if asked || !remind_later_active(now()) {
                    this.announce(update.clone(), cx);
                }
                update.map_or(Found::Nothing, Found::Update)
            })
        })
    }

    /// `onUpdateFound`.
    fn announce(&mut self, update: Option<Arc<Update>>, cx: &mut Context<Self>) {
        if matches!(self.status, Status::Downloading | Status::Restart) {
            return;
        }
        self.status = if update.is_some() { Status::Available } else { Status::None };
        self.found = update;
        cx.notify();
    }

    /// `skipUpdate`.
    pub(crate) fn skip(&mut self, cx: &mut Context<Self>) {
        let Some(update) = self.found.clone() else { return };
        let version = update.version.to_string();
        UpdateOptions::change(|options| options.ignored.push(version), cx);
        self.announce(None, cx);
    }

    /// `RemindMeLaterAction`.
    pub(crate) fn remind_later(&mut self, cx: &mut Context<Self>) {
        jolt_settings::AppProperties::set(REMIND_LATER_TIME, now().into());
        self.announce(None, cx);
    }

    /// Downloads the update and gets it ready (`startPatchTask`). Ends with whether it is; not if it was cancelled.
    pub(crate) fn download(&mut self, cx: &mut Context<Self>) -> Task<Result<bool>> {
        let Some(update) = self.found.clone().filter(|_| self.status == Status::Available) else { return Task::ready(Ok(false)) };
        self.status = Status::Downloading;
        self.downloaded = 0;
        self.cancelled = Default::default();
        cx.notify();
        let (updater, cancelled) = (self.updater.clone(), self.cancelled.clone());
        let (progress, downloaded) = async_channel::bounded(1);
        let download = cx.background_spawn(async move {
            let package = updater.download(
                &update,
                |bytes| {
                    // One that isn't taken in time isn't needed: another follows.
                    progress.try_send(bytes).ok();
                },
                &cancelled,
            )?;
            updater.prepare(package, &update)
        });
        cx.spawn(async move |this, cx| {
            while let Ok(bytes) = downloaded.recv().await {
                this.update(cx, |this, cx| {
                    this.downloaded = bytes;
                    cx.notify();
                })?;
            }
            let ready = download.await;
            this.update(cx, |this, cx| {
                // `onDownloadFinished`, `onRestartReady`.
                this.status = this.status.becomes(if ready.is_ok() { Status::Restart } else { Status::Available });
                cx.notify();
                match ready {
                    Ok(ready) => {
                        this.ready = Some(ready);
                        Ok(true)
                    }
                    Err(_) if this.cancelled.load(Ordering::Relaxed) => Ok(false),
                    Err(error) => Err(error),
                }
            })?
        })
    }

    pub(crate) fn cancel_download(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    /// Quits, for the helper to install the update and open the same projects again (`restartLaterAndRunCommand`).
    /// `then` hears whether it does.
    pub(crate) fn restart(&mut self, cx: &mut Context<Self>, then: impl FnOnce(Result<()>, &mut App) + 'static) {
        if let Err(error) = self.can_restart() {
            return then(Err(error), cx);
        }
        let this = cx.entity();
        crate::save_all(cx, move |is_saved, cx| {
            let restarted = match is_saved {
                true => this.update(cx, |this, cx| this.restart_saved(cx)),
                false => Err(anyhow!("Not everything could be saved")),
            };
            then(restarted, cx);
        });
    }

    /// Asked before anything is given away, so that the update can be tried again.
    fn can_restart(&self) -> Result<()> {
        if self.ready.is_none() {
            return Err(anyhow!("There is no update to install"));
        }
        if self.updater.others_run()? {
            return Err(anyhow!("Another window of {} is running as a program of its own. Close it first.", self.product));
        }
        Ok(())
    }

    fn restart_saved(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let projects = crate::projects_to_reopen(cx).into_iter().map(MachinePathBuf::into_os_string);
        let arguments = std::iter::once(self.reopen.clone()).chain(projects).collect();
        if let Some(ready) = self.ready.take()
            && let Err(error) = self.updater.install(ready, arguments)
        {
            // What was ready is gone, so it has to be got again.
            self.status = Status::Available;
            cx.notify();
            return Err(error);
        }
        cx.quit();
        Ok(())
    }
}

/// In seconds, as the options have it.
fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// `isRemindLaterActive`.
fn remind_later_active(now: i64) -> bool {
    let asked = jolt_settings::AppProperties::get(REMIND_LATER_TIME).and_then(|time| time.as_i64());
    asked.is_some_and(|asked| now - asked < REMIND_LATER.as_secs() as i64)
}

/// How long until the first check of a Jolt that starts `now`.
fn first_check_in(channel: Channel, options: &UpdateOptions, version: &str, interval: Duration, now: i64) -> Duration {
    // Canary has a new version several times a day, so each start looks for one.
    if channel == Channel::Canary {
        return Duration::ZERO;
    }
    let Some(last) = options.last_checked.filter(|_| options.last_version.as_deref() == Some(version)) else { return Duration::ZERO };
    interval.saturating_sub(Duration::from_secs((now - last).max(0) as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_check_waits_for_the_rest_of_the_interval() {
        let options = |last: Option<i64>, version: &str| UpdateOptions {
            last_checked: last,
            last_version: Some(version.into()),
            ..UpdateOptions::default()
        };
        let first_of =
            |channel, options: UpdateOptions| first_check_in(channel, &options, "0.2.0", Duration::from_secs(100), 1000).as_secs();
        let first = |options| first_of(Channel::Stable, options);
        assert_eq!(first(UpdateOptions::default()), 0, "never checked");
        assert_eq!(first(options(Some(970), "0.2.0")), 70);
        assert_eq!(first(options(Some(500), "0.2.0")), 0, "long ago");
        assert_eq!(first(options(Some(970), "0.1.0")), 0, "another version");
        assert_eq!(first(options(Some(2000), "0.2.0")), 100, "the clock went back");
        assert_eq!(first_of(Channel::Canary, options(Some(970), "0.2.0")), 0, "canary looks at each start");
    }

    #[test]
    fn a_restart_stays_due() {
        assert_eq!(Status::Downloading.becomes(Status::Available), Status::Available);
        assert_eq!(Status::Restart.becomes(Status::Available), Status::Restart);
    }
}
