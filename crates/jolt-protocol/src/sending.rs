//! The order in which a session sends its messages, and how much it sends at once.

use std::collections::VecDeque;
use std::ops::Deref;
use std::time::{Duration, Instant};

use bytes::Bytes;

/// Longer messages are split, so that others can be sent in between.
const PART_SIZE: usize = 16 << 10;

/// Longer answers are sent with [`Priority::Bulk`].
const BULK_SIZE: usize = 64 << 10;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Priority {
    /// Input and output of terminals.
    Urgent,
    #[default]
    Normal,
    /// Long answers, such as the content of a file. They are sent when there is nothing else to send.
    Bulk,
}

/// An encoded message. Messages of the same priority arrive in the order in which they were sent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Message {
    pub bytes: Bytes,
    pub priority: Priority,
}

impl Message {
    pub fn urgent(self) -> Self {
        Self { priority: Priority::Urgent, ..self }
    }

    /// For a message that can arrive later than others that are sent after it.
    pub fn in_bulk_if_long(self) -> Self {
        let is_bulk = self.priority == Priority::Normal && self.len() > BULK_SIZE;
        Self { priority: if is_bulk { Priority::Bulk } else { self.priority }, ..self }
    }
}

impl Deref for Message {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}

impl<T: Into<Bytes>> From<T> for Message {
    fn from(bytes: T) -> Self {
        Self { bytes: bytes.into(), priority: Priority::Normal }
    }
}

#[cfg(test)]
impl PartialEq<&str> for Message {
    fn eq(&self, other: &&str) -> bool {
        self.bytes == other.as_bytes()
    }
}

/// A message or a part of one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub bytes: Bytes,
    pub priority: Priority,
    /// The next part of this priority belongs to the same message.
    pub goes_on: bool,
}

/// Messages that are still to be sent.
#[derive(Debug, Default)]
pub struct Queue {
    /// By priority.
    messages: [VecDeque<Bytes>; 3],
    /// In bytes.
    pub size: usize,
}

impl Queue {
    pub fn push(&mut self, message: Message) {
        self.size += message.len();
        self.messages[message.priority as usize].push_back(message.bytes);
    }

    /// Takes the next part. Without `has_room`, only urgent ones.
    pub fn next(&mut self, has_room: bool) -> Option<Part> {
        let priorities = [Priority::Urgent, Priority::Normal, Priority::Bulk];
        let allowed = if has_room { &priorities[..] } else { &priorities[..1] };
        let priority = *allowed.iter().find(|priority| !self.messages[**priority as usize].is_empty())?;
        let messages = &mut self.messages[priority as usize];
        let message = messages.front_mut()?;
        let bytes = message.split_to(message.len().min(PART_SIZE));
        let goes_on = !message.is_empty();
        if !goes_on {
            messages.pop_front();
        }
        self.size -= bytes.len();
        Some(Part { bytes, priority, goes_on })
    }
}

/// The parts of messages that have arrived.
#[derive(Debug, Default)]
pub struct Assembly([Vec<u8>; 3]);

/// A longer message is an error.
const LARGEST: usize = 1 << 30;

impl Assembly {
    /// Returns the message if this was its last part. The error is the message's size.
    pub fn add(&mut self, Part { bytes, priority, goes_on }: Part) -> Result<Option<Message>, usize> {
        let parts = &mut self.0[priority as usize];
        if !goes_on && parts.is_empty() {
            return Ok(Some(Message { bytes, priority }));
        }
        let size = parts.len() + bytes.len();
        if size > LARGEST {
            return Err(size);
        }
        parts.extend_from_slice(&bytes);
        Ok((!goes_on).then(|| Message { bytes: std::mem::take(parts).into(), priority }))
    }
}

/// How long messages may wait in the network because of what this side has sent before.
const MOST_QUEUEING: Duration = Duration::from_millis(50);

const FIRST_WINDOW: usize = 256 << 10;
/// More than `PROBE_EVERY` and one part, so that a confirmation is always on its way when the window is full.
const SMALLEST_WINDOW: usize = 128 << 10;
const LARGEST_WINDOW: usize = 64 << 20;
const PROBE_EVERY: usize = 64 << 10;

/// The shortest round trip is measured anew after this time, as the route can change.
const ROUTE_LASTS: Duration = Duration::from_secs(5 * 60);

/// Limits the bytes that are sent and not confirmed. If more is sent than the connection can carry, it waits in buffers of the network,
/// and an urgent message waits behind it. This shows as longer round trips. Like LEDBAT (RFC 6817), this keeps the additional time
/// near a target.
#[derive(Debug)]
pub struct Window {
    size: usize,
    /// The limit of the connection was reached once. Before that, the window doubles with each round trip.
    is_fitted: bool,
    probes: VecDeque<Probe>,
    since_probe: usize,
    /// The shortest round trip, and when it was first measured.
    shortest: Option<(Duration, Instant)>,
}

/// A part that the other side confirms at once.
#[derive(Debug)]
struct Probe {
    number: u64,
    sent_at: Instant,
    /// The unconfirmed bytes, with this part.
    in_flight: usize,
}

impl Default for Window {
    fn default() -> Self {
        Self { size: FIRST_WINDOW, is_fitted: false, probes: VecDeque::new(), since_probe: 0, shortest: None }
    }
}

