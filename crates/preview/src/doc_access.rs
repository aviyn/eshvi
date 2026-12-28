//! One rule for what a document (a Markdown preview, a hover from a language server) may
//! open. Documents come from repositories and servers, so their links and images are
//! untrusted text that turns into file or network access (CODE_REVIEW_2 C1, M2):
//!
//! - no control characters anywhere in a link or an image's address;
//! - links: a file (relative to the document's folder, or `file:`) opens in the editor;
//!   only `http`, `https` and `mailto` go to the OS; any other scheme is refused;
//! - images: a local file only if it is a regular file of at most `IMAGE_MAX` bytes; on the
//!   web `https` with a host only (`http` is refused as VS Code's strict preview does).
//!
//! `link` is asked by the link handling (previews with their folder, everything else with
//! `/`); `image` by `ImageFileGuard` and `WebImageLoader`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The largest image file a document may show (bytes).
pub const IMAGE_MAX: u64 = 50 * 1024 * 1024;

#[derive(Debug, PartialEq)]
pub enum LinkTarget {
    /// A file to open in the editor, and the `#anchor` after it, if any.
    File(PathBuf, Option<String>),
    /// `http` or `https`: the OS opens it.
    Web(String),
    /// `mailto:`: the OS opens it.
    Mail(String),
    /// A link within the page (`#part`): nothing to open.
    Anchor(String),
    /// A link to a file that isn't there: the name to say so with.
    Missing(String),
    /// Not opened, and why.
    Refused(&'static str),
}

#[derive(Debug, PartialEq)]
pub enum ImageSource {
    /// A local file that may be read (it may still not exist: the loader says so).
    File(PathBuf),
    /// An `https` address that may be fetched.
    Web(String),
    /// Not shown, and why.
    Refused(String),
    /// Not for us: some other loader's (a relative path, `http`, `data:`).
    Unsupported,
}

fn has_control(s: &str) -> bool {
    s.chars().any(char::is_control)
}

/// The scheme of `url`, lowercased, if it has one. (One letter is a Windows drive.)
fn scheme(url: &str) -> Option<String> {
    let (s, _) = url.split_once(':')?;
    let ok = s.len() > 1 && s.starts_with(|c: char| c.is_ascii_alphabetic()) && s.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    ok.then(|| s.to_ascii_lowercase())
}

/// `s` with its `%XX` escapes decoded, if it has any.
fn percent_decode(s: &str) -> Option<OsString> {
    use std::os::unix::ffi::OsStringExt;
    let (b, mut out, mut i, mut any) = (s.as_bytes(), Vec::with_capacity(s.len()), 0, false);
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if let (b'%', Some(hi), Some(lo)) = (b[i], b.get(i + 1).and_then(|c| hex(*c)), b.get(i + 2).and_then(|c| hex(*c))) {
            out.push((hi * 16 + lo) as u8);
            (i, any) = (i + 3, true);
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    any.then(|| OsString::from_vec(out))
}

/// What a click on `url` in a document in `dir` opens.
pub fn link(url: &str, dir: &Path) -> LinkTarget {
    if has_control(url) {
        return LinkTarget::Refused("it has control characters");
    }
    match scheme(url).as_deref() {
        Some("http" | "https") => return LinkTarget::Web(url.to_owned()),
        Some("mailto") => return LinkTarget::Mail(url.to_owned()),
        Some("file") | None => {}
        Some(_) => return LinkTarget::Refused("only http, https and mailto links are"),
    }
    let target = url.strip_prefix("file://").or_else(|| url.strip_prefix("file:")).unwrap_or(url);
    let (target, anchor) = match target.split_once('#') {
        Some((t, a)) => (t, Some(a.to_owned())),
        None => (target, None),
    };
    if target.is_empty() {
        return LinkTarget::Anchor(anchor.unwrap_or_default());
    }
    // As written first (a name may hold a real `%`), then with its escapes read.
    let path = dir.join(target);
    if path.exists() {
        return LinkTarget::File(path, anchor);
    }
    match percent_decode(target) {
        Some(decoded) if dir.join(&decoded).exists() => LinkTarget::File(dir.join(&decoded), anchor),
        Some(decoded) => LinkTarget::Missing(decoded.to_string_lossy().into_owned()),
        None => LinkTarget::Missing(target.to_owned()),
    }
}

/// What an image at `uri` may be loaded from.
pub fn image(uri: &str) -> ImageSource {
    if has_control(uri) {
        return ImageSource::Refused("its address has control characters".into());
    }
    if let Some(rest) = uri.strip_prefix("file://") {
        // As egui_extras does: the path as written, else percent-decoded.
        let decoded = percent_decode(rest);
        let meta = std::fs::metadata(rest).or_else(|e| decoded.as_deref().map_or(Err(e), std::fs::metadata));
        return match meta {
            Ok(m) if !m.is_file() => ImageSource::Refused("not a file".into()),
            Ok(m) if m.len() > IMAGE_MAX => ImageSource::Refused(format!("larger than {} MB", IMAGE_MAX / (1024 * 1024))),
            _ => ImageSource::File(PathBuf::from(rest)),
        };
    }
    // `https` with a host. (`http` is refused as VS Code's strict preview does.)
    match uri.get(..8).filter(|s| s.eq_ignore_ascii_case("https://")).map(|_| &uri[8..]) {
        Some(rest) if rest.chars().next().is_some_and(|c| !matches!(c, '/' | '?' | '#')) => ImageSource::Web(uri.to_owned()),
        _ => ImageSource::Unsupported,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("eshvi-doc-access-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn links_are_sorted_by_scheme() {
        let d = Path::new("/");
        for url in ["https://example.com/a", "HTTP://example.com"] {
            assert_eq!(link(url, d), LinkTarget::Web(url.to_owned()), "{url}");
        }
        assert_eq!(link("mailto:x@y.org", d), LinkTarget::Mail("mailto:x@y.org".into()));
        for url in ["vscode://file/x", "smb://host/share", "javascript:alert(1)", "x-apple.systempreferences:com.apple"] {
            assert!(matches!(link(url, d), LinkTarget::Refused(_)), "{url}");
        }
        // Not schemes: a Windows drive, a colon in a name.
        for url in ["C:\\notes\\a.md", "notes/12:30.md"] {
            assert!(matches!(link(url, d), LinkTarget::Missing(_)), "{url}");
        }
        assert_eq!(link("#part", d), LinkTarget::Anchor("part".into()));
    }

    #[test]
    fn escapes_in_a_file_link_are_read() {
        let dir = temp("escapes");
        std::fs::write(dir.join("my notes.md"), "# N\n").unwrap();
        std::fs::write(dir.join("100%25.md"), "# P\n").unwrap();
        assert_eq!(link("my%20notes.md#top", &dir), LinkTarget::File(dir.join("my notes.md"), Some("top".into())));
        // A name that really holds "%25" is itself.
        assert_eq!(link("100%25.md", &dir), LinkTarget::File(dir.join("100%25.md"), None));
        assert_eq!(link("no%20such.md", &dir), LinkTarget::Missing("no such.md".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_broken_link_is_missing_and_a_file_link_resolves() {
        let dir = temp("links");
        std::fs::write(dir.join("b.md"), "# B\n").unwrap();
        assert_eq!(link("b.md", &dir), LinkTarget::File(dir.join("b.md"), None));
        assert_eq!(link("b.md#part", &dir), LinkTarget::File(dir.join("b.md"), Some("part".into())));
        let absolute = format!("file://{}", dir.join("b.md").display());
        assert_eq!(link(&absolute, &dir), LinkTarget::File(dir.join("b.md"), None));
        assert_eq!(link("nope.md#part", &dir), LinkTarget::Missing("nope.md".into()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_https_with_a_host_is_fetched() {
        assert_eq!(image("https://img.shields.io/badge/a-b-green.svg"), ImageSource::Web("https://img.shields.io/badge/a-b-green.svg".into()));
        assert!(matches!(image("HTTPS://example.com/a.png"), ImageSource::Web(_)));
        for no in ["http://example.com/a.png", "ftp://example.com/a.png", "data:image/png;base64,AAAA", "https://", "https:///a.png", "a.png", "", "héllo"] {
            assert_eq!(image(no), ImageSource::Unsupported, "{no}");
        }
    }

    #[test]
    fn an_image_is_read_only_from_a_regular_file_of_a_sane_size() {
        let refused = |u: &str| match image(u) {
            ImageSource::Refused(why) => Some(why),
            _ => None,
        };
        assert_eq!(refused("file:///dev/zero").as_deref(), Some("not a file"));
        let dir = temp("img dir");
        let png = dir.join("a.png");
        std::fs::write(&png, b"not really a png").unwrap();
        // A folder, as written and percent-encoded; a file is left to egui_extras.
        assert_eq!(refused(&format!("file://{}", dir.display())).as_deref(), Some("not a file"));
        assert_eq!(refused(&format!("file://{}", dir.display().to_string().replace(' ', "%20"))).as_deref(), Some("not a file"));
        assert_eq!(image(&format!("file://{}", png.display())), ImageSource::File(png));
        // Too large (sparse: nothing is written).
        let big = dir.join("big.png");
        std::fs::File::create(&big).unwrap().set_len(IMAGE_MAX + 1).unwrap();
        assert_eq!(refused(&format!("file://{}", big.display())).as_deref(), Some("larger than 50 MB"));
        // Nothing there: not ours to say.
        assert!(matches!(image("file:///no/such/file.png"), ImageSource::File(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The whole rule at once: what each kind of address is to a link and to an image.
    #[test]
    fn the_rule_for_links_and_images() {
        let dir = temp("table");
        std::fs::write(dir.join("a.md"), "").unwrap();
        let file = format!("file://{}", dir.join("a.md").display());
        #[rustfmt::skip]
        let table: [(&str, &str, &str); 11] = [
            // address,                 as a link,  as an image
            ("https://e.com/a.png",     "web",      "web"),
            ("http://e.com/a.png",      "web",      "unsupported"),
            ("mailto:a@b.c",            "mail",     "unsupported"),
            ("javascript:alert(1)",     "refused",  "unsupported"),
            ("vscode://file/x",         "refused",  "unsupported"),
            ("a.md",                    "file",     "unsupported"),
            ("a.md#top",                "file",     "unsupported"),
            ("#top",                    "anchor",   "unsupported"),
            ("gone.md",                 "missing",  "unsupported"),
            ("a\u{7}.md",               "refused",  "refused"),
            ("https://e.com/\n.png",    "refused",  "refused"),
        ];
        for (url, as_link, as_image) in table {
            let l = match link(url, &dir) {
                LinkTarget::File(..) => "file",
                LinkTarget::Web(_) => "web",
                LinkTarget::Mail(_) => "mail",
                LinkTarget::Anchor(_) => "anchor",
                LinkTarget::Missing(_) => "missing",
                LinkTarget::Refused(_) => "refused",
            };
            let i = match image(url) {
                ImageSource::File(_) => "file",
                ImageSource::Web(_) => "web",
                ImageSource::Refused(_) => "refused",
                ImageSource::Unsupported => "unsupported",
            };
            assert_eq!((l, i), (as_link, as_image), "{url:?}");
        }
        assert!(matches!(link(&file, &dir), LinkTarget::File(..)) && matches!(image(&file), ImageSource::File(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
