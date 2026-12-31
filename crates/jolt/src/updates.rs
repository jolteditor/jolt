//! Updates of Jolt itself: this starts and ends what `jolt_update` does while Jolt runs, and tells the UI of it.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

#[cfg(any(feature = "debug-port", feature = "update-test"))]
use gpui::Global;
use gpui::{App, AppContext as _, SharedString};
use jolt_settings::UpdateService;
use jolt_update::{Channel, Source, Updater, Updates};

/// What is packaged is built with `JOLT_VERSION`: only this crate is built again for it.
pub const VERSION: &str = match option_env!("JOLT_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};
/// The commit that a package was built from.
pub const COMMIT: &str = match option_env!("JOLT_COMMIT") {
    Some(commit) => commit,
    None => "an unknown commit",
};
/// When the package was built, in seconds since 1970.
const BUILD_TIME: Option<&str> = option_env!("JOLT_BUILD_TIME");
/// Before the folders of projects on the command line, all of which are opened: those of the version before.
pub const REOPEN: &str = "--reopen";

/// Of what is shown of a commit.
const COMMIT_LENGTH: usize = 7;
const POLL: Duration = Duration::from_millis(50);
/// By then the helper that installed this version has ended.
const CLEAN_UP_DELAY: Duration = Duration::from_secs(5);

pub fn is_canary() -> bool {
    Channel::of(&VERSION.parse().expect("the version is a semantic one")) == Channel::Canary
}

/// When this was built; nobody knows of a build from source.
pub fn build_time() -> Option<i64> {
    BUILD_TIME?.parse().ok()
}

/// The commit it was built from as it is shown, if that is known.
pub fn short_commit() -> Option<&'static str> {
    option_env!("JOLT_COMMIT").map(|commit| &commit[..commit.len().min(COMMIT_LENGTH)])
}

/// The name of the `.desktop` file and of the macOS bundle.
pub fn app_id() -> &'static str {
    if is_canary() { "com.jolteditor.JoltCanary" } else { "com.jolteditor.Jolt" }
}

#[cfg(any(feature = "debug-port", feature = "update-test"))]
struct SelfUpdates {
    updater: Arc<Updater>,
}

#[cfg(any(feature = "debug-port", feature = "update-test"))]
impl Global for SelfUpdates {}

/// The app's icon in its windows' headers, 24 and 48 pixels wide.
pub fn window_icons() -> [&'static [u8]; 2] {
    if is_canary() {
        [include_bytes!("../../../packaging/icon/jolt-canary-24.png"), include_bytes!("../../../packaging/icon/jolt-canary-48.png")]
    } else {
        [include_bytes!("../../../packaging/icon/jolt-24.png"), include_bytes!("../../../packaging/icon/jolt-48.png")]
    }
}

/// The name that the user knows this app by.
pub fn product() -> &'static str {
    if is_canary() { "Jolt Canary" } else { "Jolt" }
}

/// The command that starts it in a terminal.
pub fn command() -> &'static str {
    if is_canary() { "jolt-canary" } else { "jolt" }
}

/// What the settings page tells of this version; `check` is there if Jolt updates itself.
fn describe(updated_by: Option<SharedString>, updates_itself: bool, cx: &mut App) {
    let build = short_commit().map(|commit| format!("Built from {commit}"));
    cx.set_global(UpdateService {
        version: format!("{} {VERSION}", product()).into(),
        build: build.unwrap_or_else(|| "Built from source".into()).into(),
        updated_by,
        check: updates_itself.then(|| Rc::new(jolt_workbench::check_for_updates_over) as _),
    });
}

pub fn init(cx: &mut App) {
    let updates = Updates::of_running();
    log::info!("Jolt {VERSION} from {COMMIT}, updated by: {updates:?}");
    let install = match updates {
        Updates::Itself(install) => install,
        Updates::By { manager, command } => {
            let how = match command {
                Some(command) => format!("{manager} updates {}. To get the newest version, run: {command}", product()),
                None => format!("{manager} updates {}.", product()),
            };
            return describe(Some(how.into()), false, cx);
        }
        Updates::Unknown => return describe(None, false, cx),
    };
    describe(None, true, cx);
    let version = VERSION.parse().expect("the version is a semantic one");
    let Some(caches) = jolt_settings::caches_dir() else { return };
    let channel = Channel::of(&version);
    let source = source(channel);
    let updater = match Updater::new(install, version, source, caches) {
        Ok(updater) => Arc::new(updater),
        Err(error) => return log::error!("no updates: {error:#}"),
    };
    let mut failed = None;
    if let Some(outcome) = updater.take_outcome() {
        match outcome.failure {
            None => log::info!("updated from {} to {}", outcome.from, outcome.to),
            Some(failure) => {
                log::error!("not updated to {}: {failure}", outcome.to);
                if !outcome.told {
                    failed = Some(format!("{} {} could not be installed: {failure}", product(), outcome.to));
                }
            }
        }
    }
    #[cfg(any(feature = "debug-port", feature = "update-test"))]
    cx.set_global(SelfUpdates { updater: updater.clone() });
    // The test of updates goes through one by itself.
    if !cfg!(feature = "update-test") {
        jolt_workbench::AppUpdate::init(updater.clone(), product().into(), VERSION.into(), channel, REOPEN.into(), cx);
        crate::menus::refresh(cx);
    }
    cx.spawn(async move |cx| {
        while cx.update(|cx| cx.windows().is_empty()) {
            cx.background_executor().timer(POLL).await;
        }
        if let Some(failure) = failed {
            cx.update(|cx| jolt_workbench::tell_update_failed(failure, cx));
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
fn source(channel: Channel) -> Source {
    let variable = |name: &str| std::env::var(name).ok().filter(|_| cfg!(any(feature = "debug-port", feature = "update-test")));
    match (variable("JOLT_UPDATE_FEED"), variable("JOLT_UPDATE_KEY")) {
        (Some(feed), Some(key)) => Source { feed, keys: vec![key] },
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
            jolt_workbench::save_all(cx, move |is_saved, cx| {
                if !is_saved {
                    return log::error!("cannot update: not everything could be saved");
                }
                log::info!("restarting to install Jolt {}", ready.version);
                let projects =
                    jolt_workbench::projects_to_reopen(cx).into_iter().map(jolt_util::machine_path::MachinePathBuf::into_os_string);
                match updater.install(ready, std::iter::once(REOPEN.into()).chain(projects).collect()) {
                    Ok(()) => cx.quit(),
                    Err(error) => log::error!("cannot update: {error:#}"),
                }
            });
        });
    })
    .detach();
    Ok(())
}
