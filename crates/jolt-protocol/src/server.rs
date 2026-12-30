//! The worker's side of a connection.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use futures::future::BoxFuture;
use jolt_git::Progress;

use crate::convert::Field as _;
use crate::messages::{Answers, Greeting, Request};
use crate::pipe::{Message, Pipe};
use crate::wire;

/// Answers requests until the connection ends. `spawn` runs the task that answers one, which may take long and blocks its
/// thread meanwhile.
pub async fn serve(pipe: Pipe, worker: Arc<impl Answers>, spawn: impl Fn(BoxFuture<'static, ()>)) {
    let Pipe { outgoing, incoming } = pipe;
    let ours = Greeting::of_worker();
    let running = Arc::new(Mutex::new(HashMap::<u64, Progress>::new()));
    // Sending fails if nobody is there any more to get it.
    drop(outgoing.try_send(wire::encoded(wire::envelope::Kind::Greeting(ours.clone().into_wire()))));
    while let Ok(message) = incoming.recv().await {
        let request = match wire::decoded(&message) {
            Ok(Some(wire::envelope::Kind::Request(request))) => request,
            // The other side has ours, and says it if the two don't fit.
            Ok(Some(wire::envelope::Kind::Greeting(client))) => match Greeting::from_wire(client) {
                Ok(client) if !ours.fits(&client) => return,
                _ => continue,
            },
            Ok(Some(wire::envelope::Kind::Cancel(wire::Cancel { number }))) => {
                if let Some(progress) = lock(&running).get(&number) {
                    progress.cancel();
                }
                continue;
            }
            Ok(Some(wire::envelope::Kind::Response(_) | wire::envelope::Kind::Progress(_))) => return,
            // A newer Jolt can do without an answer to what isn't a request.
            Ok(None) => continue,
            Err(error) => return log::error!("a message can't be read: {error}"),
        };
        let number = request.number;
        let refuse = |kind| drop(outgoing.try_send(response(number, kind)));
        match request.kind.map(Request::decoded) {
            Some(Ok(request)) => {
                let progress = Progress::default();
                let reports = outgoing.clone();
                progress.on_line(move |line| {
                    let line = wire::Progress { number, line: line.to_owned() };
                    drop(reports.try_send(wire::encoded(wire::envelope::Kind::Progress(line))));
                });
                lock(&running).insert(number, progress.clone());
                let (worker, outgoing, running) = (worker.clone(), outgoing.clone(), running.clone());
                spawn(Box::pin(async move {
                    let is_awaited = request.changes();
                    // It may be cancelled before it starts.
                    let answer = (is_awaited || !progress.is_cancelled()).then(|| worker.answer(request, &progress));
                    lock(&running).remove(&number);
                    if let Some(answer) = answer.filter(|_| is_awaited || !progress.is_cancelled()) {
                        drop(outgoing.try_send(response(number, answer.encoded())));
                    }
                }));
            }
            Some(Err(unknown)) => {
                log::error!("a request has no valid {unknown}");
                refuse(wire::response::Kind::Invalid(wire::Invalid { what: unknown.to_string() }));
            }
            None => refuse(wire::response::Kind::NotSupported(wire::NotSupported {})),
        }
    }
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|e| e.into_inner())
}

fn response(number: u64, kind: wire::response::Kind) -> Message {
    wire::encoded(wire::envelope::Kind::Response(wire::Response { number, kind: Some(kind) }))
}
