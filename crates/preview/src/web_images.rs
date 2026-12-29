//! `https://` images in Markdown previews. egui_extras' own `http` loader would fetch any
//! scheme with no size cap, so the rules are ours: https only (at every redirect hop too),
//! 20 MB at most, 15 s at most, four fetches at a time, each URI once per run.

use std::collections::HashMap;
use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use egui::load::{Bytes, BytesLoadResult, BytesPoll, LoadError};

/// The largest web image a document may show (bytes).
pub const WEB_IMAGE_MAX: u64 = 20 * 1024 * 1024;
/// Fetches running at once; the rest wait.
const MAX_FETCHES: usize = 4;
const TIMEOUT: Duration = Duration::from_secs(15);

/// `[preview] web_images`, as the app last read it.
static ENABLED: AtomicBool = AtomicBool::new(true);

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// All of `r`, or an error once it holds more than `max` bytes.
fn read_capped(r: impl Read, max: u64) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    r.take(max + 1).read_to_end(&mut out).map_err(|e| e.to_string())?;
    if out.len() as u64 > max {
        return Err("image too large".into());
    }
    Ok(out)
}

fn fetch(uri: &str) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(TIMEOUT))
        .user_agent(concat!("Eshvi/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let resp = agent.get(uri).call().map_err(|e| e.to_string())?;
    // A declared length over the cap fails before reading anything.
    if resp.body().content_length().is_some_and(|n| n > WEB_IMAGE_MAX) {
        return Err("image too large".into());
    }
    read_capped(resp.into_body().into_reader(), WEB_IMAGE_MAX)
}

enum Slot {
    Pending,
    Done(Result<Arc<[u8]>, String>),
}

pub struct WebImageLoader {
    enabled: &'static AtomicBool,
    cache: Arc<Mutex<HashMap<String, Slot>>>,
    running: Arc<AtomicUsize>,
}

/// The loader the app uses, switched by `set_enabled`.
impl Default for WebImageLoader {
    fn default() -> Self {
        Self::with_switch(&ENABLED)
    }
}

impl WebImageLoader {
    fn with_switch(enabled: &'static AtomicBool) -> Self {
        Self { enabled, cache: Default::default(), running: Default::default() }
    }
}

impl egui::load::BytesLoader for WebImageLoader {
    fn id(&self) -> &str {
        "eshvi::WebImageLoader"
    }

    fn load(&self, ctx: &egui::Context, uri: &str) -> BytesLoadResult {
        if !matches!(crate::doc_access::image(uri), crate::doc_access::ImageSource::Web(_)) {
            return Err(LoadError::NotSupported);
        }
        if !self.enabled.load(Ordering::Relaxed) {
            return Err(LoadError::Loading("web images are off".into()));
        }
        let mut cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        match cache.get(uri) {
            Some(Slot::Pending) => return Ok(BytesPoll::Pending { size: None }),
            Some(Slot::Done(Ok(bytes))) => {
                return Ok(BytesPoll::Ready { size: None, bytes: Bytes::Shared(bytes.clone()), mime: None });
            }
            Some(Slot::Done(Err(why))) => return Err(LoadError::Loading(why.clone())),
            None => {}
        }
        cache.insert(uri.to_owned(), Slot::Pending);
        drop(cache);
        let (cache, running, ctx, uri) = (self.cache.clone(), self.running.clone(), ctx.clone(), uri.to_owned());
        let spawned = std::thread::Builder::new().name("web-image".into()).spawn({
            let (cache, uri, ctx) = (cache.clone(), uri.clone(), ctx.clone());
            move || {
                // Wait for one of the four places.
                loop {
                    let n = running.load(Ordering::Acquire);
                    if n < MAX_FETCHES && running.compare_exchange(n, n + 1, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                let result = guard::job("loading a picture", || fetch(&uri)).unwrap_or_else(|| Err("it could not be loaded".into())).map(Arc::from);
                running.fetch_sub(1, Ordering::AcqRel);
                cache.lock().unwrap_or_else(|e| e.into_inner()).insert(uri, Slot::Done(result));
                ctx.request_repaint();
            }
        });
        if let Err(e) = spawned {
            cache.lock().unwrap_or_else(|e| e.into_inner()).insert(uri, Slot::Done(Err(e.to_string())));
        }
        Ok(BytesPoll::Pending { size: None })
    }

    fn forget(&self, uri: &str) {
        // A fetch still running writes its result back; the next load then finds it.
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).remove(uri);
    }

    fn forget_all(&self) {
        self.cache.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    fn byte_size(&self) -> usize {
        let cache = self.cache.lock().unwrap_or_else(|e| e.into_inner());
        cache.values().map(|s| if let Slot::Done(Ok(b)) = s { b.len() } else { 0 }).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::load::BytesLoader;

    #[test]
    fn a_reader_over_the_cap_fails() {
        assert_eq!(read_capped(&[1u8; 10][..], 10).unwrap().len(), 10);
        assert_eq!(read_capped(&[1u8; 11][..], 10).unwrap_err(), "image too large");
        assert!(read_capped(std::io::empty(), 10).unwrap().is_empty());
    }

    #[test]
    fn the_off_switch_refuses_without_a_request() {
        static OFF: AtomicBool = AtomicBool::new(false);
        let loader = WebImageLoader::with_switch(&OFF);
        let ctx = egui::Context::default();
        match loader.load(&ctx, "https://example.invalid/a.png") {
            Err(LoadError::Loading(why)) => assert_eq!(why, "web images are off"),
            other => panic!("{:?}", other.map(|_| ())),
        }
        assert!(loader.cache.lock().unwrap().is_empty());
        // Other schemes are left to the other loaders, on or off.
        assert!(matches!(loader.load(&ctx, "file:///a.png"), Err(LoadError::NotSupported)));
    }

    #[test]
    fn a_finished_fetch_is_cached_and_forgotten() {
        static ON: AtomicBool = AtomicBool::new(true);
        let loader = WebImageLoader::with_switch(&ON);
        let ctx = egui::Context::default();
        let uri = "https://example.invalid/a.png";
        loader.cache.lock().unwrap().insert(uri.into(), Slot::Done(Ok(Arc::from(&b"abc"[..]))));
        assert!(matches!(loader.load(&ctx, uri), Ok(BytesPoll::Ready { .. })));
        assert_eq!(loader.byte_size(), 3);
        loader.cache.lock().unwrap().insert(uri.into(), Slot::Done(Err("boom".into())));
        assert!(matches!(loader.load(&ctx, uri), Err(LoadError::Loading(w)) if w == "boom"));
        loader.forget(uri);
        assert!(loader.cache.lock().unwrap().is_empty());
    }
}
