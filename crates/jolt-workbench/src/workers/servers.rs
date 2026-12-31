//! The connections to servers, through `ssh`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use futures::channel::mpsc;
use gpui::{App, Global, SharedString};
use jolt_protocol::{DescribeMachine, MachineDescription};
use jolt_remote::{Connector, Failure, Link, Listener, Question, Server, State, Step};
use jolt_settings::servers::{self, KeptServer};
use jolt_util::machine_path::Machine;
use jolt_util::machine_path::MachinePathBuf;

use super::WorkerClock;
use crate::OpenProjects;

/// A connection that is back this soon was never gone for the user.
const UNNOTICED: Duration = Duration::from_secs(2);
/// How long files can be edited after a connection dropped.
const EDITABLE: Duration = Duration::from_secs(30);

/// How the connections stand to the servers that Jolt has connected to, and what `ssh` asks the user.
#[derive(Default)]
pub(crate) struct Servers {
    descriptions: HashMap<Arc<str>, MachineDescription>,
    connections: HashMap<Arc<str>, Connection>,
    /// In the order in which they are to be answered.
    questions: Vec<(Arc<str>, Question)>,
    /// One that is kept once Jolt has connected to it.
    trying: Option<KeptServer>,
}

impl Global for Servers {}

struct Connection {
    state: State,
    changed: Instant,
    told: SystemTime,
    /// When the last one dropped, unless there is another.
    lost: Option<(Instant, SystemTime)>,
}

/// How a connection stands as the user sees it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Standing {
    /// Jolt hasn't connected since it started.
    NotConnected,
    /// `sent` says how much of the worker is there, in percent, while that is sent.
    Connecting {
        sent: Option<u8>,
    },
    Connected,
    /// It dropped. Jolt tries to connect again, at `next` if it isn't doing so.
    Lost {
        since: SystemTime,
        next: Option<Instant>,
    },
    /// Jolt can't connect without the user.
    Refused {
        failure: Failure,
        at: SystemTime,
    },
}

impl Standing {
    pub fn of(machine: &Machine, cx: &App) -> Self {
        let Machine::Server(name) = machine else { return Self::Connected };
        let connection = cx.try_global::<Servers>().and_then(|servers| servers.connections.get(name));
        connection.map_or(Self::NotConnected, Connection::standing)
    }

    /// Whether something is wrong that the list tells more about.
    pub fn is_trouble(&self) -> bool {
        matches!(self, Self::Lost { .. } | Self::Refused { .. })
    }

    /// What stands beside the name of the server.
    pub fn note(&self) -> Option<SharedString> {
        match self {
            Self::NotConnected => Some("Not connected".into()),
            Self::Connecting { sent: None } => Some("Connecting\u{2026}".into()),
            Self::Connecting { sent: Some(sent) } => Some(format!("Installing\u{2026} {sent} %").into()),
            Self::Connected => None,
            Self::Lost { .. } => Some("No connection".into()),
            Self::Refused { .. } => Some("Cannot connect".into()),
        }
    }
}

impl Connection {
    fn takes_changes(&self) -> bool {
        match self.state {
            State::Connected => true,
            State::Failed(_) => false,
            _ => self.lost.is_some_and(|(lost, _)| lost.elapsed() < EDITABLE),
        }
    }

    fn standing(&self) -> Standing {
        match (&self.state, self.lost) {
            (State::Connected, _) => Standing::Connected,
            (State::Failed(failure), _) => Standing::Refused { failure: failure.clone(), at: self.told },
            (_, Some((lost, _))) if lost.elapsed() < UNNOTICED => Standing::Connected,
            (State::Waiting(_, after), Some((_, since))) => Standing::Lost { since, next: Some(self.changed + *after) },
            (_, Some((_, since))) => Standing::Lost { since, next: None },
            (State::Waiting(_, after), None) => Standing::Lost { since: self.told, next: Some(self.changed + *after) },
            (State::Connecting { step: Step::Installing { sent, size }, .. }, None) => {
                Standing::Connecting { sent: Some((sent * 100 / size.max(&1)) as u8) }
            }
            _ => Standing::Connecting { sent: None },
        }
    }
}

/// What a server has said of itself since Jolt started.
pub(crate) fn description<'a>(machine: &Machine, cx: &'a App) -> Option<&'a MachineDescription> {
    let Machine::Server(name) = machine else { return None };
    cx.try_global::<Servers>()?.descriptions.get(name)
}

