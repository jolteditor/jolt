//! LSP's base protocol: JSON messages, each after a header with its length.

use std::io::{self, BufRead, Write};

use serde_json::Value;

const CONTENT_LENGTH: &str = "Content-Length";

/// The next message, or none at the end of the stream.
pub(crate) fn read(input: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut length = None;
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            return if length.is_none() { Ok(None) } else { Err(io::ErrorKind::UnexpectedEof.into()) };
        }
        let header = line.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case(CONTENT_LENGTH)
        {
            length = Some(value.trim().parse::<usize>().map_err(io::Error::other)?);
        }
    }
    let length = length.ok_or_else(|| io::Error::other("a message without Content-Length"))?;
    let mut content = vec![0; length];
    input.read_exact(&mut content)?;
    serde_json::from_slice(&content).map(Some).map_err(io::Error::other)
}

pub(crate) fn write(output: &mut impl Write, message: &Value) -> io::Result<()> {
    let content = serde_json::to_vec(message)?;
    write!(output, "{CONTENT_LENGTH}: {}\r\n\r\n", content.len())?;
    output.write_all(&content)?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn messages_round_trip() {
        let messages = [json!({"method": "a", "params": "é𝄞"}), json!({"id": 1})];
        let mut stream = Vec::new();
        messages.iter().for_each(|message| write(&mut stream, message).unwrap());
        let mut input = stream.as_slice();
        assert_eq!(read(&mut input).unwrap().as_ref(), Some(&messages[0]));
        assert_eq!(read(&mut input).unwrap().as_ref(), Some(&messages[1]));
        assert_eq!(read(&mut input).unwrap(), None);
    }

    #[test]
    fn headers() {
        let mut input = &b"Content-Type: x\r\ncontent-length: 2\r\n\r\n{}"[..];
        assert_eq!(read(&mut input).unwrap(), Some(json!({})));
        assert!(read(&mut &b"Content-Length: 9\r\n\r\n{}"[..]).is_err());
        assert!(read(&mut &b"Content-Type: x\r\n\r\n{}"[..]).is_err());
        assert!(read(&mut &b"Content-Length: 2\r\n"[..]).is_err());
    }
}