impl Window {
    pub fn has_room(&self, in_flight: usize) -> bool {
        in_flight < self.size
    }

    /// Returns whether the other side has to confirm this part at once. `in_flight` includes it.
    pub fn sends(&mut self, number: u64, size: usize, in_flight: usize, now: Instant) -> bool {
        self.since_probe += size;
        let is_probe = self.since_probe >= PROBE_EVERY || !self.has_room(in_flight) && self.since_probe >= PART_SIZE;
        if is_probe {
            self.since_probe = 0;
            self.probes.push_back(Probe { number, sent_at: now, in_flight });
        }
        is_probe
    }

    /// The other side has received all parts up to `number`.
    pub fn confirm(&mut self, number: u64, now: Instant) {
        let mut last = None;
        while let Some(probe) = self.probes.pop_front_if(|probe| probe.number <= number) {
            last = Some(probe);
        }
        let Some(Probe { sent_at, in_flight, .. }) = last else { return };
        let round_trip = now.saturating_duration_since(sent_at).max(Duration::from_micros(1));
        let shortest = match self.shortest {
            Some((shortest, since)) if shortest <= round_trip && now < since + ROUTE_LASTS => shortest,
            _ => {
                self.shortest = Some((round_trip, now));
                round_trip
            }
        };
        let queueing = round_trip - shortest;
        self.is_fitted |= queueing > MOST_QUEUEING / 2;
        // `in_flight / round_trip` is what the connection carries, or less if it wasn't used fully.
        let fitting = (in_flight as f64 * (shortest + MOST_QUEUEING).as_secs_f64() / round_trip.as_secs_f64()) as usize;
        self.size = if queueing > MOST_QUEUEING {
            self.size.min(fitting)
        } else if self.is_fitted {
            self.size.max(fitting)
        } else {
            self.size.max(2 * in_flight)
        }
        .clamp(SMALLEST_WINDOW, LARGEST_WINDOW);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urgent_messages_overtake_the_parts_of_others() {
        let mut queue = Queue::default();
        let long = Message { bytes: vec![1; 2 * PART_SIZE + 1].into(), priority: Priority::Bulk };
        queue.push(long.clone());
        let mut parts = vec![queue.next(true).unwrap()];
        queue.push("normal".into());
        queue.push(Message::from("one").urgent());
        queue.push(Message::from("two").urgent());
        queue.push(Message::default());
        parts.extend(std::iter::from_fn(|| queue.next(false)));
        assert_eq!(parts.len(), 3);
        parts.extend(std::iter::from_fn(|| queue.next(true)));
        assert_eq!(queue.size, 0);

        let mut assembly = Assembly::default();
        let arrived: Vec<_> = parts.into_iter().filter_map(|part| assembly.add(part).unwrap()).collect();
        let expected = [Message::from("one").urgent(), Message::from("two").urgent(), "normal".into(), Message::default(), long];
        assert_eq!(arrived, expected);
    }

    /// Sends for ten seconds over a simulated connection. Returns the bytes per second and the longest time that a part waited in the
    /// second half.
    fn simulated(round_trip: Duration, bytes_per_second: f64) -> (f64, Duration) {
        let start = Instant::now();
        let (mut now, mut window, mut in_flight, mut number) = (start, Window::default(), VecDeque::new(), 0);
        let (mut is_free_at, mut confirmed, mut most) = (start, 0, Duration::ZERO);
        while now < start + Duration::from_secs(10) {
            let size = in_flight.iter().map(|(_, size, _, _)| size).sum::<usize>();
            if window.has_room(size) {
                number += 1;
                let is_probe = window.sends(number, PART_SIZE, size + PART_SIZE, now);
                is_free_at = is_free_at.max(now) + Duration::from_secs_f64(PART_SIZE as f64 / bytes_per_second);
                if now > start + Duration::from_secs(5) {
                    most = most.max(is_free_at - now);
                }
                in_flight.push_back((number, PART_SIZE, is_free_at + round_trip, is_probe));
                continue;
            }
            // Until the next confirmation.
            let at = in_flight.iter().position(|(_, _, _, is_probe)| *is_probe).expect("a probe while the window is full");
            for (number, size, arrives_at, is_probe) in in_flight.drain(..=at) {
                confirmed += size;
                if is_probe {
                    now = now.max(arrives_at);
                    window.confirm(number, now);
                }
            }
        }
        (confirmed as f64 / 10., most)
    }

    #[test]
    fn the_window_fits_the_connection() {
        for (round_trip, bytes_per_second) in [(200, 5e6), (200, 50e6), (20, 1e6), (20, 100e6), (100, 0.5e6)] {
            let (speed, waited) = simulated(Duration::from_millis(round_trip), bytes_per_second);
            // The smallest window alone takes longer on a very slow connection.
            let allowed = Duration::from_secs_f64((SMALLEST_WINDOW + PART_SIZE) as f64 / bytes_per_second).max(2 * MOST_QUEUEING);
            assert!(speed > bytes_per_second * 0.75, "{round_trip} ms, {bytes_per_second}: {speed}");
            assert!(waited <= allowed, "{round_trip} ms, {bytes_per_second}: {waited:?}");
        }
    }
}
