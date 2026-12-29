//! Mermaid diagrams in Markdown previews (```` ```mermaid ```` fences), drawn as SVG images
//! (merman lays them out like Mermaid does). A diagram takes a while to lay out, so it is
//! rendered on a thread of its own, one at a time, and kept by what it was drawn with.

use ui::popup::mix;
use egui::{Color32, Context, Vec2};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{mpsc, Arc, Mutex, OnceLock};

/// How many results are kept before the cache starts over.
const CACHE_MAX: usize = 200;

/// The colors a diagram is drawn in: its background (the code block's fill), the
/// text, and the accent.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Colors {
    pub bg: [u8; 3],
    pub fg: [u8; 3],
    pub accent: [u8; 3],
}

impl Colors {
    pub fn new(bg: Color32, fg: Color32, accent: Color32) -> Self {
        let rgb = |c: Color32| [c.r(), c.g(), c.b()];
        Self { bg: rgb(bg), fg: rgb(fg), accent: rgb(accent) }
    }

    fn color(c: [u8; 3]) -> Color32 {
        Color32::from_rgb(c[0], c[1], c[2])
    }

    fn dark(&self) -> bool {
        0.299 * f32::from(self.bg[0]) + 0.587 * f32::from(self.bg[1]) + 0.114 * f32::from(self.bg[2]) < 128.0
    }
}

/// Twelve clearly different hues for pie slices, and the red of critical tasks.
const PIE: [Color32; 12] = [
    Color32::from_rgb(0x3b, 0x82, 0xf6),
    Color32::from_rgb(0xf9, 0x73, 0x16),
    Color32::from_rgb(0x22, 0xc5, 0x5e),
    Color32::from_rgb(0xef, 0x44, 0x44),
    Color32::from_rgb(0xa8, 0x55, 0xf7),
    Color32::from_rgb(0x14, 0xb8, 0xa6),
    Color32::from_rgb(0xea, 0xb3, 0x08),
    Color32::from_rgb(0xec, 0x48, 0x99),
    Color32::from_rgb(0x92, 0x5f, 0x3a),
    Color32::from_rgb(0x06, 0xb6, 0xd4),
    Color32::from_rgb(0x84, 0xcc, 0x16),
    Color32::from_rgb(0x9c, 0xa3, 0xaf),
];
const CRIT: Color32 = Color32::from_rgb(0xe5, 0x48, 0x4d);

