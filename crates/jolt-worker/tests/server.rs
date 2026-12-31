//! The worker as a program for servers, which `jolt-remote` brings there. A script takes the place of `ssh` and of the server: it runs
//! what it is given in another home folder.
#![cfg(unix)]

use std::cell::RefCell;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use futures::FutureExt as _;
use futures::executor::block_on;
use jolt_protocol::{Client, DescribeMachine, MachinePath, MakeFolder, ReadGitPending, ReadPathKinds, Timers, TrustFolders, WatchGitLog};
use jolt_remote::{Connector, Failure, Server, Step, Stop, WorkerFile};

struct TestServer {
    folder: tempfile::TempDir,
}

impl TestServer {
    /// `before` runs in the place of the login shell's startup files.
    fn new(before: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path().join("a home folder");
        fs::create_dir(&home).unwrap();
        let ssh = folder.path().join("ssh");
        let script = format!(
            "#!/bin/sh\necho $$ >> \"{0}/started\"\nwhile test \"$1\" != --; do shift; done\nshift 2\n\
             export HOME=\"{0}/a home folder\" SHELL=/bin/sh JOLT_WORKER_WAITS=0.5\n{before}\nexec sh -c \"$1\"\n",
            folder.path().display()
        );
        fs::write(&ssh, script).unwrap();
        fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
        Self { folder }
    }

    fn connector(&self) -> Connector {
        Connector { ssh: self.folder.path().join("ssh"), asks: "jolt".into(), worker: Box::new(|_, _| Some(worker())) }
    }

    /// The processes that were started as `ssh`, which the worker's connections are by now.
    fn connections(&self) -> Vec<String> {
        fs::read_to_string(self.folder.path().join("started")).unwrap_or_default().lines().map(str::to_owned).collect()
    }

    /// What there is of the worker.
    fn installed(&self) -> PathBuf {
        let workers = self.folder.path().join("a home folder/.jolt/workers");
        let mut folders: Vec<_> = fs::read_dir(workers).unwrap().map(|entry| entry.unwrap().path()).collect();
        assert_eq!(folders.len(), 1);
        folders.pop().unwrap()
    }
}

/// The program as the test has it, packed.
fn worker() -> WorkerFile {
    static PACKED: OnceLock<WorkerFile> = OnceLock::new();
    let pack = || {
        let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        packed.write_all(&fs::read(env!("CARGO_BIN_EXE_jolt-worker")).unwrap()).unwrap();
        WorkerFile::new(packed.finish().unwrap())
    };
    PACKED.get_or_init(pack).clone()
}

fn server() -> Server {
    Server { address: "me@example.test".into(), ..Server::default() }
}

fn wait_until(what: &str, is_so: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < Duration::from_secs(20), "{what}");
        thread::sleep(Duration::from_millis(20));
    }
}

fn run(future: impl Future<Output = ()> + Send + 'static) {
    thread::spawn(|| block_on(future));
}

/// A client whose connections are made as Jolt makes them, and how many were made.
fn client(test: &TestServer) -> (Client, Arc<AtomicUsize>) {
    let (connector, made) = (Arc::new(test.connector()), Arc::new(AtomicUsize::new(0)));
    let count = made.clone();
    let connect = move || {
        let (connector, count) = (connector.clone(), count.clone());
        async move {
            let pipe =
                connector.connect(&server(), |_| (), Arc::new(drop), &Stop::default()).inspect_err(|error| eprintln!("{error}")).ok()?;
            count.fetch_add(1, Ordering::Relaxed);
            Some(pipe)
        }
        .boxed()
    };
    let (pipe, later, connection) = jolt_protocol::sessions(Timers::start(), connect);
    let (client, answers) = Client::new(pipe, later);
    run(connection);
    run(answers);
    (client, made)
}

fn kinds_of(client: &Client, path: &Path) -> Option<usize> {
    let path = MachinePath::new(path).on_machine();
    block_on(client.ask(ReadPathKinds { paths: vec![path] })).ok().map(|kinds| kinds.iter().filter(|kind| kind.is_file()).count())
}

