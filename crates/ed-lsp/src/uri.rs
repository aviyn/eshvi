//! Files as servers name them: `file:///home/me/a%20b.rs`.

use std::path::{Path, PathBuf};

pub fn of(path: &Path) -> String {
    let path = path.to_string_lossy().replace('\\', "/");
    let mut uri = String::from(if path.starts_with('/') { "file://" } else { "file:///" });
    for byte in path.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => uri.push(byte as char),
            _ => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri
}

/// `None`: it isn't a file.
pub fn path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    // (`file://localhost/…`)
    let rest = &rest[rest.find('/')?..];
    let mut out = Vec::with_capacity(rest.len());
    let mut bytes = rest.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let hex = [bytes.next()?, bytes.next()?];
            out.push(u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?);
        } else {
            out.push(byte);
        }
    }
    let path = String::from_utf8(out).ok()?;
    // `/C:/x`
    let drive = path.as_bytes().get(2) == Some(&b':') && path.as_bytes()[1].is_ascii_alphabetic();
    Some(PathBuf::from(if drive { &path[1..] } else { &path }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        for (file, uri) in [("/a/b.rs", "file:///a/b.rs"), ("/a b/ü#%.rs", "file:///a%20b/%C3%BC%23%25.rs"), ("C:/x/y", "file:///C%3A/x/y")] {
            assert_eq!(of(Path::new(file)), uri);
            assert_eq!(path(uri), Some(PathBuf::from(file)));
        }
        assert_eq!(path("file://localhost/a+b"), Some(PathBuf::from("/a+b")));
        for none in ["untitled:1", "file://", "file:///%4", "file:///%zz"] {
            assert_eq!(path(none), None, "{none}");
        }
    }
}
