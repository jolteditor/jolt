//! Whole updates of a program that plays Jolt. This file is that program, its installer and the test of them: copies of the
//! executable are installed with a file that tells the version to play. So it doesn't use the usual test runner.

mod support;

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail, ensure};
use jolt_update::window::{self, Answer, News};
use jolt_update::{Source, Updater, Updates};
use minisign::KeyPair;
use support::{Server, key};
use tempfile::TempDir;

const LONGEST: Duration = Duration::from_secs(60);

fn main() -> ExitCode {
    if let Some(code) = jolt_update::run_if_asked() {
        return code;
    }
    let program = std::env::current_exe().and_then(dunce::canonicalize).unwrap();
    // The helper's copy, which no role is with, shows the window.
    if window::is_asked_to_show() {
        return show(&program);
    }
    let role = fs::read_to_string(program.with_file_name("role.txt"));
    if role.is_err() && std::env::args().nth(1).as_deref() == Some("--version") {
        return ExitCode::SUCCESS;
    }
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("/S") {
        return installer::run(&program);
    }
    if let Ok(role) = role {
        return Jolt::of(&role).run();
    }
    type Test = fn() -> Result<()>;
    let tests: [(&str, Test); 14] = [
        ("a_new_version_takes_over", a_new_version_takes_over),
        ("jolt_may_take_a_while_to_end", jolt_may_take_a_while_to_end),
        ("the_lock_may_be_let_go_late", the_lock_may_be_let_go_late),
        ("jolt_opens_again_without_the_update", jolt_opens_again_without_the_update),
        ("a_version_that_does_not_start_is_undone", a_version_that_does_not_start_is_undone),
        ("an_open_jolt_is_left_alone", an_open_jolt_is_left_alone),
        ("a_wrong_version_is_not_installed", a_wrong_version_is_not_installed),
        ("a_failed_install_leaves_the_old_version", a_failed_install_leaves_the_old_version),
        ("a_folder_of_others_is_left_alone", a_folder_of_others_is_left_alone),
        ("the_window_shows_each_stage", the_window_shows_each_stage),
        ("the_user_can_cancel_before_it_is_installed", the_user_can_cancel_before_it_is_installed),
        ("the_user_can_cancel_what_is_installed", the_user_can_cancel_what_is_installed),
        ("a_failure_is_told_once", a_failure_is_told_once),
        ("an_update_needs_no_window", an_update_needs_no_window),
    ];
    let wanted: Vec<_> = std::env::args().skip(1).filter(|argument| !argument.starts_with('-')).collect();
    let tests = tests.into_iter().filter(|(name, _)| wanted.is_empty() || wanted.iter().any(|part| name.contains(part)));
    let running: Vec<_> = tests.map(|(name, test)| (name, std::thread::spawn(test))).collect();
    let results: Vec<_> = running.into_iter().map(|(name, test)| (name, test.join())).collect();
    let mut failed = 0;
    for (name, result) in &results {
        match result {
            Ok(Ok(())) => println!("test {name} ... ok"),
            Ok(Err(error)) => println!("test {name} ... FAILED\n{error:?}"),
            Err(_) => println!("test {name} ... FAILED"),
        }
        failed += usize::from(!matches!(result, Ok(Ok(()))));
    }
    let word = if failed == 0 { "ok" } else { "FAILED" };
    println!("\ntest result: {word}. {} passed; {failed} failed; 0 ignored", results.len() - failed);
    if failed == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// The program as the window. It notes the news, and does what the test wrote for one of them: `Installing Pause Abort`.
fn show(program: &Path) -> ExitCode {
    // shared/caches/updates/<install>/helper/jolt
    let shared = program.ancestors().nth(5).unwrap();
    let plan = fs::read_to_string(shared.join("answers")).unwrap_or_default();
    let words: Vec<_> = plan.split(' ').collect();
    let mut log = fs::OpenOptions::new().create(true).append(true).open(shared.join("window")).unwrap();
    for news in window::news() {
        let text = match news {
            News::Versions { from, to } => format!("{from} to {to}"),
            News::Stage(stage) => format!("{stage:?}"),
            News::Failed { reason, back } => format!("Failed, back: {back}: {reason}"),
        };
        log.write_all(format!("{text}\n").as_bytes()).unwrap();
        if words[0].is_empty() && text.starts_with("Failed") {
            // Nobody reads it, so the old version tells it.
            return ExitCode::SUCCESS;
        }
        if !words[0].is_empty() && text.starts_with(words[0]) {
            for word in &words[1..] {
                match *word {
                    "Pause" => window::answer(Answer::Pause),
                    "Continue" => window::answer(Answer::Continue),
                    "Abort" => window::answer(Answer::Abort),
                    "Read" => window::answer(Answer::Read),
                    "wait" => std::thread::sleep(Duration::from_millis(500)),
                    _ => return ExitCode::FAILURE,
                }
            }
        }
    }
    ExitCode::SUCCESS
}

/// The program as Jolt. Its role is its version, whether it works, and the folder that it shares with the test.
struct Jolt {
    version: String,
    works: bool,
    shared: PathBuf,
}

impl Jolt {
    fn of(role: &str) -> Self {
        let [version, works, shared] = role.splitn(3, ' ').collect::<Vec<_>>().try_into().unwrap();
        Self { version: version.into(), works: works == "works", shared: shared.into() }
    }

    fn run(self) -> ExitCode {
        let arguments: Vec<_> = std::env::args().skip(1).collect();
        if arguments == ["--version"] {
            println!("Jolt {}", self.version);
            return ExitCode::SUCCESS;
        }
        if !self.works {
            self.tell("broken");
            return ExitCode::FAILURE;
        }
        if let Err(error) = self.act(&arguments) {
            self.tell(&format!("error: {error:#}"));
        }
        ExitCode::SUCCESS
    }

    fn tell(&self, text: &str) {
        let mut file = fs::OpenOptions::new().create(true).append(true).open(self.shared.join("log")).unwrap();
        file.write_all(format!("{} {text}\n", self.version).as_bytes()).unwrap();
    }

    fn act(&self, arguments: &[String]) -> Result<()> {
        let Updates::Itself(install) = Updates::of_running() else { bail!("no install") };
        let source: Vec<_> = fs::read_to_string(self.shared.join("source"))?.lines().map(str::to_owned).collect();
        let source = Source { feed: source[0].clone(), keys: source[1..].to_vec() };
        let updater = Updater::new(install, self.version.parse()?, source, self.shared.join("caches"))?;
        match arguments[0].as_str() {
            "stay" => {
                self.tell("stays");
                // It must not remove the update that the other Jolt is getting ready.
                wait(|| {
                    _ = updater.clean_up();
                    self.shared.join("quit").exists()
                })
            }
            "check" => {
                self.tell(&format!("offers {:?}", updater.check()?.map(|update| update.version.to_string())));
                Ok(())
            }
            "update" => {
                let update = updater.check()?.context("no update")?;
                let package = updater.download(&update, |_| {}, &AtomicBool::new(false))?;
                let ready = updater.prepare(package, &update)?;
                updater.install(ready, vec!["project".into(), "a file".into()])
            }
            // As on Windows, where the updater is gone a while before the program.
            "linger" => {
                drop(updater);
                self.act(&["update".into()])?;
                std::thread::sleep(Duration::from_secs(1));
                Ok(())
            }
            "hold" => {
                drop(updater);
                self.act(&["update".into()])?;
                wait(|| self.shared.join("quit").exists())
            }
            _ => {
                let outcome = updater.take_outcome().context("no outcome")?;
                let way = format!("{} to {}", outcome.from, outcome.to);
                updater.report_started()?;
                let told = if outcome.told { ", which is known" } else { "" };
                self.tell(&format!("opens {arguments:?} after {way}: {}{told}", outcome.failure.as_deref().unwrap_or("done")));
                Ok(())
            }
        }
    }
}

fn wait(mut done: impl FnMut() -> bool) -> Result<()> {
    let start = Instant::now();
    while !done() {
        ensure!(start.elapsed() < LONGEST, "waited too long");
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// The test's side: a folder with an installed Jolt, and a server with updates for it.
struct Setup {
    folder: TempDir,
    server: Server,
    key: KeyPair,
}

impl Setup {
    fn new() -> Result<Self> {
        let setup = Self { folder: tempfile::tempdir()?, server: Server::start(), key: key() };
        fs::create_dir_all(setup.shared())?;
        let source = setup.server.source(&[&setup.key]);
        fs::write(setup.shared().join("source"), format!("{}\n{}", source.feed, source.keys[0]))?;
        lay_out(&setup.root(), &setup.role("0.1.0", "works"))?;
        Ok(setup)
    }

    fn shared(&self) -> PathBuf {
        self.folder.path().join("shared")
    }

    /// With a space, as the user's folder on Windows may have one, and not called as in the package.
    fn root(&self) -> PathBuf {
        self.folder.path().join("the apps").join(if cfg!(target_os = "macos") { "My Jolt.app" } else { "My Jolt" })
    }

    fn role(&self, version: &str, state: &str) -> String {
        format!("{version} {state} {}", self.shared().display())
    }

    fn offer(&self, version: &str, role: &str) -> Result<()> {
        self.server.offer(version, &pack(role)?, &self.key);
        Ok(())
    }

    fn start(&self, argument: &str) -> Result<std::process::Child> {
        Ok(Command::new(program(&self.root())).arg(argument).stdin(Stdio::null()).spawn()?)
    }

    fn run(&self, argument: &str) -> Result<()> {
        ensure!(self.start(argument)?.wait()?.success());
        Ok(())
    }

    fn log(&self) -> Vec<String> {
        fs::read_to_string(self.shared().join("log")).unwrap_or_default().lines().map(str::to_owned).collect()
    }

    fn window(&self) -> Vec<String> {
        fs::read_to_string(self.shared().join("window")).unwrap_or_default().lines().map(str::to_owned).collect()
    }

    fn wait_for_log(&self, lines: usize) -> Result<Vec<String>> {
        let waited = wait(|| self.log().len() >= lines);
        waited.with_context(|| format!("{:#?}\n{}", self.log(), self.helper_log()))?;
        Ok(self.log())
    }

    /// The folder of the installation's updates, once it is there.
    fn find_state(&self) -> Option<PathBuf> {
        let mut updates = fs::read_dir(self.shared().join("caches/updates")).ok()?;
        Some(updates.next()?.ok()?.path())
    }

    fn state(&self) -> PathBuf {
        self.find_state().unwrap()
    }

    fn helper_log(&self) -> String {
        self.find_state().and_then(|state| fs::read_to_string(state.join("update.log")).ok()).unwrap_or_default()
    }

    /// Starts an update, and has its lock as soon as the Jolt that started it ends, before the helper does.
    fn update_and_take_lock(&self) -> Result<fs::File> {
        let mut jolt = self.start("hold")?;
        wait(|| self.find_state().is_some_and(|state| state.join("plan.json").exists()))?;
        // The helper doesn't go for the update's lock while a Jolt runs, which this passes for until it has that lock.
        let running = fs::File::open(self.state().join("running.lock"))?;
        running.lock_shared()?;
        fs::write(self.shared().join("quit"), "")?;
        let lock = fs::File::open(self.state().join("update.lock"))?;
        lock.lock()?;
        ensure!(jolt.wait()?.success());
        Ok(lock)
    }

    /// The version in place, once the helper is through, and the names beside the install.
    fn result(&self) -> Result<(String, usize)> {
        let lock = fs::File::open(self.state().join("update.lock"))?;
        wait(|| lock.try_lock().is_ok()).with_context(|| self.helper_log())?;
        let role = fs::read_to_string(program(&self.root()).with_file_name("role.txt"))?;
        ensure!(!self.root().join(".update/jolt.exe").exists(), "the new version is still in its folder");
        Ok((role.split(' ').next().unwrap().into(), fs::read_dir(self.root().parent().unwrap())?.count()))
    }
}

fn program(root: &Path) -> PathBuf {
    root.join(if cfg!(target_os = "macos") { "Contents/MacOS/jolt" } else { "jolt" }).with_extension(std::env::consts::EXE_EXTENSION)
}

/// Installs this executable to play `role`.
fn lay_out(root: &Path, role: &str) -> Result<()> {
    let program = program(root);
    fs::create_dir_all(program.parent().unwrap())?;
    fs::copy(std::env::current_exe()?, &program)?;
    fs::write(program.with_file_name("role.txt"), role)?;
    let mut record = program.with_file_name("install.json");
    if cfg!(target_os = "macos") {
        // Without a place in the Dock, as it opens no window.
        let plist = r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>
            <key>CFBundleExecutable</key><string>jolt</string><key>CFBundlePackageType</key><string>APPL</string>
            <key>CFBundleIdentifier</key><string>com.jolteditor.JoltUpdateTest</string><key>LSBackgroundOnly</key><true/>
            </dict></plist>"#;
        fs::write(root.join("Contents/Info.plist"), plist)?;
        fs::create_dir_all(root.join("Contents/Resources"))?;
        record = root.join("Contents/Resources/install.json");
    }
    fs::write(record, r#"{ "updates": "self" }"#)?;
    Ok(())
}

#[cfg(unix)]
fn pack(role: &str) -> Result<Vec<u8>> {
    let folder = tempfile::tempdir()?;
    let name = if cfg!(target_os = "macos") { "Jolt.app" } else { "jolt" };
    lay_out(&folder.path().join(name), role)?;
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    tar.append_dir_all(name, folder.path().join(name))?;
    Ok(tar.into_inner()?.finish()?)
}

#[cfg(windows)]
use installer::pack;

/// An installer with the options that windows.nsi describes: this executable, and the role of what it installs after its end.
#[cfg(windows)]
mod installer {
    use super::*;

    const MARK: &str = "JOLT-ROLE:";

    pub fn pack(role: &str) -> Result<Vec<u8>> {
        let mut bytes = fs::read(std::env::current_exe()?)?;
        bytes.extend(format!("{MARK}{role}").bytes());
        Ok(bytes)
    }

    pub fn run(program: &Path) -> ExitCode {
        let part = std::env::args().nth(2).unwrap();
        // As it is, since NSIS doesn't take quotes either.
        let line = std::env::args().skip(3).collect::<Vec<_>>().join(" ");
        let root = Path::new(line.strip_prefix("/D=").unwrap());
        let bytes = fs::read(program).unwrap();
        let end = String::from_utf8_lossy(&bytes[bytes.len() - 1000..]).into_owned();
        let role = end.rsplit(MARK).next().unwrap();
        match &*part {
            "/UNPACK" => lay_out(root, role).unwrap(),
            "/PLACED" if role.contains("fails") => {
                // Not before it has done some harm.
                fs::write(super::program(root), "half").unwrap();
                return ExitCode::from(2);
            }
            "/PLACED" => {
                assert_eq!(fs::read_to_string(super::program(root).with_file_name("role.txt")).unwrap(), role);
                // Time enough to cancel it.
                std::thread::sleep(Duration::from_millis(300));
            }
            _ => return ExitCode::from(3),
        }
        ExitCode::SUCCESS
    }
}

fn a_new_version_takes_over() -> Result<()> {
    let setup = Setup::new()?;
    setup.offer("0.2.0", &setup.role("0.2.0", "works"))?;
    setup.run("update")?;
    assert_eq!(setup.wait_for_log(1)?, [r#"0.2.0 opens ["project", "a file"] after 0.1.0 to 0.2.0: done"#]);
    assert_eq!(setup.result()?, ("0.2.0".into(), 1));
    assert!(!setup.state().join("package").exists() && !setup.state().join("plan.json").exists());
    // The outcome is told once.
    setup.run("again")?;
    setup.run("check")?;
    assert_eq!(setup.log()[1..], ["0.2.0 error: no outcome", "0.2.0 offers None"]);
    Ok(())
}

fn jolt_may_take_a_while_to_end() -> Result<()> {
    let setup = Setup::new()?;
    setup.offer("0.2.0", &setup.role("0.2.0", "works"))?;
    setup.run("linger")?;
    assert_eq!(setup.wait_for_log(1)?, [r#"0.2.0 opens ["project", "a file"] after 0.1.0 to 0.2.0: done"#]);
    assert_eq!(setup.result()?, ("0.2.0".into(), 1));
    Ok(())
}

fn the_lock_may_be_let_go_late() -> Result<()> {
    let setup = Setup::new()?;
    setup.offer("0.2.0", &setup.role("0.2.0", "works"))?;
    let lock = setup.update_and_take_lock()?;
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(setup.log(), [""; 0]);
    drop(lock);
    assert_eq!(setup.wait_for_log(1)?, [r#"0.2.0 opens ["project", "a file"] after 0.1.0 to 0.2.0: done"#]);
    assert_eq!(setup.result()?, ("0.2.0".into(), 1));
    Ok(())
}

fn jolt_opens_again_without_the_update() -> Result<()> {
    let setup = Setup::new()?;
    setup.offer("0.2.0", &setup.role("0.2.0", "works"))?;
    let lock = setup.update_and_take_lock()?;
    let expected = r#"0.1.0 opens ["project", "a file"] after 0.1.0 to 0.2.0: Another update is under way"#;
    assert_eq!(setup.wait_for_log(1)?, [expected]);
    drop(lock);
    assert_eq!(setup.result()?, ("0.1.0".into(), 1));
    Ok(())
}

fn a_version_that_does_not_start_is_undone() -> Result<()> {
    let setup = Setup::new()?;
    setup.offer("0.2.0", &setup.role("0.2.0", "breaks"))?;
    setup.run("update")?;
    let log = setup.wait_for_log(2)?;
    assert_eq!(log[0], "0.2.0 broken");
    let expected = r#"0.1.0 opens ["project", "a file"] after 0.1.0 to 0.2.0: The new version ended before it showed a window"#;
    assert!(log[1].starts_with(expected), "{log:#?}");
    assert_eq!(setup.result()?, ("0.1.0".into(), 1));
    // Not the same one again, but the next.
    setup.run("check")?;
    setup.offer("0.2.1", &setup.role("0.2.1", "works"))?;
    setup.run("check")?;
    assert_eq!(setup.log()[2..], ["0.1.0 offers None", r#"0.1.0 offers Some("0.2.1")"#]);
    setup.run("update")?;
    assert_eq!(setup.wait_for_log(5)?[4], r#"0.2.1 opens ["project", "a file"] after 0.1.0 to 0.2.1: done"#);
    assert_eq!(setup.result()?, ("0.2.1".into(), 1));
    Ok(())
}

fn an_open_jolt_is_left_alone() -> Result<()> {
    let setup = Setup::new()?;
    setup.offer("0.2.0", &setup.role("0.2.0", "works"))?;
    let mut other = setup.start("stay")?;
    setup.wait_for_log(1)?;
    setup.run("update")?;
    assert_eq!(setup.log(), ["0.1.0 stays", "0.1.0 error: Another Jolt is still open"]);
    fs::write(setup.shared().join("quit"), "")?;
    other.wait()?;
    setup.run("update")?;
    assert_eq!(setup.wait_for_log(3)?[2], r#"0.2.0 opens ["project", "a file"] after 0.1.0 to 0.2.0: done"#);
    // Nor is anything left of the update that was got ready first.
    assert_eq!(setup.result()?, ("0.2.0".into(), 1));
    Ok(())
}
/// It is found out while Jolt is still open.
fn a_wrong_version_is_not_installed() -> Result<()> {
    let setup = Setup::new()?;
    setup.offer("0.2.0", &setup.role("0.1.9", "works"))?;
    setup.run("update")?;
    assert_eq!(setup.wait_for_log(1)?, [r#"0.1.0 error: The update is "Jolt 0.1.9", not Jolt 0.2.0"#]);
    assert_eq!(fs::read_dir(setup.root().parent().unwrap())?.count(), 1);
    assert!(!setup.root().join(".update").exists());
    setup.run("check")?;
    assert_eq!(setup.log()[1], r#"0.1.0 offers Some("0.2.0")"#);
    Ok(())
}

/// Only Windows has a step that can fail once Jolt has quit.
fn a_failed_install_leaves_the_old_version() -> Result<()> {
    if !cfg!(windows) {
        return Ok(());
    }
    let setup = Setup::new()?;
    setup.offer("0.2.0", &setup.role("0.2.0", "fails"))?;
    setup.run("update")?;
    let log = setup.wait_for_log(1)?;
    assert!(log[0].starts_with(r#"0.1.0 opens ["project", "a file"] after 0.1.0 to 0.2.0: The installer failed"#), "{log:#?}");
    assert_eq!(setup.result()?, ("0.1.0".into(), 1));
    setup.run("check")?;
    assert_eq!(setup.log()[1], r#"0.1.0 offers Some("0.2.0")"#);
    Ok(())
}

/// An update in which Jolt quits only once the window has answered the first news of a stage.
fn update_with(setup: &Setup, answers: &str) -> Result<()> {
    fs::write(setup.shared().join("answers"), answers)?;
    let mut jolt = setup.start("hold")?;
    wait(|| setup.window().len() >= 2)?;
    std::thread::sleep(Duration::from_millis(300));
    fs::write(setup.shared().join("quit"), "")?;
    ensure!(jolt.wait()?.success());
    fs::remove_file(setup.shared().join("answers"))?;
    Ok(())
}

fn the_window_shows_each_stage() -> Result<()> {
    let setup = Setup::new()?;
    setup.offer("0.2.0", &setup.role("0.2.0", "works"))?;
    // Asked, and then goes on.
    update_with(&setup, "Waiting Pause wait Continue")?;
    assert_eq!(setup.wait_for_log(1)?, [r#"0.2.0 opens ["project", "a file"] after 0.1.0 to 0.2.0: done"#]);
    assert_eq!(setup.result()?, ("0.2.0".into(), 1));
    wait(|| setup.window().len() >= 4)?;
    assert_eq!(setup.window(), ["0.1.0 to 0.2.0", "Waiting", "Installing", "Starting"]);
    Ok(())
}

/// The old version opens without a word about it, and has the update still to offer.
fn cancelled(answers: &str, stages: &[&str]) -> Result<()> {
    let setup = Setup::new()?;
    setup.offer("0.2.0", &setup.role("0.2.0", "works"))?;
    update_with(&setup, answers)?;
    assert_eq!(setup.wait_for_log(1)?, ["0.1.0 error: no outcome"]);
    assert_eq!(setup.result()?, ("0.1.0".into(), 1));
    wait(|| setup.window().len() > stages.len())?;
    assert_eq!(setup.window()[1..], *stages);
    setup.run("check")?;
    assert_eq!(setup.log()[1], r#"0.1.0 offers Some("0.2.0")"#);
    setup.run("update")?;
    assert_eq!(setup.wait_for_log(3)?[2], r#"0.2.0 opens ["project", "a file"] after 0.1.0 to 0.2.0: done"#);
    Ok(())
}

fn the_user_can_cancel_before_it_is_installed() -> Result<()> {
    cancelled("Waiting Pause Abort", &["Waiting", "Starting"])
}

/// Elsewhere than on Windows it is installed in a moment, before anyone could cancel it.
fn the_user_can_cancel_what_is_installed() -> Result<()> {
    if cfg!(windows) { cancelled("Installing Pause wait Abort", &["Waiting", "Installing", "Reverting", "Starting"]) } else { Ok(()) }
}

fn a_failure_is_told_once() -> Result<()> {
    let setup = Setup::new()?;
    setup.offer("0.2.0", &setup.role("0.2.0", "breaks"))?;
    fs::write(setup.shared().join("answers"), "Failed wait Read")?;
    setup.run("update")?;
    let log = setup.wait_for_log(2)?;
    assert!(log[1].starts_with("0.1.0 opens") && log[1].ends_with(", which is known"), "{log:#?}");
    assert_eq!(setup.result()?, ("0.1.0".into(), 1));
    wait(|| setup.window().len() >= 7)?;
    let window = setup.window();
    assert_eq!(window[1..5], ["Waiting", "Installing", "Starting", "Reverting"]);
    assert!(window[5].starts_with("Failed, back: true: The new version ended before it showed a window"), "{window:#?}");
    assert_eq!(window[6..], ["Starting"]);
    Ok(())
}

/// Not even while it asks.
fn an_update_needs_no_window() -> Result<()> {
    let setup = Setup::new()?;
    setup.offer("0.2.0", &setup.role("0.2.0", "works"))?;
    update_with(&setup, "Waiting Pause wait end")?;
    assert_eq!(setup.wait_for_log(1)?, [r#"0.2.0 opens ["project", "a file"] after 0.1.0 to 0.2.0: done"#]);
    assert_eq!(setup.result()?, ("0.2.0".into(), 1));
    assert!(setup.helper_log().contains("the window is gone"), "{}", setup.helper_log());
    Ok(())
}

fn a_folder_of_others_is_left_alone() -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let setup = Setup::new()?;
        setup.offer("0.2.0", &setup.role("0.2.0", "works"))?;
        let parent = setup.root().parent().unwrap().to_owned();
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o555))?;
        let ran = setup.run("update");
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o755))?;
        ran?;
        let log = setup.log();
        assert!(log[0].starts_with("0.1.0 error: Jolt cannot change its own folder, "), "{log:#?}");
        assert!(!setup.state().join("package").exists());
    }
    Ok(())
}