/// Asks a server what it is.
fn describe(name: Arc<str>, cx: &mut App) {
    let machine = Machine::Server(name.clone());
    let asked = super::ask_on(&machine, DescribeMachine {}, cx);
    cx.spawn(async move |cx| {
        let Some(description) = asked.await else { return };
        cx.update(|cx| {
            description.home.iter().for_each(|home| jolt_util::home::keep(machine.path(home)));
            cx.default_global::<Servers>().descriptions.insert(name, description);
        });
    })
    .detach();
}

/// Whether files on a computer can be changed.
pub(crate) fn takes_changes(machine: &Machine, cx: &App) -> bool {
    let Machine::Server(name) = machine else { return true };
    let connection = cx.try_global::<Servers>().and_then(|servers| servers.connections.get(name));
    connection.is_some_and(Connection::takes_changes)
}

/// Whether the computer's worker can answer now.
pub(crate) fn is_connected(machine: &Machine, cx: &App) -> bool {
    let Machine::Server(name) = machine else { return true };
    let connection = cx.try_global::<Servers>().and_then(|servers| servers.connections.get(name));
    connection.is_some_and(|connection| connection.state == State::Connected)
}

/// The servers that the user has added.
pub(crate) fn machines() -> Vec<Machine> {
    servers::all().into_iter().map(|server| Machine::Server(server.name.into())).collect()
}

/// A server as the settings have it, or as its name says.
pub(crate) fn find(name: &str) -> KeptServer {
    // What isn't in the settings may be in the user's SSH configuration.
    servers::find(name).unwrap_or_else(|| KeptServer { name: name.to_owned(), address: name.to_owned(), ..KeptServer::default() })
}

/// Has what shows the servers look at them again.
pub(crate) fn changed(cx: &mut App) {
    cx.default_global::<Servers>();
}

/// Connects to a server that isn't kept yet. It is once that has worked.
pub(crate) fn try_server(server: KeptServer, cx: &mut App) {
    let machine = Machine::Server(server.name.as_str().into());
    super::disconnect(&machine, cx);
    cx.default_global::<Servers>().trying = Some(server);
    super::connect(&machine, cx);
}

/// Gives up a server that [`try_server`] connects to.
pub(crate) fn stop_trying(cx: &mut App) {
    if let Some(server) = cx.default_global::<Servers>().trying.take() {
        super::disconnect(&Machine::Server(server.name.into()), cx);
    }
}

/// Where another connection to a kept server goes.
pub(crate) fn change_server(server: KeptServer, cx: &mut App) {
    let (name, to) = (server.name.clone(), address(&server));
    servers::keep(server);
    cx.default_global::<Servers>().descriptions.remove(name.as_str());
    if let Some(link) = super::link(&Machine::Server(name.into()), cx) {
        link.set_server(to);
        link.connect_now();
    }
    changed(cx);
}

/// The next question to show, with the server it is about: of any server, or of the one with that name.
pub(crate) fn next_question(name: Option<&str>, cx: &mut App) -> Option<(Arc<str>, Question)> {
    let is_of = |of: &(Arc<str>, Question)| name.is_none_or(|name| *of.0 == *name);
    let at = cx.try_global::<Servers>()?.questions.iter().position(is_of)?;
    Some(cx.global_mut::<Servers>().questions.remove(at))
}

/// Why Jolt can't connect to a server that it hasn't been connected to.
pub(crate) fn failure(name: &str, cx: &App) -> Option<Failure> {
    let connection = cx.try_global::<Servers>()?.connections.get(name)?;
    match &connection.state {
        State::Failed(failure) => Some(failure.clone()),
        State::Waiting(failure, _) if connection.lost.is_none() => Some(failure.clone()),
        _ => None,
    }
}

/// Whether `ssh` still waits for the answers to its questions, or for the user to do something.
pub(crate) fn is_logging_in(name: &str, cx: &App) -> bool {
    let connection = cx.try_global::<Servers>().and_then(|servers| servers.connections.get(name));
    connection.is_some_and(|connection| matches!(connection.state, State::Connecting { step: Step::LoggingIn, .. }))
}

/// What is told of a server's connection, on any thread.
pub(super) enum Event {
    /// The worker has forgotten what it was asked for.
    NewSession,
    Changed(State),
    Asked(Question),
}

pub(super) struct Told(pub mpsc::UnboundedSender<Event>);

