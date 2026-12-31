//! What `ssh` asks, with a script in its place. It asks this program, as it asks Jolt.

#[cfg(unix)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use futures::executor::block_on;
    use jolt_protocol::Timers;
    use jolt_remote::{Connector, Failure, Link, Listener, Question, QuestionKind, Server, State, WorkerFile};

    struct User {
        answers: Mutex<Vec<Option<&'static str>>>,
        asked: Mutex<Vec<(QuestionKind, String)>>,
        states: Mutex<Vec<State>>,
    }

    impl Listener for User {
        fn changed(&self, state: State) {
            if !matches!(state, State::Connecting { .. }) {
                self.states.lock().unwrap().push(state);
            }
        }

        fn asked(&self, question: Question) {
            self.asked.lock().unwrap().push((question.kind, question.text.clone()));
            question.answer(self.answers.lock().unwrap().remove(0).map(str::to_owned));
        }
    }

    impl User {
        fn take_asked(&self) -> Vec<(QuestionKind, String)> {
            std::mem::take(&mut self.asked.lock().unwrap())
        }

        fn take_states(&self) -> Vec<State> {
            std::mem::take(&mut self.states.lock().unwrap())
        }
    }

    /// A link to a server that a script logs in to. `folder` has what is right there.
    fn link(folder: &std::path::Path, answers: &[Option<&'static str>]) -> (Arc<Link<Timers>>, Arc<User>) {
        let ssh = folder.join("ssh");
        let script = r#"#!/bin/sh
cd "$(dirname "$0")"
test -e unreachable && { echo "ssh: connect to host example.test port 22: Network is unreachable" >&2; exit 255; }
test -e known || {
    answer=$("$SSH_ASKPASS" "The authenticity of host 'example.test' can't be established. Continue (yes/no/[fingerprint])? ") || exit 255
    test "$answer" = yes || { echo "Host key verification failed." >&2; exit 255; }
    touch known
}
tries=0
until test "$("$SSH_ASKPASS" "me@example.test's password: ")" = "$(cat password)"; do
    tries=$((tries + 1))
    test $tries = 3 && { echo "me@example.test: Permission denied (password)." >&2; exit 255; }
done
echo "jolt-system 1 Linux x86_64"
read -r hash size
echo "jolt-worker 1 there"
echo "jolt-worker ready"
exec cat
"#;
        fs::write(&ssh, script).unwrap();
        fs::set_permissions(&ssh, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(folder.join("password"), "secret \u{e9}'\"").unwrap();
        let connector =
            Connector { ssh, asks: std::env::current_exe().unwrap(), worker: Box::new(|_, _| Some(WorkerFile::new(Vec::new()))) };
        let user = Arc::new(User { answers: Mutex::new(answers.to_vec()), asked: Mutex::default(), states: Mutex::default() });
        let server = Server { address: "me@example.test".into(), ..Server::default() };
        (Link::new(server, Arc::new(connector), user.clone(), Timers::start()), user)
    }

    const RIGHT: Option<&str> = Some("secret \u{e9}'\"");
    const PASSWORD: (QuestionKind, &str) = (QuestionKind::Password, "me@example.test's password: ");

    fn kinds(asked: &[(QuestionKind, String)]) -> Vec<QuestionKind> {
        asked.iter().map(|(kind, _)| *kind).collect()
    }

    pub fn a_password_is_asked_for_once() {
        let folder = tempfile::tempdir().unwrap();
        let (link, user) = link(folder.path(), &[Some("yes"), Some("wrong"), RIGHT, Some("new")]);
        let pipe = block_on(link.clone().connect()).unwrap();
        pipe.outgoing.try_send("echo".into()).unwrap();
        assert_eq!(pipe.incoming.recv_blocking().unwrap().bytes, "echo");
        let asked = user.take_asked();
        assert_eq!(kinds(&asked), [QuestionKind::HostKey, QuestionKind::Password, QuestionKind::Password]);
        assert_eq!((asked[1].0, asked[1].1.as_str()), PASSWORD);
        drop(pipe);
        // It is known now.
        drop(block_on(link.clone().connect()).unwrap());
        assert_eq!((user.take_asked().len(), user.take_states()), (0, vec![State::Connected, State::Connected]));
        // It was changed on the server.
        fs::write(folder.path().join("password"), "new").unwrap();
        drop(block_on(link.clone().connect()).unwrap());
        assert_eq!(kinds(&user.take_asked()), [QuestionKind::Password]);
        drop(block_on(link.connect()).unwrap());
        assert_eq!(user.take_asked(), []);
    }

    pub fn only_the_user_goes_on_after_a_refusal() {
        let folder = tempfile::tempdir().unwrap();
        let wrong = Some("wrong");
        let (link, user) = link(folder.path(), &[Some("no"), Some("yes"), None, wrong, wrong, wrong, RIGHT]);
        let connected = std::thread::spawn({
            let link = link.clone();
            move || block_on(link.connect()).is_some()
        });
        let failure = || {
            loop {
                match user.take_states().pop() {
                    Some(State::Failed(failure)) => return failure,
                    Some(state) => panic!("{state:?}"),
                    None => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        };
        assert_eq!(failure(), Failure::Refused("Host key verification failed.".into()));
        link.connect_now();
        assert_eq!(failure(), Failure::Stopped);
        link.connect_now();
        assert_eq!(failure(), Failure::Refused("me@example.test: Permission denied (password).".into()));
        link.connect_now();
        assert!(connected.join().unwrap());
    }

    pub fn a_dropped_connection_is_tried_again() {
        let folder = tempfile::tempdir().unwrap();
        let (link, user) = link(folder.path(), &[Some("yes"), RIGHT]);
        let unreachable = folder.path().join("unreachable");
        drop(block_on(link.clone().connect()).unwrap());
        fs::write(&unreachable, "").unwrap();
        let connected = std::thread::spawn({
            let link = link.clone();
            move || block_on(link.connect()).is_some()
        });
        let complaint = "ssh: connect to host example.test port 22: Network is unreachable";
        let waiting = State::Waiting(Failure::Refused(complaint.into()), Duration::from_secs(5));
        while user.states.lock().unwrap().last() != Some(&waiting) {
            std::thread::sleep(Duration::from_millis(5));
        }
        fs::remove_file(&unreachable).unwrap();
        // Rather than in some seconds.
        link.connect_now();
        assert!(connected.join().unwrap());
        assert_eq!(user.take_states(), [State::Connected, waiting, State::Connected]);
        assert_eq!(user.take_asked().len(), 2);
        link.close();
        assert!(block_on(link.connect()).is_none());
    }
}

fn main() -> std::process::ExitCode {
    if let Some(code) = jolt_remote::answer_ssh() {
        return code;
    }
    #[cfg(unix)]
    for (name, test) in [
        ("a_password_is_asked_for_once", tests::a_password_is_asked_for_once as fn()),
        ("only_the_user_goes_on_after_a_refusal", tests::only_the_user_goes_on_after_a_refusal),
        ("a_dropped_connection_is_tried_again", tests::a_dropped_connection_is_tried_again),
    ] {
        let start = std::time::Instant::now();
        test();
        println!("test {name} ... ok ({:.1?})", start.elapsed());
    }
    std::process::ExitCode::SUCCESS
}