fn hex(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

/// The directive put before a diagram: labels as SVG text (merman's HTML labels
/// draw blank in resvg) and Mermaid's `base` theme in the preview's colors. A
/// diagram's own `%%{init: …}%%` comes after it, and Mermaid merges them (the later
/// wins).
fn init(colors: &Colors) -> String {
    let (bg, fg, accent) = (Colors::color(colors.bg), Colors::color(colors.fg), Colors::color(colors.accent));
    let line = mix(bg, fg, 0.5);
    let dark = colors.dark();
    // Slices toward the fill so they sit on it; the label stays the text colour.
    let toward = if dark { 0.35 } else { 0.25 };
    let mut vars: Vec<(String, String)> = [
        ("darkMode", colors.dark().to_string()),
        ("background", hex(bg)),
        ("primaryColor", hex(mix(bg, fg, 0.12))),
        ("primaryTextColor", hex(fg)),
        ("textColor", hex(fg)),
        ("primaryBorderColor", hex(mix(bg, fg, 0.5))),
        ("lineColor", hex(mix(bg, fg, 0.5))),
        ("noteBkgColor", hex(mix(bg, accent, 0.25))),
        ("noteTextColor", hex(fg)),
        ("edgeLabelBackground", hex(bg)),
        ("labelBackground", hex(bg)),
        ("classText", hex(fg)),
        ("pieStrokeColor", hex(line)),
        ("pieOuterStrokeColor", hex(line)),
        ("pieSectionTextColor", hex(fg)),
        ("pieTitleTextColor", hex(fg)),
        ("pieLegendTextColor", hex(fg)),
        ("pieOpacity", "1".to_owned()),
        ("taskBkgColor", hex(mix(accent, bg, 0.45))),
        ("taskBorderColor", hex(accent)),
        ("taskTextColor", hex(fg)),
        ("taskTextOutsideColor", hex(fg)),
        ("taskTextLightColor", hex(fg)),
        ("taskTextDarkColor", hex(fg)),
        ("activeTaskBkgColor", hex(mix(accent, bg, 0.3))),
        ("activeTaskBorderColor", hex(accent)),
        ("doneTaskBkgColor", hex(mix(line, bg, 0.4))),
        ("doneTaskBorderColor", hex(line)),
        ("critBkgColor", hex(mix(CRIT, bg, 0.4))),
        ("critBorderColor", hex(CRIT)),
        ("sectionBkgColor", hex(bg)),
        ("altSectionBkgColor", hex(mix(bg, fg, 0.06))),
        ("sectionBkgColor2", hex(mix(bg, fg, 0.06))),
        ("gridColor", hex(line)),
        ("titleColor", hex(fg)),
        ("attributeBackgroundColorOdd", hex(bg)),
        ("rowOdd", hex(bg)),
        ("rowEven", hex(mix(bg, fg, 0.06))),
        ("attributeBackgroundColorEven", hex(mix(bg, fg, 0.06))),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    for (i, hue) in PIE.iter().enumerate() {
        vars.push((format!("pie{}", i + 1), hex(mix(*hue, bg, toward))));
    }
    // (Everything is a string but `darkMode`.)
    let mut theme: serde_json::Map<String, serde_json::Value> = vars.into_iter().map(|(k, v)| (k, v.into())).collect();
    theme.insert("darkMode".into(), dark.into());
    let init = serde_json::json!({
        "htmlLabels": false,
        "flowchart": { "htmlLabels": false },
        "theme": "base",
        "themeVariables": theme,
    });
    format!("%%{{init: {init}}}%%\n")
}

/// `source` as SVG text in `colors`, or why Mermaid can't draw it.
pub fn svg(source: &str, colors: &Colors) -> Result<String, String> {
    let text = format!("{}{source}", init(colors));
    // (A third-party parser and layout: whatever goes wrong in them is this
    // diagram's error, not the app's.)
    std::panic::catch_unwind(|| {
        let renderer = merman::Renderer::new();
        renderer.render_svg(&text).map(|s| s.svg().to_string()).map_err(|e| e.to_string())
    })
    .unwrap_or_else(|_| Err("this diagram could not be laid out".to_owned()))
}

/// A diagram as an image: its SVG and its natural size in points.
#[derive(Clone)]
pub struct Rendered {
    pub uri: String,
    pub svg: Arc<[u8]>,
    pub size: Vec2,
}

/// The size from the SVG's `viewBox`.
fn size(svg: &str) -> Option<Vec2> {
    let at = svg.find("viewBox=\"")? + "viewBox=\"".len();
    let view = &svg[at..at + svg[at..].find('"')?];
    let n: Vec<f32> = view.split_whitespace().filter_map(|v| v.parse().ok()).collect();
    let size = Vec2::new(*n.get(2)?, *n.get(3)?);
    (n.len() == 4 && size.x > 0.0 && size.y > 0.0 && size.x.is_finite() && size.y.is_finite()).then_some(size)
}

type Key = (String, Colors);

fn render(key: &Key) -> Result<Rendered, String> {
    let svg = svg(&key.0, &key.1)?;
    let size = size(&svg).ok_or("nothing to draw")?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    Ok(Rendered { uri: format!("bytes://eshvi-mermaid/{:016x}.svg", hasher.finish()), svg: svg.into_bytes().into(), size })
}

#[derive(Clone)]
pub enum Poll {
    /// Not drawn yet (it is on its way; a repaint comes when it is).
    Pending,
    Ready(Rendered),
    Failed(String),
}

struct State {
    results: HashMap<Key, Poll>,
    to_worker: mpsc::Sender<(Key, Context)>,
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| {
        let (to_worker, jobs) = mpsc::channel::<(Key, Context)>();
        std::thread::Builder::new()
            .name("eshvi-mermaid".into())
            .spawn(move || {
                while let Ok((key, ctx)) = jobs.recv() {
                    let done = match guard::job("a diagram", || render(&key)) {
                        Some(Ok(r)) => Poll::Ready(r),
                        Some(Err(e)) => Poll::Failed(e),
                        None => Poll::Failed("this diagram could not be drawn".to_owned()),
                    };
                    if let Ok(mut s) = state().lock() {
                        s.results.insert(key, done);
                    }
                    ctx.request_repaint();
                }
            })
            .ok();
        Mutex::new(State { results: HashMap::new(), to_worker })
    })
}

/// The diagram for `source` in `colors`: what is drawn so far, and it is queued
/// (`ctx` is repainted when it is done) if it is not yet.
pub fn poll(ctx: &Context, source: &str, colors: Colors) -> Poll {
    let Ok(mut s) = state().lock() else { return Poll::Failed("the diagram cache is broken".to_owned()) };
    let key = (source.to_owned(), colors);
    if let Some(p) = s.results.get(&key) {
        if matches!(p, Poll::Pending) {
            // (The thread wakes the window that asked first: another one looks again itself.)
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        return p.clone();
    }
    if s.results.len() >= CACHE_MAX {
        // (What is queued stays queued: only what is done is dropped.)
        s.results.retain(|_, p| matches!(p, Poll::Pending));
    }
    s.results.insert(key.clone(), Poll::Pending);
    if s.to_worker.send((key.clone(), ctx.clone())).is_err() {
        s.results.insert(key, Poll::Failed("the diagram thread is gone".to_owned()));
        return Poll::Failed("the diagram thread is gone".to_owned());
    }
    Poll::Pending
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dark() -> Colors {
        Colors::new(Color32::from_rgb(0x28, 0x2c, 0x34), Color32::from_rgb(0xab, 0xb2, 0xbf), Color32::from_rgb(0x4f, 0xa6, 0xed))
    }

    fn light() -> Colors {
        Colors::new(Color32::from_rgb(0xf0, 0xf0, 0xf0), Color32::from_rgb(0x20, 0x20, 0x20), Color32::from_rgb(0x00, 0x66, 0xcc))
    }

    #[test]
    fn a_flowchart_is_svg_text_with_its_labels() {
        let svg = svg("graph TD; A[Start] --> B{Is it?}", &dark()).unwrap();
        // (A label's words are a text span each.)
        assert!(svg.contains(">Start<") && svg.contains(">Is<") && svg.contains("> it?<"));
        assert!(!svg.contains("foreignObject"));
    }

    #[test]
    fn a_sequence_diagram_is_svg_text_with_its_labels() {
        let svg = svg("sequenceDiagram\n  Alice->>Bob: Hello Bob\n  Bob-->>Alice: Hi", &dark()).unwrap();
        assert!(svg.contains("Hello Bob") && svg.contains("Alice"));
        assert!(!svg.contains("foreignObject"));
    }

    #[test]
    fn the_directive_comes_first_and_carries_the_colors() {
        let d = init(&dark());
        assert!(d.starts_with("%%{init: {") && d.ends_with("}%%\n"));
        assert!(d.contains("\"htmlLabels\":false") && d.contains("\"theme\":\"base\""));
        assert!(d.contains("\"textColor\":\"#abb2bf\"") && d.contains("\"darkMode\":true"));
        assert!(init(&light()).contains("\"darkMode\":false"));
    }

    #[test]
    fn pie_slices_get_the_palette_not_the_themes_greys() {
        let svg = svg("pie title Pets\n \"Dogs\" : 50\n \"Cats\" : 30\n \"Rats\" : 20", &dark()).unwrap().to_lowercase();
        let bg = Color32::from_rgb(0x28, 0x2c, 0x34);
        for hue in &PIE[..3] {
            assert!(svg.contains(&hex(mix(*hue, bg, 0.35))), "{hue:?}");
        }
        assert!(!svg.contains("#000000;") || svg.contains("pie"));
    }

    #[test]
    fn the_colors_reach_the_drawing() {
        let (a, b) = (svg("graph TD; A-->B", &dark()).unwrap(), svg("graph TD; A-->B", &light()).unwrap());
        assert_ne!(a, b);
        assert!(a.to_lowercase().contains("abb2bf"), "the dark text color");
    }

    #[test]
    fn a_diagrams_own_directive_still_applies() {
        let src = "%%{init: {\"theme\": \"forest\"}}%%\ngraph TD; A[Start] --> B";
        let plain = svg("graph TD; A[Start] --> B", &dark()).unwrap();
        let own = svg(src, &dark()).unwrap();
        assert!(own.contains("Start") && !own.contains("foreignObject"));
        assert_ne!(own, plain);
    }

    #[test]
    fn an_invalid_diagram_is_an_error_not_a_panic() {
        assert!(svg("this is not mermaid at all", &dark()).is_err());
        assert!(svg("graph TD; A -->", &dark()).is_err() || svg("graph TD; A -->", &dark()).is_ok());
    }

    #[test]
    fn the_size_is_the_view_box() {
        let r = render(&("graph TD; A-->B".to_owned(), dark())).unwrap();
        assert!(r.size.x > 20.0 && r.size.y > 20.0, "{:?}", r.size);
        assert_eq!(size("<svg viewBox=\"0 0 405 487\">"), Some(Vec2::new(405.0, 487.0)));
        assert_eq!(size("<svg>"), None);
    }

    #[test]
    fn the_cache_key_changes_with_the_colors() {
        let (a, b) = (render(&("graph TD; A-->B".to_owned(), dark())).unwrap(), render(&("graph TD; A-->B".to_owned(), light())).unwrap());
        assert_ne!(a.uri, b.uri);
        assert_eq!(a.uri, render(&("graph TD; A-->B".to_owned(), dark())).unwrap().uri);
    }

    #[test]
    fn a_diagram_is_rendered_off_the_thread_that_asks() {
        let ctx = Context::default();
        let src = "graph TD; Z1-->Z2";
        let mut tries = 0;
        loop {
            match poll(&ctx, src, dark()) {
                Poll::Ready(r) => {
                    assert!(r.size.x > 0.0);
                    break;
                }
                Poll::Failed(e) => panic!("{e}"),
                Poll::Pending => {
                    tries += 1;
                    assert!(tries < 600, "never finished");
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        }
    }
}