#[test]
fn a_worker_is_installed_once_and_outlives_its_connections() {
    let test = TestServer::new("echo Welcome; echo to the server >&2");
    let connector = test.connector();
    let steps = RefCell::new(Vec::new());
    let connect = || {
        steps.borrow_mut().clear();
        connector.connect(&server(), |step| steps.borrow_mut().push(step), Arc::new(drop), &Stop::default()).unwrap()
    };
    let first = connect();
    let size = steps.borrow().iter().find_map(|step| if let Step::Installing { size, .. } = step { Some(*size) } else { None }).unwrap();
    let all = steps.borrow().clone();
    assert_eq!((all[0], all[1], *all.last().unwrap()), (Step::LoggingIn, Step::Installing { sent: 0, size }, Step::Starting));
    assert_eq!(all[all.len() - 2], Step::Installing { sent: size, size });
    let installed = test.installed();
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&installed), mode(&installed.join("jolt-worker"))), (0o700, 0o700));
    let names = || {
        let mut names: Vec<_> = fs::read_dir(&installed).unwrap().map(|entry| entry.unwrap().file_name()).collect();
        names.sort();
        names
    };
    assert_eq!(names(), ["jolt-worker", "lock", "log", "socket", "used"]);

    let second = connect();
    assert_eq!(*steps.borrow(), [Step::LoggingIn, Step::Starting]);
    drop((first, second));
    let log = || fs::read_to_string(installed.join("log")).unwrap();
    wait_until("the worker ends once nobody is connected", || !installed.join("socket").exists());
    assert_eq!(log().matches("serves as process").count(), 1, "{}", log());
    // Another one starts then.
    let third = connect();
    assert!(installed.join("socket").exists());
    drop(third);
    wait_until("the connections end", || {
        test.connections().iter().all(|process| !Command::new("kill").args(["-0", process]).output().unwrap().status.success())
    });
}

#[test]
fn it_makes_folders_as_the_user_would_and_answers_at_once() {
    let test = TestServer::new("");
    let (client, _) = client(&test);
    let folder = test.folder.path();
    // The connection is there after the first answer.
    block_on(client.ask(DescribeMachine {})).unwrap();
    for name in ["one", "two", "three"] {
        let made = folder.join(name);
        // Less than until the next sign of life, which may take an answer along that is held back.
        thread::sleep(Duration::from_millis(300));
        let start = Instant::now();
        block_on(client.ask(MakeFolder { folder: MachinePath::new(&made).on_machine() })).unwrap().unwrap();
        assert!(start.elapsed() < Duration::from_secs(1), "{:?}", start.elapsed());
        fs::create_dir(folder.join("mine")).ok();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode();
        assert_eq!(mode(&made), mode(&folder.join("mine")));
    }
}

#[test]
fn a_session_goes_on_after_its_connection_was_killed() {
    let test = TestServer::new("");
    let (client, made) = client(&test);
    let file = test.folder.path().join("ssh");
    assert_eq!(kinds_of(&client, &file), Some(1));
    let folder = MachinePath::new(test.folder.path()).on_machine();
    // It watches no repository, which it is told once.
    let mut watching = client.watch(WatchGitLog { folder });
    assert_eq!(block_on(watching.next()), Some(None));
    let is_new = Arc::new(AtomicUsize::new(0));
    let count = is_new.clone();
    client.on_new_session(move || _ = count.fetch_add(1, Ordering::Relaxed));
    for drops in 1..=3 {
        let last = test.connections().pop().unwrap();
        assert!(Command::new("kill").args(["-9", &last]).status().unwrap().success());
        assert_eq!(kinds_of(&client, &file), Some(1), "after {drops}");
        // On a busy computer a killed process may still pass a message on.
        wait_until("it connects again", || made.load(Ordering::Relaxed) == drops + 1);
    }
    assert_eq!((made.load(Ordering::Relaxed), is_new.load(Ordering::Relaxed)), (4, 0));
    let log = fs::read_to_string(test.installed().join("log")).unwrap();
    let process = log.lines().find_map(|line| line.split("serves as process ").nth(1)).unwrap().to_owned();
    // The worker is gone too, as when the server started again.
    assert!(Command::new("kill").args(["-9", &process]).status().unwrap().success());
    assert_eq!(kinds_of(&client, &file), Some(1));
    assert_eq!(is_new.load(Ordering::Relaxed), 1);
}