impl Listener for Told {
    fn changed(&self, state: State) {
        // Nobody hears it once Jolt quits.
        drop(self.0.unbounded_send(Event::Changed(state)));
    }

    fn asked(&self, question: Question) {
        drop(self.0.unbounded_send(Event::Asked(question)));
    }
}

fn address(server: &KeptServer) -> Server {
    Server { address: server.address.clone(), port: server.port, passes_agent_on: server.passes_agent_on }
}

/// Connects to a server when it is asked to.
pub(super) fn link(name: &str, events: mpsc::UnboundedSender<Event>, clock: WorkerClock, cx: &App) -> Arc<Link<WorkerClock>> {
    let trying = cx.try_global::<Servers>().and_then(|servers| servers.trying.as_ref()).filter(|server| server.name == name);
    let server = address(&trying.cloned().unwrap_or_else(|| find(name)));
    let connector = Connector {
        // For tests.
        ssh: std::env::var_os("JOLT_SSH").map_or_else(|| "ssh".into(), Into::into),
        asks: std::env::current_exe().unwrap_or_default(),
        worker: Box::new(jolt_remote::worker_for),
    };
    Link::new(server, Arc::new(connector), Arc::new(Told(events)), clock)
}

pub(super) fn take(name: &Arc<str>, event: Event, cx: &mut App) {
    let servers = cx.default_global::<Servers>();
    match event {
        Event::Changed(state) => {
            // Each piece of a worker that is sent changes it.
            if !matches!(state, State::Connecting { step: Step::Installing { sent: 1.., .. }, .. }) {
                log::info!("{name}: {state:?}");
            }
            let (now, told) = (Instant::now(), SystemTime::now());
            let before = servers.connections.get(name);
            let lost = match (&state, before) {
                (State::Connected, _) | (_, None) => None,
                (_, Some(before)) if before.state == State::Connected => Some((now, told)),
                (_, Some(before)) => before.lost,
            };
            let is_lost = lost.is_some_and(|(at, _)| at == now);
            if state == State::Connected && !servers.descriptions.contains_key(name) {
                let name = name.clone();
                cx.defer(|cx| describe(name, cx));
            }
            if state == State::Connected {
                let machine = Machine::Server(name.clone());
                cx.defer(move |cx| {
                    let there = |root: &MachinePathBuf| root.machine() == machine;
                    let roots: Vec<_> = crate::open_project_folders(cx).into_iter().filter(there).collect();
                    roots.into_iter().for_each(|root| OpenProjects::ask_about_worktree(root, cx));
                });
            }
            let servers = cx.default_global::<Servers>();
            let is_kept = state == State::Connected && servers.trying.as_ref().is_some_and(|server| server.name == **name);
            servers.connections.insert(name.clone(), Connection { state, changed: now, told, lost });
            if is_kept && let Some(server) = servers.trying.take() {
                servers::keep(server);
            }
            if is_lost {
                cx.spawn(async move |cx| {
                    for after in [UNNOTICED, EDITABLE - UNNOTICED] {
                        cx.background_executor().timer(after).await;
                        cx.update(changed);
                    }
                })
                .detach();
            }
        }
        Event::NewSession => {}
        Event::Asked(question) => {
            servers.questions.push((name.clone(), question));
            // A dialog that connects to it takes the question before that.
            cx.defer(crate::connect_dialog::show_questions);
        }
    }
}

/// Nothing is known of a server that Jolt has disconnected from.
pub(super) fn forget(name: &str, cx: &mut App) {
    let servers = cx.default_global::<Servers>();
    servers.connections.remove(name);
    servers.questions.retain(|(of, _)| **of != *name);
}

/// Why Jolt can't connect, in a few words and in a sentence.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Problem {
    pub short: SharedString,
    pub text: SharedString,
}

