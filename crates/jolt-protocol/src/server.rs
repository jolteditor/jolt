//! The worker's side of a connection.

use std::sync::Arc;

use futures::future::BoxFuture;

use crate::messages::{Answers, Greeting, Request};
use crate::pipe::{Message, Pipe};
use crate::wire;

/// Answers requests until the connection ends. `spawn` runs the task that answers one, which may take long and blocks its
/// thread meanwhile.
pub async fn serve(pipe: Pipe, worker: Arc<impl Answers>, spawn: impl Fn(BoxFuture<'static, ()>)) {
    let Pipe { outgoing, incoming } = pipe;
    let ours = Greeting::of_worker();
    // Sending fails if nobody is there any more to get it.
    drop(outgoing.try_send(wire::encoded(wire::envelope::Kind::Greeting(ours.clone().into()))));
    while let Ok(message) = incoming.recv().await {
        let request = match wire::decoded(&message) {
            Ok(Some(wire::envelope::Kind::Request(request))) => request,
            // The other side has ours, and says it if the two don't fit.
            Ok(Some(wire::envelope::Kind::Greeting(client))) if ours.fits(&client.clone().into()) => continue,
            Ok(Some(_)) => return,
            // A newer Jolt can do without an answer to what isn't a request.
            Ok(None) => continue,
            Err(error) => return log::error!("a message can't be read: {error}"),
        };
        let number = request.number;
        let refuse = |kind| drop(outgoing.try_send(response(number, kind)));
        match request.kind.map(Request::decoded) {
            Some(Ok(request)) => {
                let (worker, outgoing) = (worker.clone(), outgoing.clone());
                spawn(Box::pin(async move { drop(outgoing.try_send(response(number, worker.answer(request).encoded()))) }));
            }
            Some(Err(unknown)) => {
                log::error!("a request has no valid {unknown}");
                refuse(wire::response::Kind::Invalid(wire::Invalid { what: unknown.to_string() }));
            }
            None => refuse(wire::response::Kind::NotSupported(wire::NotSupported {})),
        }
    }
}

fn response(number: u64, kind: wire::response::Kind) -> Message {
    wire::encoded(wire::envelope::Kind::Response(wire::Response { number, kind: Some(kind) }))
}
