//! One connection: passes on what comes from Jolt and from the worker, which it starts if none runs.

use std::fs::File;
use std::io::{self, Read, Write as _};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// How long the worker may take to start. It asks the login shell for the user's environment, whose startup files may take long.
const STARTS_WITHIN: Duration = Duration::from_secs(30);

pub fn run(program: &Path) -> io::Result<()> {
    let worker = worker(program)?;
    let (from_jolt, to_jolt) = (file(io::stdin())?, file(io::stdout())?);
    (&to_jolt).write_all(format!("{}\n", jolt_protocol::READY).as_bytes())?;
    let from_worker = worker.try_clone()?;
    // The end of one direction ends the program, and so the other.
    let passing = thread::spawn(move || pass_on(from_jolt, worker));
    thread::spawn(move || {
        pass_on(from_worker, to_jolt);
        std::process::exit(0);
    });
    drop(passing.join());
    Ok(())
}

/// `io::copy` has Linux move the bytes (`splice`), which can hold them back until more come: an answer arrived seconds late.
fn pass_on(mut from: impl Read, mut to: impl io::Write) {
    let mut buffer = vec![0; 64 << 10];
    loop {
        match from.read(&mut buffer) {
            Ok(0) => break,
            Ok(length) => {
                if to.write_all(&buffer[..length]).is_err() {
                    break;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
}

/// Not through the buffers of the standard streams.
fn file(stream: impl AsFd) -> io::Result<File> {
    Ok(stream.as_fd().try_clone_to_owned()?.into())
}

fn worker(program: &Path) -> io::Result<UnixStream> {
    let folder = super::folder(program)?;
    if let Ok(worker) = super::connect(folder) {
        return Ok(worker);
    }
    let mut serves = Command::new(program).arg("serve").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    let start = Instant::now();
    loop {
        match super::connect(folder) {
            Ok(worker) => return Ok(worker),
            // It ends at once if another connection has started one too.
            Err(error) if start.elapsed() > STARTS_WITHIN => {
                return Err(io::Error::new(error.kind(), format!("the worker did not start: {error}")));
            }
            Err(_) => {}
        }
        if let Some(status) = serves.try_wait()?
            && !status.success()
        {
            let log = std::fs::read_to_string(folder.join("log")).unwrap_or_default();
            return Err(io::Error::other(format!("the worker did not start ({status})\n{}", log.trim_end())));
        }
        thread::sleep(Duration::from_millis(10));
    }
}
