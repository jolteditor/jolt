//! What plugins can reach outside their sandbox: the `host` interface of `wit/plugin.wit`.

use std::env;
use std::ffi::OsStr;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::process::{self, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use wasmtime::{StoreLimits, StoreLimitsBuilder};

use crate::Project;
use crate::bindings::jolt::plugin::host;
use crate::bindings::jolt::plugin::types::{self, Arch, Command, Os, Platform};

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// Plugins read settings, not sources.
const MAX_FILE_SIZE: u64 = 1024 * 1024;
const PROBE_POLL: Duration = Duration::from_millis(10);

pub(crate) struct Host {
    plugin: &'static str,
    /// The project to run programs and read files in, if the call may do that.
    project: Option<Project>,
    pub(crate) limits: StoreLimits,
}

impl Host {
    pub(crate) fn new(plugin: &'static str, project: Option<Project>, memory_limit: usize) -> Self {
        let limits = StoreLimitsBuilder::new().memory_size(memory_limit).build();
        Self { plugin, project, limits }
    }
}

impl types::Host for Host {}

impl host::Host for Host {
    fn current_platform(&mut self) -> Platform {
        let os = if cfg!(target_os = "macos") {
            Os::Macos
        } else if cfg!(windows) {
            Os::Windows
        } else {
            Os::Linux
        };
        let arch = if cfg!(target_arch = "aarch64") { Arch::Aarch64 } else { Arch::X8664 };
        Platform { os, arch }
    }

    fn project_folder(&mut self) -> Option<String> {
        self.project.as_ref()?.root.to_str().map(String::from)
    }

    fn which(&mut self, name: String) -> Option<String> {
        which(&name)
    }

    fn probe(&mut self, command: Command) -> bool {
        self.project.as_ref().is_some_and(|project| output(&command, &project.root, PROBE_TIMEOUT).is_some())
    }

    fn output(&mut self, command: Command) -> Option<String> {
        String::from_utf8(output(&command, &self.project.as_ref()?.root, PROBE_TIMEOUT)?).ok()
    }

    fn find_files(&mut self, name: String) -> Vec<String> {
        let Some(project) = &self.project else { return Vec::new() };
        let files = (project.find_files)(&name);
        files.iter().filter_map(|file| slash_path(file.strip_prefix(&project.root).ok()?)).collect()
    }

    fn read_file(&mut self, path: String) -> Option<String> {
        let project = self.project.as_ref()?;
        let path = Path::new(&path);
        if !path.components().all(|name| matches!(name, Component::Normal(_))) {
            return None;
        }
        let path = project.root.join(path);
        let small = path.metadata().is_ok_and(|metadata| metadata.is_file() && metadata.len() <= MAX_FILE_SIZE);
        if small { std::fs::read_to_string(path).ok() } else { None }
    }

    fn log(&mut self, text: String) {
        log::info!("Plugin {}: {text}", self.plugin);
    }
}

fn slash_path(path: &Path) -> Option<String> {
    let names: Option<Vec<&str>> = path.components().map(|name| name.as_os_str().to_str()).collect();
    Some(names?.join("/"))
}

/// The full path of a program on the user's `PATH`.
pub(crate) fn which(name: &str) -> Option<String> {
    find_program(name, env::split_paths(jolt_env::variables().get(OsStr::new("PATH"))?))?.into_os_string().into_string().ok()
}

fn find_program(name: &str, folders: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    // Programs that npm installs, and npm itself, are scripts on Windows.
    let suffixes: &[&str] = if cfg!(windows) { &[".exe", ".cmd"] } else { &[""] };
    // A relative folder would find programs in the project.
    let mut paths = folders
        .filter(|folder| folder.is_absolute())
        .flat_map(|folder| suffixes.iter().map(move |suffix| folder.join(format!("{name}{suffix}"))));
    paths.find(|path| is_executable(path))
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    path.metadata().is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// What the command writes, if it exits with 0 in time. One that takes longer is stopped.
fn output(command: &Command, root: &Path, timeout: Duration) -> Option<Vec<u8>> {
    let mut process = process::Command::new(&command.program);
    process
        .args(&command.args)
        .envs(jolt_env::variables())
        .envs(command.env.iter().map(|(name, value)| (name, value)))
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = jolt_env::without_console(&mut process).spawn().ok()?;
    let stdout = child.stdout.take()?;
    // Read on the side: a command that writes much waits for that. One that leaves another behind holding the
    // output isn't waited for longer than it may take.
    let (sender, read) = mpsc::channel();
    thread::spawn(move || {
        let mut text = Vec::new();
        let _ = stdout.take(MAX_FILE_SIZE).read_to_end(&mut text);
        let _ = sender.send(text);
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return read.recv_timeout(timeout.saturating_sub(start.elapsed())).ok(),
            Ok(Some(_)) => return None,
            Ok(None) if start.elapsed() < timeout => thread::sleep(PROBE_POLL),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn command(program: &str, args: &[&str]) -> Command {
        Command {
            program: program.into(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
            env: vec![("JOLT_TEST".into(), "3".into())],
        }
    }

    #[test]
    fn probes() {
        let root = Path::new("/");
        let runs = |command, seconds| output(&command, root, Duration::from_secs_f32(seconds)).is_some();
        let written = output(&command("/bin/sh", &["-c", "echo $JOLT_TEST"]), root, Duration::from_secs(10));
        assert_eq!(written.as_deref(), Some(&b"3\n"[..]));
        assert!(runs(command("/bin/sh", &["-c", "exit 0"]), 10.));
        assert!(!runs(command("/bin/sh", &["-c", "exit 1"]), 10.));
        assert!(runs(command("/bin/sh", &["-c", "test $JOLT_TEST = 3 && test $PWD = /"]), 10.));
        assert!(!runs(command("/no/such/program", &[]), 10.));
        let start = Instant::now();
        assert!(!runs(command("/bin/sleep", &["30"]), 0.1));
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn finds_programs() {
        let find = |name, folders: &[&str]| find_program(name, folders.iter().map(PathBuf::from));
        assert_eq!(find("sh", &["/no/such/folder", "/bin"]), Some("/bin/sh".into()));
        assert_eq!(find("sh", &["bin", "."]), None);
        assert_eq!(find("hosts", &["/etc"]), None);
    }

    #[test]
    fn runs_nothing_without_a_project() {
        let probe = command("/bin/sh", &["-c", "exit 0"]);
        assert!(!host::Host::probe(&mut Host::new("test", None, 0), probe.clone()));
        assert!(host::Host::probe(&mut Host::new("test", Some(project("/")), 0), probe));
    }

    fn project(root: &str) -> Project {
        Project { root: root.into(), find_files: std::sync::Arc::new(|name| vec![Path::new("/etc").join(name)]) }
    }

    #[test]
    fn reads_only_the_projects_files() {
        let mut host = Host::new("test", Some(project("/etc")), 0);
        assert_eq!(host::Host::find_files(&mut host, "hosts".into()), ["hosts"]);
        assert!(host::Host::read_file(&mut host, "hosts".into()).is_some());
        for path in ["/etc/hosts", "../etc/hosts", "no-such-file", ""] {
            assert_eq!(host::Host::read_file(&mut host, path.into()), None);
        }
        let mut host = Host::new("test", None, 0);
        assert!(host::Host::find_files(&mut host, "hosts".into()).is_empty());
        assert_eq!(host::Host::read_file(&mut host, "hosts".into()), None);
    }
}
