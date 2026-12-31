//! What `ssh` asks, such as for a password. It has no terminal, so it starts the program that `SSH_ASKPASS` names for each question, and
//! reads the answer from it. That program is Jolt itself, which passes the question on to the Jolt that runs, through a socket.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::thread;

#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
#[cfg(windows)]
use uds_windows::{UnixListener, UnixStream};

/// Names the socket.
const SOCKET_VARIABLE: &str = "JOLT_ASKPASS";
/// How `ssh` tells the kind of a question.
const HINT_VARIABLE: &str = "SSH_ASKPASS_PROMPT";
/// Longer texts are cut.
const LONGEST: u32 = 64 << 10;

/// What is to be answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuestionKind {
    /// Whether a server is the right one, whose key isn't known. The text has its fingerprint. The answer is `yes` or `no`.
    HostKey,
    /// Yes or no. `None` is no, everything else yes.
    Confirmation,
    /// A password of the user or for a key, which can be used again.
    Password,
    /// Something that the server wants to know, such as a code that is valid once.
    Other,
    /// There is nothing to answer, but something to do, such as touching a security key. `ssh` goes on by itself.
    Notice,
}

impl QuestionKind {
    fn of(text: &str, hint: &str) -> Self {
        let text = text.trim_end().to_lowercase();
        match hint {
            "confirm" => Self::Confirmation,
            "none" => Self::Notice,
            _ if text.contains("(yes/no") || text.contains("type 'yes', 'no'") => Self::HostKey,
            // `me@host's password:`, `(me@host) Password:` and `Enter passphrase for key '…':`.
            _ if text.ends_with("password:") || text.starts_with("enter passphrase for ") => Self::Password,
            _ => Self::Other,
        }
    }
}

pub struct Question {
    pub kind: QuestionKind,
    /// As `ssh` words it. The server may have written it.
    pub text: String,
    answer: Sender<Option<String>>,
    heard: Option<Heard>,
}

/// Is told the answer, before `ssh` is.
type Heard = Box<dyn FnOnce(Option<&str>) + Send>;

impl Question {
    /// `None` cancels the login. So does dropping the question, except for a notice.
    pub fn answer(mut self, answer: Option<String>) {
        self.give(answer);
    }

    fn give(&mut self, answer: Option<String>) {
        if let Some(heard) = self.heard.take() {
            heard(answer.as_deref());
        }
        // `ssh` may be gone.
        _ = self.answer.send(answer);
    }

    pub(crate) fn heard(mut self, heard: impl FnOnce(Option<&str>) + Send + 'static) -> Self {
        self.heard = Some(Box::new(heard));
        self
    }
}

impl Drop for Question {
    fn drop(&mut self) {
        if self.heard.is_some() {
            self.give(None);
        }
    }
}

/// Takes the questions of one `ssh`, for as long as this is kept.
pub(crate) struct Listening {
    /// Only the user can open it.
    folder: tempfile::TempDir,
}

impl Listening {
    pub fn start(asked: Arc<dyn Fn(Question) + Send + Sync>) -> io::Result<Self> {
        // The path of a socket has to be short, and that of the user's temporary folder may not be.
        let folder = tempfile::Builder::new().prefix("jolt-").tempdir_in(if cfg!(unix) {
            Path::new("/tmp").into()
        } else {
            std::env::temp_dir()
        })?;
        let listening = Self { folder };
        let listener = UnixListener::bind(listening.socket())?;
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                let asked = asked.clone();
                // Dropping `Listening` connects without asking anything.
                match read_question(&stream) {
                    Ok(Some((hint, text))) => drop(thread::spawn(move || take(stream, &hint, text, &*asked))),
                    _ => return,
                }
            }
        });
        Ok(listening)
    }

    fn socket(&self) -> PathBuf {
        self.folder.path().join("ask")
    }

    /// Has `ssh` ask `program`, which is to call [`answer_ssh`].
    pub fn variables(&self, program: &Path) -> [(&'static str, PathBuf); 3] {
        [("SSH_ASKPASS", program.into()), ("SSH_ASKPASS_REQUIRE", "force".into()), (SOCKET_VARIABLE, self.socket())]
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        drop(UnixStream::connect(self.socket()));
    }
}

