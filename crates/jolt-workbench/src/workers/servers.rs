//! The connections to servers, through `ssh`.

use std::collections::HashMap;
use std::sync::Arc;

use futures::channel::mpsc;
use gpui::{App, Global};
use jolt_remote::{Connector, Link, Listener, Question, Server, State, Step};

use super::WorkerClock;

/// How the connections stand to the servers that Jolt has connected to, and what `ssh` asks the user.
#[derive(Default)]
pub struct Servers {
    states: HashMap<Arc<str>, State>,
    /// In the order in which they are to be answered.
    questions: Vec<(Arc<str>, Question)>,
}

impl Global for Servers {}

impl Servers {
    /// `None` if Jolt hasn't connected to the server since it started.
    pub fn state<'a>(name: &str, cx: &'a App) -> Option<&'a State> {
        cx.try_global::<Self>()?.states.get(name)
    }

    /// The next question to show, with the server it is about.
    pub fn next_question(cx: &mut App) -> Option<(Arc<str>, Question)> {
        let has_one = cx.try_global::<Self>().is_some_and(|servers| !servers.questions.is_empty());
        has_one.then(|| cx.global_mut::<Self>().questions.remove(0))
    }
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

/// Connects to a server when it is asked to.
pub(super) fn link(name: &str, events: mpsc::UnboundedSender<Event>, clock: WorkerClock) -> Arc<Link<WorkerClock>> {
    let kept = jolt_settings::servers::find(name);
    let server = Server {
        // What isn't in the settings may be in the user's SSH configuration.
        address: kept.as_ref().map_or_else(|| name.to_owned(), |kept| kept.address.clone()),
        port: kept.as_ref().and_then(|kept| kept.port),
        passes_agent_on: kept.is_some_and(|kept| kept.passes_agent_on),
    };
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
            servers.states.insert(name.clone(), state);
        }
        Event::NewSession => {}
        Event::Asked(question) => servers.questions.push((name.clone(), question)),
    }
}
