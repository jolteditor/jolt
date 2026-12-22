// Copyright 2000-2026 JetBrains s.r.o. and contributors. Use of this source code is governed by the Apache 2.0 license.
// Modified by the Jolt authors: ported to Rust from these files in intellij-community:
// - platform/lsp-impl/src/impl/connector/Lsp4jServerConnectorStdio.kt
// - platform/lsp-impl/src/impl/connector/Lsp4jServerConnectorUtil.kt

//! A server's process and its streams.

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// `stopProcess`: how long a server may take to exit by itself.
const EXIT_TIMEOUT: Duration = Duration::from_secs(1);
const EXIT_POLL: Duration = Duration::from_millis(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Added to the user's environment.
    pub env: Vec<(String, String)>,
    /// Where it runs: the project's folder.
    pub folder: PathBuf,
}

/// The two streams messages go through, and the process behind them, if there is one.
pub(crate) struct Connection {
    pub input: Box<dyn Write + Send>,
    pub output: Box<dyn Read + Send>,
    pub errors: Box<dyn Read + Send>,
    pub process: Option<Child>,
}

impl ServerCommand {
    pub(crate) fn connect(&self) -> io::Result<Connection> {
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .envs(jolt_env::variables())
            .envs(self.env.iter().map(|(name, value)| (name, value)))
            .current_dir(&self.folder);
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut process = command.spawn()?;
        let missing = || io::Error::other("the process has no pipes");
        Ok(Connection {
            input: Box::new(process.stdin.take().ok_or_else(missing)?),
            output: Box::new(process.stdout.take().ok_or_else(missing)?),
            errors: Box::new(process.stderr.take().ok_or_else(missing)?),
            process: Some(process),
        })
    }
}

/// Waits for the process to exit, now that its input is closed, and kills one that doesn't.
pub(crate) fn terminate(mut process: Child) {
    let start = Instant::now();
    while start.elapsed() < EXIT_TIMEOUT {
        match process.try_wait() {
            Ok(None) => thread::sleep(EXIT_POLL),
            _ => return,
        }
    }
    log::info!("LSP server process {} did not exit in time: killing it", process.id());
    let _ = process.kill();
    let _ = process.wait();
}