fn take(mut stream: UnixStream, hint: &str, text: String, asked: &dyn Fn(Question)) {
    let (answer, answered) = channel();
    asked(Question { kind: QuestionKind::of(&text, hint), text, answer, heard: None });
    let result = match answered.recv().ok().flatten() {
        Some(answer) => write_text(&mut stream, "yes").and_then(|()| write_text(&mut stream, &answer)),
        None => write_text(&mut stream, "no"),
    };
    // `ssh` has ended meanwhile.
    drop(result);
}

fn read_question(mut stream: &UnixStream) -> io::Result<Option<(String, String)>> {
    let Some(hint) = read_text(&mut stream)? else { return Ok(None) };
    Ok(read_text(&mut stream)?.map(|text| (hint, text)))
}

fn write_text(stream: &mut impl Write, text: &str) -> io::Result<()> {
    let text = &text.as_bytes()[..text.len().min(LONGEST as usize)];
    stream.write_all(&(text.len() as u32).to_le_bytes())?;
    stream.write_all(text)?;
    stream.flush()
}

fn read_text(stream: &mut impl Read) -> io::Result<Option<String>> {
    let mut length = [0; 4];
    match stream.read_exact(&mut length) {
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        result => result?,
    }
    let length = u32::from_le_bytes(length);
    if length > LONGEST {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut text = vec![0; length as usize];
    stream.read_exact(&mut text)?;
    Ok(Some(String::from_utf8_lossy(&text).into_owned()))
}

/// Goes first in Jolt's `main`: does what `ssh` starts it for, if that has started it. The program ends with what this gives.
pub fn answer_ssh() -> Option<ExitCode> {
    let socket = std::env::var_os(SOCKET_VARIABLE)?;
    let text = std::env::args_os().nth(1).unwrap_or_default();
    let hint = std::env::var(HINT_VARIABLE).unwrap_or_default();
    let ask = || -> io::Result<Option<String>> {
        let mut stream = UnixStream::connect(&socket)?;
        write_text(&mut stream, &hint)?;
        write_text(&mut stream, &text.to_string_lossy())?;
        if read_text(&mut stream)?.as_deref() == Some("yes") { read_text(&mut stream) } else { Ok(None) }
    };
    Some(match ask() {
        Ok(Some(answer)) if writeln!(io::stdout(), "{answer}").is_ok() => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_are_told_apart() {
        let kind = |text| QuestionKind::of(text, "");
        let host = "The authenticity of host 'example.test (192.0.2.1)' can't be established.\nED25519 key fingerprint is SHA256:abc.\n\
                    Are you sure you want to continue connecting (yes/no/[fingerprint])? ";
        assert_eq!(kind(host), QuestionKind::HostKey);
        assert_eq!(kind("Please type 'yes', 'no' or the fingerprint: "), QuestionKind::HostKey);
        assert_eq!(kind("me@example.test's password: "), QuestionKind::Password);
        assert_eq!(kind("(me@example.test) Password: "), QuestionKind::Password);
        assert_eq!(kind("Enter passphrase for key '/Users/me/.ssh/id_ed25519': "), QuestionKind::Password);
        assert_eq!(kind("(me@example.test) Verification code: "), QuestionKind::Other);
        assert_eq!(kind("(me@example.test) One-time password (OATH) for `me': "), QuestionKind::Other);
        assert_eq!(QuestionKind::of("Allow use of key?", "confirm"), QuestionKind::Confirmation);
        assert_eq!(QuestionKind::of("Confirm user presence for key", "none"), QuestionKind::Notice);
    }
}