#[test]
fn a_session_ends_with_who_leaves() {
    let test = TestServer::new("");
    let (client, _) = client(&test);
    assert_eq!(kinds_of(&client, &std::env::current_exe().unwrap()), Some(1));
    let also = client.clone();
    client.leave();
    assert_eq!(kinds_of(&also, Path::new("/")), None);
    // It would wait for another connection for hours.
    wait_until("the worker ends", || !test.installed().join("socket").exists());
}

#[test]
fn it_trusts_what_it_was_told() {
    let test = TestServer::new("");
    let folder = fs::canonicalize(test.folder.path()).unwrap().join("project");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("file"), "text").unwrap();
    assert!(Command::new("git").args(["init", "-q"]).current_dir(&folder).status().unwrap().success());
    let folder = MachinePath::new(&folder).on_machine();
    let (client, _) = client(&test);
    let changes = || block_on(client.ask(ReadGitPending { folder: folder.clone() })).unwrap().is_some();
    assert!(!changes());
    client.tell_first(TrustFolders { trusted: vec![folder.clone()], ..Default::default() });
    assert!(changes());
    // The next worker is told again.
    let log = fs::read_to_string(test.installed().join("log")).unwrap();
    let process = log.lines().find_map(|line| line.split("serves as process ").nth(1)).unwrap().to_owned();
    assert!(Command::new("kill").args(["-9", &process]).status().unwrap().success());
    assert!(changes());
    client.tell_first(TrustFolders { not_trusted: vec![folder.clone()], ..Default::default() });
    assert!(!changes());
}

#[test]
fn what_is_wrong_is_told() {
    let failure = |test: &TestServer, connector: Connector| {
        let result = connector.connect(&server(), |_| (), Arc::new(drop), &Stop::default());
        assert!(!test.connections().is_empty());
        result.err().unwrap()
    };
    let refused = TestServer::new("echo 'me@example.test: Permission denied (publickey).' >&2; exit 255");
    assert_eq!(failure(&refused, refused.connector()), Failure::Refused("me@example.test: Permission denied (publickey).".into()));
    let quiet = TestServer::new("exit 1");
    assert_eq!(failure(&quiet, quiet.connector()), Failure::Refused("the connection was closed".into()));

    // A program rather than a function of the shell, which not every shell passes on.
    let unknown = TestServer::new(
        "mkdir -p \"$HOME/bin\"; echo 'echo Plan9' > \"$HOME/bin/uname\"; chmod +x \"$HOME/bin/uname\"; PATH=\"$HOME/bin:$PATH\"; export PATH",
    );
    let connector = Connector { worker: Box::new(|_, _| None), ..unknown.connector() };
    let failure_of_unknown = failure(&unknown, connector);
    assert_eq!(failure_of_unknown, Failure::Unsupported { system: "Plan9".into(), processor: "Plan9".into() });

    // What arrives isn't a worker.
    let broken = TestServer::new("");
    let connector = Connector { worker: Box::new(|_, _| Some(WorkerFile::new(b"no gzip".to_vec()))), ..broken.connector() };
    assert!(matches!(failure(&broken, connector), Failure::Refused(complaint) if complaint.contains("gzip")));
    assert_eq!(fs::read_dir(broken.installed()).unwrap().count(), 0);

    let missing = Connector { ssh: "/no/ssh".into(), ..broken.connector() };
    assert!(matches!(missing.connect(&server(), |_| (), Arc::new(drop), &Stop::default()), Err(Failure::NoSsh(_))));
}

#[test]
fn an_attempt_can_be_stopped() {
    let test = TestServer::new("sleep 30");
    let (stop, connector) = (Stop::default(), test.connector());
    let stopping = stop.clone();
    let start = Instant::now();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        stopping.stop();
    });
    assert_eq!(connector.connect(&server(), |_| (), Arc::new(drop), &stop).err(), Some(Failure::Stopped));
    assert!(start.elapsed() < Duration::from_secs(10));
    assert_eq!(connector.connect(&server(), |_| (), Arc::new(drop), &stop).err(), Some(Failure::Stopped));
}
