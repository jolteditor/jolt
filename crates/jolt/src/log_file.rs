// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/util/src/com/intellij/openapi/diagnostic/RollingFileHandler.kt
// - platform/util/src/com/intellij/openapi/diagnostic/IdeaLogRecordFormatter.java
// - platform/util/src/com/intellij/openapi/diagnostic/JulLogger.java
// - platform/platform-impl/src/com/intellij/idea/LoggerFactory.java
// - platform/platform-impl/bootstrap/src/com/intellij/platform/ide/bootstrap/startup.kt (`logEssentialInfoAboutIde`)

//! Where Jolt logs to: `jolt.log` in the folder for logs, and in some cases the terminal too.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use log::{Log, Metadata, Record};

use crate::updates;

/// `LoggerFactory.LOG_FILE_NAME`.
const FILE_NAME: &str = "jolt.log";
/// `JulLogger.LOG_FILE_SIZE_LIMIT`.
const SIZE_LIMIT: u64 = 10_000_000;
/// `JulLogger.LOG_FILE_COUNT`: how many full files are kept beside the current one.
const FILE_COUNT: usize = 12;
/// `LoggerFactory`: the level of the root logger. `RUST_LOG` names another.
const LEVEL: &str = "info";

/// `LoggerFactory.getLogFilePath`.
pub fn path() -> Option<PathBuf> {
    Some(jolt_settings::logs_dir()?.join(FILE_NAME))
}

/// A file that makes room for a new one when it is full: `jolt.log` becomes `jolt.1.log`, that one `jolt.2.log`, and so on
/// (`RollingFileHandler`).
struct RollingFile {
    path: PathBuf,
    limit: u64,
    count: usize,
    file: File,
    written: u64,
    rotate_failed: bool,
}

impl RollingFile {
    fn open(path: PathBuf, limit: u64, count: usize) -> io::Result<Self> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let written = file.metadata()?.len();
        Ok(Self { path, limit, count, file, written, rotate_failed: false })
    }

    /// `logPathWithIndex`.
    fn numbered(&self, index: usize) -> PathBuf {
        self.path.with_extension(match self.path.extension() {
            Some(extension) => format!("{index}.{}", extension.to_string_lossy()),
            None => index.to_string(),
        })
    }

    fn rotate(&mut self) -> io::Result<()> {
        match fs::remove_file(self.numbered(self.count)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        for index in (1..self.count).rev() {
            let path = self.numbered(index);
            if path.exists() {
                fs::rename(path, self.numbered(index + 1))?;
            }
        }
        // The standard library opens files so that Windows, too, lets them be renamed while they are open.
        fs::rename(&self.path, self.numbered(1))?;
        self.file = OpenOptions::new().create(true).append(true).open(&self.path)?;
        self.written = 0;
        Ok(())
    }
}

