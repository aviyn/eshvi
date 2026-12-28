//! TeX math in Markdown previews: `$…$`, `$$…$$` and ```` ```math ```` fences, drawn as
//! SVG images (latex-rust lays them out and turns STIX Two Math's glyphs into paths).

use egui::{Color32, Image, ImageSource, Rect, RichText, Sense, Ui, Vec2};
use latex_rust::{layout_with_em_size_pt, parse, render_svg_with_metrics, Color, Dim, MathFont, MathStyle, SvgOptions};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

/// SVG's `pt` is 4/3 of egui's points (as the loader reads it): an em of `n` points
/// is rendered at `n * PT` pt so the math is as tall as the prose around it.
const PT: f32 = 0.75;
/// How many rendered formulas are kept before the cache starts over.
const CACHE_MAX: usize = 500;
/// How far below the middle of a text line its baseline is, in ems (inline math sits
/// on it).
const BASELINE_BELOW_MIDDLE: f32 = 0.26;

/// A formula as an image: its SVG and its size in points, and how far down its
/// baseline is.
#[derive(Clone)]
pub struct Rendered {
    uri: String,
    svg: Arc<[u8]>,
    pub size: Vec2,
    pub baseline: f32,
}

type Key = (String, bool, [u8; 3], u32);

fn cache() -> &'static Mutex<HashMap<Key, Result<Rendered, String>>> {
    static CACHE: OnceLock<Mutex<HashMap<Key, Result<Rendered, String>>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn font() -> Option<&'static MathFont> {
    static FONT: OnceLock<Option<MathFont>> = OnceLock::new();
    FONT.get_or_init(|| MathFont::stix_two_math().ok()).as_ref()
}

fn number(d: &Dim) -> f32 {
    d.to_dec_string().parse().unwrap_or(0.0)
}

/// `tex` as an image in `color`, `em` points to the em (for display math or not), or
/// why it isn't TeX it can lay out. Kept by what it was drawn with.
pub fn render(tex: &str, display: bool, color: Color32, em: f32) -> Result<Rendered, String> {
    let key = (tex.to_owned(), display, [color.r(), color.g(), color.b()], (em * 100.0).round() as u32);
    if let Some(done) = cache().lock().ok().and_then(|c| c.get(&key).cloned()) {
        return done;
    }
    let done = draw(tex, display, color, em, &key);
    if let Ok(mut c) = cache().lock() {
        if c.len() >= CACHE_MAX {
            c.clear();
        }
        c.insert(key, done.clone());
    }
    done
}

fn draw(tex: &str, display: bool, color: Color32, em: f32, key: &Key) -> Result<Rendered, String> {
    let font = font().ok_or("the math font is missing")?;
    let mut options = SvgOptions::new();
    options.font_size_pt = Dim::ratio((em * PT * 100.0).round().max(100.0) as i64, 100);
    options.display = display;
    options.color = Color::rgb(color.r(), color.g(), color.b());
    let style = if display { MathStyle::Display } else { MathStyle::Text };
    // (A third-party parser and layout: whatever goes wrong in them is this
    // formula's error, not the app's.)
    let image = std::panic::catch_unwind(|| {
        let ast = parse(tex).map_err(|e| e.to_string())?;
        let tree = layout_with_em_size_pt(&ast, font, style, &options.font_size_pt).map_err(|e| e.to_string())?;
        render_svg_with_metrics(&tree, font, &options).map_err(|e| e.to_string())
    })
    .map_err(|_| "this formula could not be laid out".to_owned())??;
    let scale = 1.0 / PT;
    let size = Vec2::new(number(&image.width_pt) * scale, number(&image.height_pt) * scale);
    if !(size.x > 0.0 && size.y > 0.0 && size.x.is_finite() && size.y.is_finite()) {
        return Err("nothing to draw".to_owned());
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    Ok(Rendered {
        uri: format!("bytes://eshvi-math/{:016x}.svg", hasher.finish()),
        svg: image.svg.into_bytes().into(),
        size,
        baseline: number(&image.baseline_pt) * scale,
    })
}

/// What egui_commonmark calls for each formula (`inline`: from `$…$`). The text colour
/// and size are the page's: the ui's.
pub fn show(ui: &mut Ui, tex: &str, inline: bool) {
    let em = ui.style().text_styles.get(&egui::TextStyle::Body).map_or(14.0, |f| f.size);
    let color = ui.visuals().widgets.noninteractive.fg_stroke.color;
    match render(tex, !inline, color, em) {
        Ok(r) => draw_image(ui, &r, inline, em),
        Err(e) => {
            // The TeX itself, as a warning with the reason on hover.
            ui.label(RichText::new(tex).code().color(ui.visuals().warn_fg_color)).on_hover_text(e);
        }
    }
}

fn draw_image(ui: &mut Ui, r: &Rendered, inline: bool, em: f32) {
    let max = ui.available_width().max(em);
    let size = if r.size.x > max { r.size * (max / r.size.x) } else { r.size };
    let image = Image::new(ImageSource::Bytes { uri: r.uri.clone().into(), bytes: r.svg.clone().into() });
    if inline {
        // The image sits in the row centered; its baseline goes where the text's is.
        // (No shorter than a line of text, so a formula alone in a cell or an item has
        // the line's middle to center on.)
        let line = ui.text_style_height(&egui::TextStyle::Body);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(size.x, size.y.max(line)), Sense::hover());
        let down = BASELINE_BELOW_MIDDLE * em - (r.baseline * size.y / r.size.y - size.y / 2.0);
        image.paint_at(ui, Rect::from_center_size(rect.center() + Vec2::new(0.0, down), size));
    } else {
        // Centered by its own line.
        let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), size.y), Sense::hover());
        image.paint_at(ui, Rect::from_center_size(rect.center(), size));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formulas_render_to_paths_in_the_given_color() {
        for tex in ["E=mc^2", r"\frac{a}{b}", r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}"] {
            let r = render(tex, true, Color32::from_rgb(0x12, 0x34, 0x56), 14.0).unwrap();
            let svg = String::from_utf8(r.svg.to_vec()).unwrap();
            assert!(svg.contains("<path"), "{tex}");
            assert!(svg.contains("#123456"), "{tex}");
            assert!(r.size.x > 0.0 && r.size.y > 0.0 && r.baseline > 0.0 && r.baseline < r.size.y, "{tex}");
        }
    }

    #[test]
    fn math_is_as_tall_as_the_text_it_is_in() {
        // An em of 20: a capital E is about 0.66 em tall, and the image holds a bit more.
        let r = render("E", false, Color32::WHITE, 20.0).unwrap();
        assert!(r.size.y > 10.0 && r.size.y < 30.0, "{:?}", r.size);
    }

    #[test]
    fn a_formula_that_is_not_tex_is_an_error() {
        assert!(render(r"\frac{1}{", false, Color32::WHITE, 14.0).is_err());
    }

    #[test]
    fn the_color_and_size_are_part_of_what_is_cached() {
        let (a, b, c) = (
            render("x", false, Color32::WHITE, 14.0).unwrap(),
            render("x", false, Color32::BLACK, 14.0).unwrap(),
            render("x", false, Color32::WHITE, 20.0).unwrap(),
        );
        assert_ne!(a.uri, b.uri);
        assert_ne!(a.uri, c.uri);
        assert_eq!(a.uri, render("x", false, Color32::WHITE, 14.0).unwrap().uri);
    }
}
