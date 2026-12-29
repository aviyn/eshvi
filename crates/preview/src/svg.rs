//! SVG pictures. egui_extras's loader reads every font of the system before the first frame of a
//! window, in case a picture has text in it. This one does so for the first picture that has,
//! on a thread, and once for all windows.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use egui::load::{BytesPoll, ImageLoadResult, ImageLoader, ImagePoll, LoadError, SizeHint};
use egui::ColorImage;
use resvg::usvg::{fontdb::Database, Options};

static FONTS: OnceLock<Arc<Database>> = OnceLock::new();

/// The system's fonts. `None`: they are being read, and `ctx` is woken when they are there.
fn fonts(ctx: &egui::Context) -> Option<Arc<Database>> {
    static WAITING: Mutex<Vec<egui::Context>> = Mutex::new(Vec::new());
    if let Some(fonts) = FONTS.get() {
        return Some(fonts.clone());
    }
    let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    // (They came just now.)
    if let Some(fonts) = FONTS.get() {
        return Some(fonts.clone());
    }
    let first = waiting.is_empty();
    if !waiting.contains(ctx) {
        waiting.push(ctx.clone());
    }
    if first {
        std::thread::spawn(|| {
            let read = || {
                let mut fonts = Database::new();
                fonts.load_system_fonts();
                fonts
            };
            // (Without them there is no text.)
            let fonts = guard::job("reading the fonts for pictures", read).unwrap_or_default();
            let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = FONTS.set(Arc::new(fonts));
            waiting.drain(..).for_each(|ctx| ctx.request_repaint());
        });
    }
    None
}

struct Drawn {
    /// The pass that it was asked for in last.
    used: u64,
    image: Result<Arc<ColorImage>, String>,
}

#[derive(Default)]
struct State {
    pass: u64,
    drawn: HashMap<String, HashMap<SizeHint, Drawn>>,
}

#[derive(Default)]
pub struct SvgLoader(Mutex<State>);

impl SvgLoader {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn draw(bytes: &[u8], hint: SizeHint, fonts: Option<Arc<Database>>) -> Result<Arc<ColorImage>, String> {
    let options = Options { fontdb: fonts.unwrap_or_default(), ..Options::default() };
    let drawn = guard::job("drawing a picture", || egui_extras::image::load_svg_bytes_with_size(bytes, hint, &options));
    drawn.unwrap_or_else(|| Err("it can't be drawn".into())).map(Arc::new)
}

/// Whether there may be text in it. (Packed ones, `.svgz`, can't be looked into.)
fn has_text(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1f, 0x8b]) || bytes.windows(5).any(|w| w == b"<text" || w == b":text")
}

impl ImageLoader for SvgLoader {
    fn id(&self) -> &str {
        "eshvi::SvgLoader"
    }

    fn load(&self, ctx: &egui::Context, uri: &str, hint: SizeHint) -> ImageLoadResult {
        if !egui::load::has_extension(uri, "svg") {
            return Err(LoadError::NotSupported);
        }
        let mut state = self.state();
        let pass = state.pass;
        let known = state.drawn.get_mut(uri).and_then(|sizes| sizes.get_mut(&hint));
        let image = match known {
            Some(drawn) => {
                drawn.used = pass;
                drawn.image.clone()
            }
            None => {
                let bytes = match ctx.try_load_bytes(uri)? {
                    BytesPoll::Ready { bytes, .. } => bytes,
                    BytesPoll::Pending { size } => return Ok(ImagePoll::Pending { size }),
                };
                let fonts = if has_text(&bytes) {
                    let Some(fonts) = fonts(ctx) else { return Ok(ImagePoll::Pending { size: None }) };
                    Some(fonts)
                } else {
                    None
                };
                let image = draw(&bytes, hint, fonts);
                state.drawn.entry(uri.to_owned()).or_default().insert(hint, Drawn { used: pass, image: image.clone() });
                image
            }
        };
        image.map(|image| ImagePoll::Ready { image }).map_err(LoadError::Loading)
    }

    fn forget(&self, uri: &str) {
        self.state().drawn.remove(uri);
    }

    fn forget_all(&self) {
        self.state().drawn.clear();
    }

    fn end_pass(&self, pass: u64) {
        let mut state = self.state();
        state.pass = pass;
        // (While a pane is made wider there is one for each size.)
        for sizes in state.drawn.values_mut().filter(|sizes| sizes.len() > 1) {
            sizes.retain(|_, drawn| pass <= drawn.used + 1);
        }
        state.drawn.retain(|_, sizes| !sizes.is_empty());
    }

    fn byte_size(&self) -> usize {
        let size = |d: &Drawn| d.image.as_ref().map_or(0, |i| i.pixels.len() * size_of::<egui::Color32>());
        self.state().drawn.values().flat_map(HashMap::values).map(size).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(inside: &str) -> egui::load::Bytes {
        let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 40 20\" width=\"40\" height=\"20\">{inside}</svg>");
        svg.into_bytes().into()
    }

    fn dark(image: &ColorImage) -> usize {
        image.pixels.iter().filter(|p| p.a() > 100).count()
    }

    /// The fonts are for text alone, and for all windows.
    #[test]
    fn fonts_are_read_for_the_first_text() {
        let ctx = egui::Context::default();
        crate::install(&ctx);
        ctx.include_bytes("bytes://plain.svg", picture("<rect width=\"20\" height=\"20\"/>"));
        ctx.include_bytes("bytes://text.svg", picture("<text x=\"2\" y=\"15\" font-family=\"Helvetica, Arial, sans-serif\">Text</text>"));
        let load = |uri: &str| ctx.try_load_image(uri, SizeHint::default());
        let image = match load("bytes://plain.svg") {
            Ok(ImagePoll::Ready { image }) => image,
            other => panic!("not drawn at once: {:?}", other.map(|_| "pending")),
        };
        assert_eq!((image.size, dark(&image)), ([40, 20], 400));
        assert!(FONTS.get().is_none(), "the fonts were read for nothing");
        assert!(matches!(load("bytes://text.svg"), Ok(ImagePoll::Pending { .. })));
        let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let image = loop {
            match load("bytes://text.svg") {
                Ok(ImagePoll::Ready { image }) => break image,
                Ok(_) => assert!(std::time::Instant::now() < end),
                Err(e) => panic!("{e}"),
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        // (A computer that tests run on may have no fonts at all.)
        assert!(FONTS.get().unwrap().is_empty() || dark(&image) > 0);
    }

    #[test]
    fn text_is_found() {
        assert!(has_text(b"<svg><text x='1'>a</text></svg>") && has_text(b"<svg:svg><svg:text/>"));
        assert!(!has_text(b"<svg><rect/></svg>"));
    }
}
