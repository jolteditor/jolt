//! The window that shows how an update goes: one more copy of the program, which the helper starts with [`SHOW`]. The helper
//! writes [`News`] to its standard input and reads [`Answer`]s from its output, a line of JSON each. It closes the window by
//! ending the input. An update goes on without a window, should there be none or should it fail.

use std::cell::Cell;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, ensure};
use semver::Version;
use serde::{Deserialize, Serialize};

/// The only argument of the copy that shows the window.
pub const SHOW: &str = "--show-update";
const LONGEST_CLOSE: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum News {
    /// Comes first.
    Versions {
        from: Version,
        to: Version,
    },
    Stage(Stage),
    /// The update failed, and `back` tells whether the old version is there as before. Wants an [`Answer::Read`].
    Failed {
        reason: String,
        back: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Stage {
    /// For Jolt to quit.
    Waiting,
    Installing,
    Reverting,
    /// The new version, or the old one again. From here on the update can't be cancelled.
    Starting,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Answer {
    /// The user is asked whether to cancel. The helper doesn't go on to the next stage meanwhile.
    Pause,
    Continue,
    Abort,
    /// The user has read why it failed.
    Read,
}

/// The helper's end.
pub(crate) struct Window {
    child: Child,
    input: ChildStdin,
    answers: Receiver<Answer>,
    /// Its output has ended, and so has it: its input may still take news for a moment.
    has_ended: Cell<bool>,
}

impl Window {
    pub fn open(program: &Path) -> Result<Self> {
        let mut command = Command::new(program);
        command.arg(SHOW).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = command.spawn()?;
        let input = child.stdin.take().context("no input")?;
        let output = BufReader::new(child.stdout.take().context("no output")?);
        let (sender, answers) = channel();
        // Ends with the window.
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                if let Ok(answer) = serde_json::from_str(&line)
                    && sender.send(answer).is_err()
                {
                    break;
                }
            }
        });
        Ok(Self { child, input, answers, has_ended: Cell::new(false) })
    }

    pub fn tell(&mut self, news: &News) -> Result<()> {
        ensure!(!self.has_ended.get(), "it has ended");
        let mut line = serde_json::to_string(news)?;
        line.push('\n');
        Ok(self.input.write_all(line.as_bytes())?)
    }

    /// Whether the user has cancelled the update. Waits while they are being asked. `SwingUpdaterUI.checkCancelled`.
    pub fn is_aborted(&self) -> bool {
        let mut paused = false;
        loop {
            // A window that has ended asks nothing any more.
            let answer = if paused { self.answers.recv().map_err(TryRecvError::from) } else { self.answers.try_recv() };
            match answer {
                Ok(Answer::Abort) => return true,
                Ok(answer) => paused = answer == Answer::Pause,
                Err(error) => {
                    self.has_ended.set(error == TryRecvError::Disconnected);
                    return false;
                }
            }
        }
    }

    /// Whether the user has read the last news. Not if the window ended before that.
    pub fn is_read(&self) -> bool {
        self.answers.iter().any(|answer| answer == Answer::Read)
    }

    /// Waits until it is gone, so that nothing of it is left when the next program shows.
    pub fn close(mut self) {
        drop(self.input);
        let start = Instant::now();
        while matches!(self.child.try_wait(), Ok(None)) {
            if start.elapsed() > LONGEST_CLOSE {
                _ = self.child.kill();
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

pub fn is_asked_to_show() -> bool {
    std::env::args_os().nth(1).is_some_and(|argument| argument == SHOW)
}

/// The news for the window that this program shows. They end when the window has to go.
pub fn news() -> impl Iterator<Item = News> {
    std::io::stdin().lines().map_while(Result::ok).filter_map(|line| serde_json::from_str(&line).ok())
}

pub fn answer(answer: Answer) {
    let mut line = serde_json::to_string(&answer).unwrap_or_default();
    line.push('\n');
    // Without a helper there is nobody to tell.
    _ = std::io::stdout().write_all(line.as_bytes()).and_then(|()| std::io::stdout().flush());
}
