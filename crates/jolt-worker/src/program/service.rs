//! The worker, which has the projects of all connections of the user's Jolts of one version. It runs until the user stops
//! it, or until a worker of another version was started and nobody is connected to this one.

use std::ffi::OsStr;
use std::fs::{self, File, TryLockError};
use std::io::{self, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use futures::executor::block_on;
use futures::future::BoxFuture;
use jolt_protocol::Timers;
use jolt_worker::Settings;
use rustix::process::{Pid, Signal};

/// How often the worker checks whether another one has taken its place.
const CHECKS_EVERY: Duration = Duration::from_secs(60);

/// How long the clients have to disconnect when the worker is stopped.
const LEAVE_WITHIN: Duration = Duration::from_secs(1);

/// How long a language server waits for Jolt to come back, such as after a restart.
const LANGUAGE_SERVERS_KEPT_FOR: Duration = Duration::from_secs(30 * 60);

/// For tests: the worker ends after that many seconds without a session.
const WAITS_VARIABLE: &str = "JOLT_WORKER_WAITS";

/// When a worker is deleted that nobody used.
const KEPT_FOR: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Becomes the worker, with the environment that it needs. This only comes back if that fails.
pub fn start(program: &Path) -> io::Result<()> {
    // So that it goes on when the connection that started it ends.
    _ = rustix::process::setsid();
    // `ssh` starts programs with hardly any variables, so `PATH` lacks the user's tools.
    Err(Command::new(program).arg("serve-now").env_clear().envs(jolt_env::of_login_shell()).exec())
}

pub fn run(program: &Path) -> io::Result<()> {
    let folder = super::folder(program)?;
    let lock = File::create(folder.join("lock"))?;
    match lock.try_lock() {
        Ok(()) => {}
        // Another connection has started one.
        Err(TryLockError::WouldBlock) => return Ok(()),
        Err(TryLockError::Error(error)) => return Err(error),
    }
    drop(fs::remove_file(folder.join("log")));
    Log::start(File::options().create(true).append(true).open(folder.join("log"))?);
    drop(fs::write(folder.join("used"), std::process::id().to_string()));
    delete_unused(folder);
    // Until a Jolt says which folders are trusted, none is.
    jolt_worker::trust_nothing_untold();

    let listener = super::listen(folder)?;
    log::info!("serves as process {}", std::process::id());
    let spawn = |task: BoxFuture<'static, ()>| _ = thread::spawn(|| block_on(task));
    let (stop, stopped) = mpsc::channel();
    let stopped_by_user = Arc::new(move || _ = stop.send(()));
    let settings = Settings { stopped: Some(stopped_by_user), language_servers_kept_for: LANGUAGE_SERVERS_KEPT_FOR, ..Settings::default() };
    let sessions = jolt_worker::sessions(Timers::start(), settings, spawn);
    let accepting = sessions.clone();
    thread::spawn(move || {
        for connection in listener.incoming() {
            match connection.and_then(jolt_worker::over_socket) {
                Ok(pipe) => spawn(Box::pin(accepting.clone().accept(pipe))),
                Err(error) => log::error!("a connection can't be taken: {error}"),
            }
        }
    });
    let limit = std::env::var(WAITS_VARIABLE).ok().and_then(|seconds| seconds.parse().ok()).map(Duration::from_secs_f64);
    let period = limit.unwrap_or(CHECKS_EVERY);
    let reason = loop {
        if stopped.recv_timeout(period).is_ok() {
            stop_others(folder);
            let until = Instant::now() + LEAVE_WITHIN;
            while !sessions.are_none_since(Duration::ZERO) && Instant::now() < until {
                thread::sleep(Duration::from_millis(20));
            }
            break "a client has stopped the worker";
        }
        if sessions.are_none_since(period) && (limit.is_some() || is_replaced(folder)) {
            break "nobody is connected, and another worker was started";
        }
    };
    log::info!("ends: {reason}");
    // A connection that is made just now fails, and Jolt makes another.
    drop(fs::remove_file(folder.join("socket")));
    Ok(())
}

/// The workers of other versions, and when each was started last.
fn others(folder: &Path) -> impl Iterator<Item = (PathBuf, SystemTime)> {
    let entries = folder.parent().and_then(|workers| fs::read_dir(workers).ok()).into_iter().flatten().flatten();
    let others = entries.map(|entry| entry.path()).filter(move |other| other != folder && other.file_name().is_some_and(is_hash));
    // One that is just being installed was never started.
    others.filter_map(|other| Some((started_at(&other)?, other))).map(|(at, other)| (other, at))
}

fn started_at(folder: &Path) -> Option<SystemTime> {
    fs::metadata(folder.join("used")).and_then(|used| used.modified()).ok()
}

/// Whether a worker of another version was started after this one, as after an update of Jolt.
fn is_replaced(folder: &Path) -> bool {
    started_at(folder).is_some_and(|started| others(folder).any(|(_, at)| at > started))
}

/// Ends the running workers of other versions.
fn stop_others(folder: &Path) {
    for (other, _) in others(folder).filter(|(other, _)| is_running(other)) {
        // Workers from before 2027 don't say it.
        let process = fs::read_to_string(other.join("used")).ok().and_then(|id| Pid::from_raw(id.parse().ok()?));
        if let Some(process) = process {
            let stopped = rustix::process::kill_process(process, Signal::TERM);
            log::info!("stops process {process:?}: {stopped:?}");
        }
    }
}

fn is_running(folder: &Path) -> bool {
    File::open(folder.join("lock")).is_ok_and(|lock| matches!(lock.try_lock(), Err(TryLockError::WouldBlock)))
}

/// Deletes the workers of other versions that weren't started for long, and don't run.
fn delete_unused(folder: &Path) {
    for (other, started) in others(folder) {
        let is_old = SystemTime::now().duration_since(started).is_ok_and(|age| age > KEPT_FOR);
        if is_old && !is_running(&other) {
            let deleted = fs::remove_dir_all(&other);
            log::info!("deletes the unused worker {}: {deleted:?}", other.display());
        }
    }
}

/// Jolt names the folders by the SHA-256 of what is in them.
fn is_hash(name: &OsStr) -> bool {
    name.len() == 64 && name.as_encoded_bytes().iter().all(u8::is_ascii_hexdigit)
}

struct Log {
    file: File,
    /// How much was written.
    size: AtomicU64,
}

/// The log begins anew then.
const LARGEST_LOG: u64 = 10 << 20;

impl Log {
    fn start(file: File) {
        // It fails if there is one, which there isn't.
        drop(log::set_logger(Box::leak(Box::new(Self { file, size: AtomicU64::new(0) }))));
        log::set_max_level(log::LevelFilter::Info);
        std::panic::set_hook(Box::new(|panic| log::error!("{panic}")));
    }
}

impl log::Log for Log {
    fn enabled(&self, of: &log::Metadata) -> bool {
        // It has a line for each folder that is deleted.
        !of.target().starts_with("notify") || of.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let seconds = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
        let line = format!("{seconds} {} {}: {}\n", record.level(), record.target(), record.args());
        if self.size.fetch_add(line.len() as u64, Ordering::Relaxed) > LARGEST_LOG {
            self.size.store(0, Ordering::Relaxed);
            drop(self.file.set_len(0));
        }
        drop((&self.file).write_all(line.as_bytes()));
    }

    fn flush(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worker_is_replaced_by_a_later_one() {
        let workers = tempfile::tempdir().unwrap();
        let start = |name: String, at: u64| {
            let folder = workers.path().join(name);
            fs::create_dir(&folder).unwrap();
            let used = File::create(folder.join("used")).unwrap();
            used.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(at)).unwrap();
            folder
        };
        let first = start("1".repeat(64), 100);
        start("backup".into(), 300);
        fs::create_dir(workers.path().join("2".repeat(64))).unwrap();
        assert!(!is_replaced(&first));
        let last = start("3".repeat(64), 200);
        assert!(is_replaced(&first) && !is_replaced(&last));
    }

    #[test]
    fn stopping_ends_running_workers_of_other_versions() {
        let workers = tempfile::tempdir().unwrap();
        let start = |name: &str| {
            let folder = workers.path().join(name.repeat(64));
            fs::create_dir(&folder).unwrap();
            let process = Command::new("sleep").arg("100").spawn().unwrap();
            fs::write(folder.join("used"), process.id().to_string()).unwrap();
            (process, File::create(folder.join("lock")).unwrap())
        };
        let (mut running, lock) = start("1");
        lock.try_lock().unwrap();
        // The ID of one that has ended can be another program's.
        let (mut other, _lock) = start("2");
        stop_others(&workers.path().join("3".repeat(64)));
        assert!(!running.wait().unwrap().success());
        assert!(other.try_wait().unwrap().is_none());
        other.kill().unwrap();
        other.wait().unwrap();
    }
}
