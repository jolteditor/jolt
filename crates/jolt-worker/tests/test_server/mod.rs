//! A server for tests. A script takes the place of `ssh` and of the server: it runs what it is given in another home folder.

#![allow(dead_code, reason = "each test file uses other parts")]

use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use futures::FutureExt as _;
use futures::executor::block_on;
use jolt_protocol::{Client, Pipe, Timers};
use jolt_remote::{Connector, Server, Stop, WorkerFile};

pub struct TestServer {
    pub folder: tempfile::TempDir,
}

impl TestServer {
    /// `before` runs in the place of the login shell's startup files.
    pub fn new(before: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path().join("a home folder");
        fs::create_dir(&home).unwrap();
        let ssh = folder.path().join("ssh");
        let script = format!(
            "#!/bin/sh\necho $$ >> \"{0}/started\"\nwhile test \"$1\" != --; do shift; done\nshift 2\n\
             export HOME=\"{0}/a home folder\" SHELL=${{JOLT_TEST_SHELL:-/bin/sh}} JOLT_WORKER_WAITS=0.5\n{before}\nexec sh -c \"$1\"\n",
            folder.path().display()
        );
        fs::write(&ssh, script).unwrap();
        fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
        Self { folder }
    }

    pub fn connector(&self) -> Connector {
        Connector { ssh: self.folder.path().join("ssh"), asks: "jolt".into(), worker: Box::new(|_, _| Some(worker())) }
    }

    /// The processes that were started as `ssh`, which the worker's connections are by now.
    pub fn connections(&self) -> Vec<String> {
        fs::read_to_string(self.folder.path().join("started")).unwrap_or_default().lines().map(str::to_owned).collect()
    }

    /// What there is of the worker.
    pub fn installed(&self) -> PathBuf {
        let workers = self.folder.path().join("a home folder/.jolt/workers");
        let mut folders: Vec<_> = fs::read_dir(workers).unwrap().map(|entry| entry.unwrap().path()).collect();
        assert_eq!(folders.len(), 1);
        folders.pop().unwrap()
    }
}

/// The program as the test has it, packed.
pub fn worker() -> WorkerFile {
    static PACKED: OnceLock<WorkerFile> = OnceLock::new();
    let pack = || {
        let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        packed.write_all(&fs::read(env!("CARGO_BIN_EXE_jolt-worker")).unwrap()).unwrap();
        WorkerFile::new(packed.finish().unwrap())
    };
    PACKED.get_or_init(pack).clone()
}

pub fn server() -> Server {
    Server { address: "me@example.test".into(), ..Server::default() }
}

pub fn wait_until(what: &str, is_so: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < Duration::from_secs(20), "{what}");
        thread::sleep(Duration::from_millis(20));
    }
}

pub fn run(future: impl Future<Output = ()> + Send + 'static) {
    thread::spawn(|| block_on(future));
}

/// A client whose connections are made as Jolt makes them, and how many were made.
pub fn client(test: &TestServer) -> (Client, Arc<AtomicUsize>) {
    client_through(test, |pipe| pipe)
}

/// `link` can change each connection.
pub fn client_through(test: &TestServer, link: impl Fn(Pipe) -> Pipe + Clone + Send + Sync + 'static) -> (Client, Arc<AtomicUsize>) {
    let (connector, made) = (Arc::new(test.connector()), Arc::new(AtomicUsize::new(0)));
    let count = made.clone();
    let connect = move || {
        let (connector, count, link) = (connector.clone(), count.clone(), link.clone());
        async move {
            let pipe =
                connector.connect(&server(), |_| (), Arc::new(drop), &Stop::default()).inspect_err(|error| eprintln!("{error}")).ok()?;
            count.fetch_add(1, Ordering::Relaxed);
            Some(link(pipe))
        }
        .boxed()
    };
    let (pipe, later, connection) = jolt_protocol::sessions(Timers::start(), connect);
    let (client, answers) = Client::new(pipe, later);
    run(connection);
    run(answers);
    (client, made)
}
