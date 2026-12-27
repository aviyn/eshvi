//! Messages as they go over a pipe: a header with their length, then JSON.

use std::io::{self, BufRead, Read};

use serde_json::Value;

/// No server says more at once. (A length that is wrong would take all memory.)
const LONGEST: usize = 256 << 20;

pub fn write(message: &Value) -> Vec<u8> {
    let text = message.to_string();
    format!("Content-Length: {}\r\n\r\n{text}", text.len()).into_bytes()
}

/// The next message; `None` at the end. What comes before a header, such as a line printed by
/// mistake, and what isn't JSON is skipped.
pub fn read(from: &mut impl BufRead) -> io::Result<Option<Value>> {
    loop {
        let mut length = None;
        loop {
            let mut line = Vec::new();
            if from.read_until(b'\n', &mut line)? == 0 {
                return Ok(None);
            }
            let line = String::from_utf8_lossy(&line);
            let line = line.trim();
            if line.is_empty() && length.is_some() {
                break;
            }
            // (Something printed without a line's end can be before it.)
            let lower = line.to_ascii_lowercase();
            if let Some(at) = lower.rfind("content-length:") {
                length = lower[at + 15..].trim().parse().ok();
            }
        }
        let length: usize = length.unwrap_or(0);
        if length > LONGEST {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("a message of {length} bytes")));
        }
        let mut text = Vec::with_capacity(length.min(1 << 20));
        if from.take(length as u64).read_to_end(&mut text)? < length {
            return Ok(None);
        }
        match serde_json::from_slice(&text) {
            Ok(message) => return Ok(Some(message)),
            Err(e) => log::warn!("a language server's message isn't JSON: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn messages_are_read_as_they_were_written() {
        let (a, b) = (json!({ "id": 1, "text": "é\n" }), json!([]));
        let mut all = b"running 1 test\n\nhello ".to_vec();
        all.extend(write(&a));
        all.extend(b"Content-Length: 3\r\nContent-Type: x\r\n\r\n{a}");
        all.extend(write(&b));
        all.extend(b"Content-Length: 9\r\n\r\n{");
        let mut from = &all[..];
        assert_eq!(read(&mut from).unwrap(), Some(a));
        assert_eq!(read(&mut from).unwrap(), Some(b));
        assert_eq!(read(&mut from).unwrap(), None);
        assert!(read(&mut &b"content-length: 99999999999\r\n\r\n"[..]).is_err());
    }
}
