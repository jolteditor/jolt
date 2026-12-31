//! What carries the messages between the two sides.

use async_channel::{Receiver, Sender};
use futures::StreamExt as _;
use futures::future::Either;
use futures::stream::FuturesOrdered;

/// A message as it is sent. Its clones share what is in it.
pub use crate::sending::Message;

/// One side's end of a connection. Messages arrive in the order that they were sent in.
pub struct Pipe {
    pub outgoing: Sender<Message>,
    pub incoming: Receiver<Message>,
}

/// The two ends of a connection within this process.
pub fn pipe() -> (Pipe, Pipe) {
    let (to_worker, from_client) = async_channel::unbounded();
    let (to_client, from_worker) = async_channel::unbounded();
    (Pipe { outgoing: to_worker, incoming: from_worker }, Pipe { outgoing: to_client, incoming: from_client })
}

/// Makes a connection as slow as one to another computer: its messages arrive after what `wait` waits for. The task has to run
/// for as long as the connection is used.
pub fn delay<W: Future<Output = ()>>(pipe: Pipe, wait: impl Fn() -> W) -> (Pipe, impl Future<Output = ()>) {
    let Pipe { outgoing, incoming } = pipe;
    let (to_delay, sent) = async_channel::unbounded();
    let (delayed, received) = async_channel::unbounded();
    let task = async move {
        futures::join!(carry(sent, outgoing, &wait), carry(incoming, delayed, &wait));
    };
    (Pipe { outgoing: to_delay, incoming: received }, task)
}

/// Makes a connection drop after so many messages, whichever way they go. What is on its way then is lost. The task has to run for
/// as long as the connection is used.
pub fn drop_after(pipe: Pipe, messages: usize) -> (Pipe, impl Future<Output = ()>) {
    let Pipe { outgoing, incoming } = pipe;
    let (to_drop, sent) = async_channel::unbounded::<Message>();
    let (passed, received) = async_channel::unbounded();
    let task = async move {
        for _ in 0..messages {
            let next = futures::future::select(Box::pin(sent.recv()), Box::pin(incoming.recv())).await;
            let is_lost = match next {
                Either::Left((message, _)) => message.map_or(true, |message| outgoing.try_send(message).is_err()),
                Either::Right((message, _)) => message.map_or(true, |message| passed.try_send(message).is_err()),
            };
            if is_lost {
                return;
            }
        }
    };
    (Pipe { outgoing: to_drop, incoming: received }, task)
}

async fn carry<W: Future<Output = ()>>(from: Receiver<Message>, to: Sender<Message>, wait: impl Fn() -> W) {
    let mut on_the_way = FuturesOrdered::new();
    let mut from = Box::pin(from).fuse();
    loop {
        futures::select_biased! {
            message = from.next() => match message {
                Some(message) => on_the_way.push_back(async { wait().await; message }),
                None => break,
            },
            message = on_the_way.select_next_some() => drop(to.try_send(message)),
        }
    }
    while let Some(message) = on_the_way.next().await {
        drop(to.try_send(message));
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use futures::executor::block_on;

    use super::*;

    #[test]
    fn slow_connections_keep_the_order() {
        let (here, there) = pipe();
        let waits = Cell::new(0);
        let wait = || {
            waits.set(waits.get() + 1);
            // The first ones wait longest.
            let mut polls = 10_i32 - waits.get();
            std::future::poll_fn(move |cx| {
                polls -= 1;
                cx.waker().wake_by_ref();
                if polls < 0 { std::task::Poll::Ready(()) } else { std::task::Poll::Pending }
            })
        };
        let (slow, task) = delay(here, wait);
        for number in 1..=5 {
            slow.outgoing.try_send(vec![number].into()).unwrap();
            there.outgoing.try_send(vec![number + 10].into()).unwrap();
        }
        assert!(there.incoming.try_recv().is_err());
        slow.outgoing.close();
        there.outgoing.close();
        block_on(task);
        let all = |incoming: &Receiver<Message>| {
            std::iter::from_fn(|| incoming.try_recv().ok()).flat_map(|message| message.bytes).collect::<Vec<_>>()
        };
        assert_eq!((all(&there.incoming), all(&slow.incoming)), (vec![1, 2, 3, 4, 5], vec![11, 12, 13, 14, 15]));
        assert_eq!(waits.get(), 10);
    }
}
