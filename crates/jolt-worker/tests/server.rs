//! The worker as a program for servers, which `jolt-remote` brings there.
#![cfg(unix)]

mod test_server;

use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use futures::executor::block_on;
use jolt_protocol::{Client, DescribeMachine, MachinePath, MakeFolder, ReadGitPending, ReadPathKinds, TrustFolders, WatchGitLog};
use jolt_remote::{Connector, Failure, Step, Stop, WorkerFile};
use test_server::{TestServer, client, server, wait_until};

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
