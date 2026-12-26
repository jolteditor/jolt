//! Updates of Jolt itself. There is no UI for them yet: this starts and ends what `jolt_update` does while Jolt runs.

use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AppContext as _, Global};
use jolt_update::{Channel, Source, Updater, Updates};

/// What is packaged is built with `JOLT_VERSION`: only this crate is built again for it.
pub const VERSION: &str = match option_env!("JOLT_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};
/// The commit that a package was built from.
const COMMIT: &str = match option_env!("JOLT_COMMIT") {
    Some(commit) => commit,
    None => "an unknown commit",
};
/// Before the folders of projects on the command line, all of which are opened: those of the version before.
pub const REOPEN: &str = "--reopen";

const POLL: Duration = Duration::from_millis(50);
/// By then the helper that installed this version has ended.
const CLEAN_UP_DELAY: Duration = Duration::from_secs(5);

pub fn is_canary() -> bool {
    Channel::of(&VERSION.parse().expect("the version is a semantic one")) == Channel::Canary
}

/// The name of the `.desktop` file and of the macOS bundle.
pub fn app_id() -> &'static str {
    if is_canary() { "com.jolteditor.JoltCanary" } else { "com.jolteditor.Jolt" }
}

struct SelfUpdates {
    #[cfg_attr(
        not(any(feature = "debug-port", feature = "update-test")),
        expect(dead_code, reason = "held for its lock until there is a UI")
    )]
    updater: Arc<Updater>,
}

impl Global for SelfUpdates {}

/// Only does something in an install that updates itself.
pub fn init(cx: &mut App) {
    let updates = Updates::of_running();
    log::info!("Jolt {VERSION} from {COMMIT}, updated by: {updates:?}");
    let Updates::Itself(install) = updates else { return };
    let version = VERSION.parse().expect("the version is a semantic one");
    let Some(caches) = jolt_settings::caches_dir() else { return };
    let source = source(Channel::of(&version));
    let updater = match Updater::new(install, version, source, caches) {
        Ok(updater) => Arc::new(updater),
        Err(error) => return log::error!("no updates: {error:#}"),
    };
    if let Some(outcome) = updater.take_outcome() {
        match outcome.failure {
            None => log::info!("updated from {} to {}", outcome.from, outcome.to),
            Some(failure) => log::error!("not updated to {}: {failure}", outcome.to),
        }
    }
    cx.set_global(SelfUpdates { updater: updater.clone() });
    cx.spawn(async move |cx| {
        // Any window will do: the first may be the question whether to trust a project.
        while cx.update(|cx| cx.windows().is_empty()) {
            cx.background_executor().timer(POLL).await;
        }
        #[cfg(feature = "update-test")]
        if std::env::var_os("JOLT_UPDATE_FEED").is_some() {
            cx.update(|cx| {
                if let Err(error) = update_now(cx) {
                    log::error!("{error}");
                }
            });
        }
        let timer = cx.background_executor().timer(CLEAN_UP_DELAY);
        cx.background_spawn(async move {
            if let Err(error) = updater.report_started() {
                log::error!("cannot tell that the update works: {error:#}");
            }
            timer.await;
            if let Err(error) = updater.clean_up() {
                log::info!("not cleaning up after updates: {error:#}");
            }
        })
        .await;
    })
    .detach();
}

/// Development builds can take another feed than the released ones, from `JOLT_UPDATE_FEED`, signed with the key in
/// `JOLT_UPDATE_KEY`.
fn source(channel: Channel) -> Option<Source> {
    let variable = |name: &str| std::env::var(name).ok().filter(|_| cfg!(any(feature = "debug-port", feature = "update-test")));
    match (variable("JOLT_UPDATE_FEED"), variable("JOLT_UPDATE_KEY")) {
        (Some(feed), Some(key)) => Some(Source { feed, keys: vec![key] }),
        _ => Source::built_in(channel),
    }
}

/// Goes through a whole update without asking anything, and tells how it goes in the log.
#[cfg(any(feature = "debug-port", feature = "update-test"))]
pub fn update_now(cx: &mut App) -> Result<(), String> {
    let updates = cx.try_global::<SelfUpdates>().ok_or("this install does not update itself")?;
    let updater = updates.updater.clone();
    cx.spawn(async move |cx| {
        let background = updater.clone();
        let ready = cx.background_spawn(async move {
            let Some(update) = background.check()? else { return Ok(None) };
            log::info!("downloading Jolt {}, {} bytes", update.version, update.size());
            let package = background.download(&update, |_| {}, &Default::default())?;
            background.prepare(package, &update).map(Some)
        });
        let ready = match ready.await {
            Ok(Some(ready)) => ready,
            Ok(None) => return log::info!("Jolt is up to date"),
            Err(error) => return log::error!("cannot update: {error:#}"),
        };
        cx.update(|cx| {
            if !jolt_workbench::save_all(cx) {
                return log::error!("cannot update: not everything could be saved");
            }
            log::info!("restarting to install Jolt {}", ready.version);
            let projects = jolt_workbench::open_project_folders(cx).into_iter().map(Into::into);
            match updater.install(ready, std::iter::once(REOPEN.into()).chain(projects).collect()) {
                Ok(()) => cx.quit(),
                Err(error) => log::error!("cannot update: {error:#}"),
            }
        });
    })
    .detach();
    Ok(())
}