impl Write for RollingFile {
    /// Takes a whole record.
    fn write(&mut self, record: &[u8]) -> io::Result<usize> {
        self.file.write_all(record)?;
        self.written += record.len() as u64;
        if self.written >= self.limit {
            match self.rotate() {
                Ok(()) => self.rotate_failed = false,
                // It goes on in the same file, and says so once (`logRotateFailed`).
                Err(error) if !self.rotate_failed => {
                    self.rotate_failed = true;
                    writeln!(self.file, "Log rotate failed: {error}")?;
                }
                Err(_) => {}
            }
        }
        Ok(record.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

/// `IdeaLogRecordFormatter.format`, with the milliseconds since the start in brackets.
fn format(time: chrono::NaiveDateTime, since_start: u128, record: &Record) -> String {
    let time = time.format("%Y-%m-%d %H:%M:%S,%3f");
    format!("{time} [{since_start:>7}] {:>6} - {} - {}\n", record.level(), record.target(), record.args())
}

/// Several loggers, each with a filter of its own.
struct Loggers(Vec<env_logger::Logger>);

impl Log for Loggers {
    fn enabled(&self, metadata: &Metadata) -> bool {
        self.0.iter().any(|logger| logger.enabled(metadata))
    }

    fn log(&self, record: &Record) {
        self.0.iter().for_each(|logger| logger.log(record));
    }

    fn flush(&self) {
        self.0.iter().for_each(|logger| logger.flush());
    }
}

/// `JulLogger.configureConsoleHandler`: builds from source log to the terminal too. An installed Jolt keeps quiet there, unless
/// `RUST_LOG` asks for it.
fn console() -> Option<env_logger::Logger> {
    let wanted = cfg!(debug_assertions) || std::env::var_os("RUST_LOG").is_some();
    wanted.then(|| env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(LEVEL)).build())
}

fn file(path: PathBuf) -> io::Result<env_logger::Logger> {
    let start = Instant::now();
    let file = RollingFile::open(path, SIZE_LIMIT, FILE_COUNT)?;
    let mut builder = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(LEVEL));
    builder.format(move |buffer, record| {
        buffer.write_all(format(chrono::Local::now().naive_local(), start.elapsed().as_millis(), record).as_bytes())
    });
    Ok(builder.target(env_logger::Target::Pipe(Box::new(file))).write_style(env_logger::WriteStyle::Never).build())
}

fn set(loggers: Vec<env_logger::Logger>) {
    log::set_max_level(loggers.iter().map(env_logger::Logger::filter).max().unwrap_or(log::LevelFilter::Off));
    log::set_boxed_logger(Box::new(Loggers(loggers))).expect("nothing else logs");
}

/// Logs to the terminal only, for a copy of the program that runs beside Jolt.
pub fn init_console() {
    set(console().into_iter().collect());
}

/// Logs to the file from now on. Without one Jolt runs all the same.
pub fn init() {
    let path = path();
    let file = path.clone().ok_or_else(|| io::Error::other("no home folder")).and_then(file);
    let (file, error) = match file {
        Ok(file) => (Some(file), None),
        Err(error) => (None, Some(error)),
    };
    set(console().into_iter().chain(file).collect());
    log::info!("{}", banner("JOLT STARTED"));
    if let Some(error) = error {
        log::warn!("cannot log to {}: {error}", path.unwrap_or_default().display());
    }
    log_essential_info();
}

/// The last line of a Jolt that quits as usual (`IDE_SHUTDOWN`).
pub fn end() {
    log::info!("{}", banner("JOLT SHUTDOWN"));
    log::logger().flush();
}

/// `IDE_STARTED`.
fn banner(text: &str) -> String {
    let line = "-".repeat(54);
    format!("{line} {text} {line}")
}

/// `logEssentialInfoAboutIde`.
fn log_essential_info() {
    log::info!("version: {} {} ({})", updates::product(), updates::VERSION, updates::COMMIT);
    log::info!("OS: {} ({}), {}", std::env::consts::OS, system_version().unwrap_or_else(|| "-".into()), std::env::consts::ARCH);
    log::info!("PID: {}", std::process::id());
    log::info!("timezone: {}", chrono::Local::now().offset());
    if cfg!(all(unix, not(target_os = "macos"))) {
        let variable = |name: &str| std::env::var(name).unwrap_or_else(|_| "-".into());
        log::info!("desktop: {}, session: {}", variable("XDG_CURRENT_DESKTOP"), variable("XDG_SESSION_TYPE"));
    }
    log::info!(
        "args: {}",
        std::env::args_os().skip(1).map(|argument| argument.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ")
    );
    let shown = |path: Option<PathBuf>| path.map_or_else(|| "-".into(), |path| path.display().to_string());
    log::info!("program: {}", shown(std::env::current_exe().ok()));
    log::info!("settings: {}", shown(jolt_settings::config_dir()));
    log::info!("caches: {}", shown(jolt_settings::caches_dir()));
    log::info!("CPU cores: {}", std::thread::available_parallelism().map_or(0, usize::from));
}

#[cfg(target_os = "macos")]
fn system_version() -> Option<String> {
    let text = fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist").ok()?;
    let value = text.split_once("<key>ProductVersion</key>")?.1.split_once("<string>")?.1;
    Some(value.split_once("</string>")?.0.to_owned())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn system_version() -> Option<String> {
    let release = fs::read_to_string("/etc/os-release").ok()?;
    let name = release.lines().find_map(|line| line.strip_prefix("PRETTY_NAME="))?.trim_matches('"').to_owned();
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    Some(format!("{name}, {}", kernel.trim()))
}

#[cfg(windows)]
fn system_version() -> Option<String> {
    let mut version = windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: it fills in the structure, whose size is set.
    let status = unsafe { windows_sys::Wdk::System::SystemServices::RtlGetVersion(&mut version) };
    (status >= 0).then(|| format!("{}.{}.{}", version.dwMajorVersion, version.dwMinorVersion, version.dwBuildNumber))
}

/// `ShowLogAction.showLog`: the file manager with the log selected.
pub fn show(cx: &gpui::App) {
    let Some(path) = path() else { return };
    let folder = path.parent().unwrap_or(Path::new(""));
    if path.exists() { cx.reveal_path(&path) } else { cx.open_with_system(folder) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(folder: &Path) -> Vec<(String, String)> {
        let mut files: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .flatten()
            .map(|file| (file.file_name().into_string().unwrap(), fs::read_to_string(file.path()).unwrap()))
            .collect();
        files.sort();
        files
    }

    #[test]
    fn a_full_file_makes_room_for_a_new_one() {
        let folder = std::env::temp_dir().join(format!("jolt-log-test-{}", std::process::id()));
        let path = folder.join("logs").join("jolt.log");
        let mut file = RollingFile::open(path.clone(), 8, 2).unwrap();
        for record in ["one\n", "two\n", "three\n", "four\n", "five5678\n", "six\n"] {
            file.write_all(record.as_bytes()).unwrap();
        }
        let expected = [("jolt.1.log", "five5678\n"), ("jolt.2.log", "three\nfour\n"), ("jolt.log", "six\n")];
        assert_eq!(names(&folder.join("logs")), expected.map(|(name, text)| (name.to_owned(), text.to_owned())));
        // The next run goes on where this one ended.
        let mut file = RollingFile::open(path, 8, 2).unwrap();
        file.write_all(b"7890\n").unwrap();
        assert_eq!(names(&folder.join("logs"))[0], ("jolt.1.log".into(), "six\n7890\n".into()));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_record_has_its_time_level_and_place() {
        let time = chrono::NaiveDate::from_ymd_opt(2026, 1, 2).unwrap().and_hms_milli_opt(3, 4, 5, 6).unwrap();
        let record = |level, text| {
            let arguments = format_args!("{text}").to_string();
            format(time, 1234, &Record::builder().level(level).target("jolt::menus").args(format_args!("{arguments}")).build())
        };
        assert_eq!(record(log::Level::Info, "said"), "2026-01-02 03:04:05,006 [   1234]   INFO - jolt::menus - said\n");
        assert_eq!(record(log::Level::Warn, "two\nlines"), "2026-01-02 03:04:05,006 [   1234]   WARN - jolt::menus - two\nlines\n");
    }

    #[test]
    fn the_system_tells_its_version() {
        assert!(system_version().is_some_and(|version| version.contains(|letter: char| letter.is_ascii_digit())));
    }
}
