//! The worker, which has the projects of all connections of the user's Jolts of one version. It ends some time after the last one.

use std::ffi::OsStr;
use std::fs::{self, File, TryLockError};
use std::io::{self, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime};

use futures::executor::block_on;
use futures::future::BoxFuture;
use jolt_protocol::Timers;
use jolt_worker::ChangesOnDisk;

/// How long the worker waits for another connection once there is no session.
const WAITS: Duration = Duration::from_secs(60);

/// The same in seconds, for tests.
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
    drop(fs::write(folder.join("used"), ""));
    delete_unused(folder);
    // Until a Jolt says which folders are trusted, none is.
    jolt_worker::trust_nothing_untold();

    let listener = super::listen(folder)?;
    log::info!("serves as process {}", std::process::id());
    let spawn = |task: BoxFuture<'static, ()>| _ = thread::spawn(|| block_on(task));
    let sessions = jolt_worker::sessions(Timers::start(), ChangesOnDisk::Told, spawn);
    let accepting = sessions.clone();
    thread::spawn(move || {
        for connection in listener.incoming() {
            let streams = connection.and_then(|connection| Ok((connection.try_clone()?, connection)));
            match streams {
                Ok((read, write)) => spawn(Box::pin(accepting.clone().accept(jolt_protocol::over(read, Socket(write))))),
                Err(error) => log::error!("a connection can't be taken: {error}"),
            }
        }
    });
    let waits = std::env::var(WAITS_VARIABLE).ok().and_then(|seconds| seconds.parse().ok()).map_or(WAITS, Duration::from_secs_f64);
    loop {
        thread::sleep(waits);
        if sessions.are_none_since(waits) {
            break;
        }
    }
    log::info!("nobody is connected any more");
    // A connection that is made just now fails, and Jolt makes another.
    drop(fs::remove_file(folder.join("socket")));
    Ok(())
}

/// Closes the socket for both directions once nobody writes to it, or the thread that reads would keep it open.
struct Socket(std::os::unix::net::UnixStream);

impl io::Write for Socket {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        drop(self.0.shutdown(std::net::Shutdown::Both));
    }
}

/// Deletes the workers of other versions that weren't started for long, and don't run.
fn delete_unused(folder: &Path) {
    let Some(entries) = folder.parent().and_then(|workers| fs::read_dir(workers).ok()) else { return };
    for other in entries.flatten().map(|entry| entry.path()).filter(|other| other != folder) {
        // Only what is a worker's, such as not one that is just being installed.
        let used = fs::metadata(other.join("used")).and_then(|used| used.modified());
        let is_old = used.is_ok_and(|used| SystemTime::now().duration_since(used).is_ok_and(|age| age > KEPT_FOR));
        let is_free = || File::open(other.join("lock")).is_ok_and(|lock| lock.try_lock().is_ok());
        if is_old && other.file_name().is_some_and(is_hash) && is_free() {
            log::info!("deletes the unused worker {}: {:?}", other.display(), fs::remove_dir_all(&other));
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
