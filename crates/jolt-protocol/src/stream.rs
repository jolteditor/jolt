//! Connections over streams of bytes, such as what a program reads and writes, or a socket. Each message has its length before it, in
//! four bytes, the lowest first.

use std::io::{self, BufReader, BufWriter, Read, Write};
use std::thread;

use async_channel::{Receiver, Sender};

use crate::pipe::{Message, Pipe};

/// A larger message is none: what is read isn't from Jolt or a worker, or from one that is out to take all memory.
const LARGEST: usize = 1 << 30;

/// A connection that ends once either stream does. Then, or when the pipe is dropped, `write` is dropped.
pub fn over(read: impl Read + Send + 'static, write: impl Write + Send + 'static) -> Pipe {
    let (outgoing, to_send) = async_channel::unbounded();
    let (received, incoming) = async_channel::unbounded();
    // The end of one is that of the other.
    let to_read = to_send.clone();
    thread::spawn(move || {
        if let Err(error) = send_all(&to_send, write) {
            log::info!("a connection can't be written to: {error}");
        }
        to_send.close();
    });
    thread::spawn(move || {
        if let Err(error) = receive_all(BufReader::new(read), &received) {
            log::info!("a connection can't be read: {error}");
        }
        to_read.close();
    });
    Pipe { outgoing, incoming }
}

fn send_all(messages: &Receiver<Message>, write: impl Write) -> io::Result<()> {
    let mut write = BufWriter::new(write);
    while let Ok(message) = messages.recv_blocking() {
        let mut next = Some(message);
        while let Some(message) = next {
            write.write_all(&(message.len() as u32).to_le_bytes())?;
            write.write_all(&message)?;
            next = messages.try_recv().ok();
        }
        write.flush()?;
    }
    Ok(())
}

fn receive_all(mut read: impl Read, messages: &Sender<Message>) -> io::Result<()> {
    loop {
        let mut length = [0; 4];
        match read.read_exact(&mut length) {
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            result => result?,
        }
        let length = u32::from_le_bytes(length) as usize;
        if length > LARGEST {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("a message of {length} bytes")));
        }
        // It grows as they come, so that a wrong length alone takes no memory.
        let mut message = Vec::new();
        if read.by_ref().take(length as u64).read_to_end(&mut message)? < length || messages.try_send(message.into()).is_err() {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_arrive_whole_until_a_stream_ends() {
        let ((here_read, there_write), (there_read, here_write)) = (io::pipe().unwrap(), io::pipe().unwrap());
        let (here, there) = (over(here_read, here_write), over(there_read, there_write));
        let messages = [Message::default(), "one".into(), vec![7; 300_000].into()];
        messages.iter().for_each(|message| here.outgoing.try_send(message.clone()).unwrap());
        assert_eq!(messages.clone().map(|_| there.incoming.recv_blocking().unwrap()), messages);
        there.outgoing.try_send("back".into()).unwrap();
        assert_eq!(here.incoming.recv_blocking().unwrap(), "back");
        drop(here);
        assert!(there.incoming.recv_blocking().is_err());
    }

    #[test]
    fn what_is_no_message_ends_a_connection() {
        let received = |bytes: &'static [u8]| {
            let (sender, receiver) = async_channel::unbounded();
            let result = receive_all(bytes, &sender).map_err(|error| error.kind());
            (result, receiver.len())
        };
        assert_eq!(received(b"\x01\0\0\0a\x01\0\0\0b"), (Ok(()), 2));
        assert_eq!(received(b"\x01\0\0\0a\x02\0\0\0b"), (Ok(()), 1));
        assert_eq!(received(b"HTTP/1.1"), (Err(io::ErrorKind::InvalidData), 0));
    }
}