impl Problem {
    pub fn of(failure: &Failure, server: &KeptServer) -> Self {
        let new = |short: &str, text: String| Self { short: short.to_owned().into(), text: text.into() };
        let name = &server.name;
        let complaint = match failure {
            Failure::Refused(complaint) => complaint,
            Failure::NoSsh(_) => return new("ssh cannot run", "The program ssh cannot run on this computer.".into()),
            Failure::Unsupported { system, processor } => {
                return new("System not supported", format!("Jolt has no worker for {system} on {processor}."));
            }
            Failure::Stopped => return new("Login cancelled", format!("The login to {name} was cancelled.")),
        };
        // `ssh: connect to host 10.0.4.12 port 22: Operation timed out`.
        let place = complaint.lines().find_map(|line| {
            let (host, rest) = line.split_once("connect to host ")?.1.split_once(" port ")?;
            Some(format!("{host} on port {}", rest.split_once(':')?.0))
        });
        let place = place.unwrap_or_else(|| name.clone());
        // `dana@box.lan: Permission denied (publickey).`
        let user = complaint.lines().find_map(|line| Some(line.split_once(": Permission denied")?.0.split_once('@')?.0));
        let user = user.map(|user| format!(" of the user {user}")).unwrap_or_default();
        let has = |texts: &[&str]| texts.iter().any(|text| complaint.contains(text));
        if has(&["REMOTE HOST IDENTIFICATION HAS CHANGED"]) {
            let text = format!(
                "The key of {name} is not the one in ~/.ssh/known_hosts. The server was set up again, or another computer answers."
            );
            return new("The host key has changed", text);
        }
        if has(&["Host key verification failed"]) {
            return new("The host key is not trusted", format!("The key of {name} is not trusted."));
        }
        if has(&["Permission denied (publickey)"]) {
            return new("The key was not accepted", format!("{name} did not accept the key{user}."));
        }
        if has(&["Permission denied", "Too many authentication failures"]) {
            return new("The login was not accepted", format!("{name} did not accept the login{user}."));
        }
        if has(&["Could not resolve hostname"]) {
            let host = complaint.split_once("Could not resolve hostname ").and_then(|(_, rest)| Some(rest.split_once(':')?.0));
            return new("Host not found", format!("The host {} was not found.", host.unwrap_or(name)));
        }
        if has(&["timed out"]) {
            return new("No answer", format!("No answer from {place}."));
        }
        if has(&["Connection refused"]) {
            return new("Connection refused", format!("Connection refused by {place}."));
        }
        if has(&["No route to host", "is unreachable"]) {
            return new("Host not reachable", format!("No route to {place}."));
        }
        new("Connection failed", format!("The connection to {name} failed."))
    }
}

/// What `ssh` said, to show with [`Problem`].
pub(crate) fn complaint(failure: &Failure) -> Option<SharedString> {
    match failure {
        Failure::Refused(complaint) | Failure::NoSsh(complaint) => Some(complaint.trim().to_owned().into()),
        Failure::Unsupported { .. } | Failure::Stopped => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_wrong_in_words() {
        let server = KeptServer { name: "box".into(), address: "dana@box.lan".into(), ..KeptServer::default() };
        let of = |complaint: &str| Problem::of(&Failure::Refused(complaint.into()), &server);
        assert_eq!(of("dana@box.lan: Permission denied (publickey).").text, "box did not accept the key of the user dana.");
        assert_eq!(of("dana@box.lan: Permission denied (publickey,password).").short, "The login was not accepted");
        let silent = of("ssh: connect to host 10.0.4.12 port 22: Operation timed out");
        assert_eq!((silent.short.as_ref(), silent.text.as_ref()), ("No answer", "No answer from 10.0.4.12 on port 22."));
        assert_eq!(of("something else").text, "The connection to box failed.");
    }

    #[test]
    fn how_a_dropped_connection_stands() {
        let ago = |seconds| Instant::now().checked_sub(Duration::from_secs(seconds)).unwrap();
        let told = SystemTime::now();
        let connection = |state, lost: u64| Connection { state, changed: ago(1), told, lost: Some((ago(lost), told)) };
        let waiting = || State::Waiting(Failure::Refused("gone".into()), Duration::from_secs(5));
        assert_eq!(connection(waiting(), 1).standing(), Standing::Connected);
        assert!(matches!(connection(waiting(), 3).standing(), Standing::Lost { next: Some(next), .. } if next > Instant::now()));
        let again = State::Connecting { step: Step::LoggingIn, again: true };
        assert_eq!(connection(again, 3).standing(), Standing::Lost { since: told, next: None });
        assert!(connection(State::Failed(Failure::Stopped), 1).standing().is_trouble());
        let editable = [1, 29, 31].map(|lost| connection(waiting(), lost).takes_changes());
        assert_eq!(editable, [true, true, false]);
        assert!(connection(State::Connected, 31).takes_changes());
        assert!(!connection(State::Failed(Failure::Stopped), 1).takes_changes());
        // The first connection.
        assert!(!Connection { lost: None, ..connection(waiting(), 1) }.takes_changes());
    }
}
