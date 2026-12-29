//! Themes: which color each name has. The engine and `ed-syntax` say only names (`selection`,
//! `function.macro`); a theme file says how they look.

use std::collections::HashMap;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use ed_proto::{Change, WORD};
use ed_syntax::Languages;
use egui::Color32;
use grid::{DefaultColors, Editor, HlAttr, HlId, Underline};
use serde::Deserialize;
use ui::code::{CodeColors, Span};
use ui::renderer::rgb;

/// The themes that come with Eshvi, the first one first.
const OWN: [(&str, &str); 3] =
    [("night", include_str!("../themes/night.toml")), ("day", include_str!("../themes/day.toml")), ("nordfox", include_str!("../themes/nordfox.toml"))];

/// The theme there is without a `config.toml`.
pub const DEFAULT: &str = OWN[0].0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Style {
    pub fg: Option<u32>,
    pub bg: Option<u32>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    /// The color of a wavy line under it.
    pub wavy: Option<u32>,
}

impl Style {
    /// This one with what `top` says on top of it.
    pub fn with(self, top: Style) -> Style {
        Style {
            fg: top.fg.or(self.fg),
            bg: top.bg.or(self.bg),
            bold: self.bold || top.bold,
            italic: self.italic || top.italic,
            underline: self.underline || top.underline,
            wavy: top.wavy.or(self.wavy),
        }
    }

    pub fn attr(self) -> HlAttr {
        HlAttr {
            foreground: self.fg,
            background: self.bg,
            bold: self.bold,
            italic: self.italic,
            special: self.wavy,
            underline: match self {
                Style { wavy: Some(_), .. } => Underline::Curl,
                Style { underline: true, .. } => Underline::Line,
                _ => Underline::None,
            },
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub background: u32,
    pub foreground: u32,
    ui: HashMap<String, Style>,
    syntax: HashMap<String, Style>,
    /// The terminals' colors 0 to 15.
    terminal: [Option<u32>; 16],
}

/// What `[terminal]` calls its colors.
const TERMINAL: [&str; 8] = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];

/// The names in `[ui]` whose color alone is the one behind the text.
const BEHIND: [&str; 7] = ["selection", "search", "popup.selection", "background", "gutter", "cursor_line", "bracket"];

/// The names in `[ui]` whose color alone is that of a wavy line under the text, and those whose
/// color it is in a theme that doesn't have them.
const UNDER: [(&str, &str); 4] = [("diagnostic.error", "error"), ("diagnostic.warning", "warning"), ("diagnostic.info", "info"), ("diagnostic.hint", "hint")];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    ui: HashMap<String, Value>,
    #[serde(default)]
    syntax: HashMap<String, Value>,
    #[serde(default)]
    terminal: HashMap<String, String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Value {
    Color(String),
    Style(Parts),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Parts {
    fg: Option<String>,
    bg: Option<String>,
    #[serde(default)]
    bold: bool,
    #[serde(default)]
    italic: bool,
    #[serde(default)]
    underline: bool,
    wavy: Option<String>,
}

fn color(text: &str) -> Result<u32, String> {
    let digits = text.strip_prefix('#').filter(|d| d.len() == 6 && d.chars().all(|c| c.is_ascii_hexdigit()));
    digits.and_then(|d| u32::from_str_radix(d, 16).ok()).ok_or_else(|| format!("{text:?} isn't a color such as \"#192330\""))
}

fn styles(values: HashMap<String, Value>, behind: &[&str]) -> Result<HashMap<String, Style>, String> {
    let style = |name: &str, value: Value| -> Result<Style, String> {
        Ok(match value {
            Value::Color(c) if behind.iter().any(|b| name == *b || name.strip_prefix(b).is_some_and(|rest| rest.starts_with('.'))) => {
                Style { bg: Some(color(&c)?), ..Style::default() }
            }
            Value::Color(c) if UNDER.iter().any(|(u, _)| name == *u) => Style { wavy: Some(color(&c)?), ..Style::default() },
            Value::Color(c) => Style { fg: Some(color(&c)?), ..Style::default() },
            Value::Style(p) => Style {
                fg: p.fg.as_deref().map(color).transpose()?,
                bg: p.bg.as_deref().map(color).transpose()?,
                bold: p.bold,
                italic: p.italic,
                underline: p.underline,
                wavy: p.wavy.as_deref().map(color).transpose()?,
            },
        })
    };
    values.into_iter().map(|(name, value)| style(&name, value).map(|s| (name.clone(), s)).map_err(|e| format!("{name}: {e}"))).collect()
}

/// The style of a name, or of the longest first part of it that has one (`function.macro`,
/// then `function`).
fn find(styles: &HashMap<String, Style>, name: &str) -> Option<Style> {
    let mut name = name;
    loop {
        if let Some(style) = styles.get(name) {
            return Some(*style);
        }
        name = &name[..name.rfind('.')?];
    }
}

/// The themes there are: Eshvi's own, and the files in `folder`.
pub fn names(folder: &Path) -> Vec<String> {
    let files = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path());
    let mut names: Vec<String> = files.filter(|p| p.extension().is_some_and(|e| e == "toml")).filter_map(|p| Some(p.file_stem()?.to_str()?.to_owned())).collect();
    names.sort();
    let mut all: Vec<String> = OWN.iter().map(|(name, _)| (*name).to_owned()).collect();
    names.retain(|n| !all.contains(n));
    all.extend(names);
    all
}

impl Theme {
    pub fn parse(text: &str) -> Result<Theme, String> {
        let file: File = toml::from_str(text).map_err(|e| e.to_string().trim_end().to_owned())?;
        let (ui, syntax) = (styles(file.ui, &BEHIND)?, styles(file.syntax, &[])?);
        let background = ui.get("background").and_then(|s| s.bg).ok_or("[ui] needs a background, such as \"#192330\"")?;
        let foreground = ui.get("foreground").and_then(|s| s.fg).ok_or("[ui] needs a foreground, such as \"#cdcecf\"")?;
        let mut terminal = [None; 16];
        for (name, value) in &file.terminal {
            let (plain, bright) = name.strip_prefix("bright_").map_or((name.as_str(), 0), |n| (n, 8));
            let at = TERMINAL.iter().position(|n| *n == plain).ok_or_else(|| format!("[terminal] has no color {name}"))?;
            terminal[at + bright] = Some(color(value).map_err(|e| format!("{name}: {e}"))?);
        }
        Ok(Theme { background, foreground, ui, syntax, terminal })
    }

    /// The theme of this name: a file in `folder`, else one of Eshvi's own.
    pub fn load(folder: &Path, name: &str) -> Result<Theme, String> {
        // (A name, not a way out of the folder.)
        if name.is_empty() || name.contains(['/', '\\']) {
            return Err(format!("{name:?} isn't the name of a theme"));
        }
        let path = folder.join(format!("{name}.toml"));
        match std::fs::read_to_string(&path) {
            Ok(text) => Theme::parse(&text).map_err(|e| format!("The theme in {} has an error. {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let own = OWN.iter().find(|(n, _)| *n == name).map(|(_, text)| Theme::parse(text).expect("Eshvi's own themes are right"));
                own.ok_or_else(|| format!("There is no theme {name}: neither {} nor one of Eshvi's own ({})", path.display(), OWN.map(|(n, _)| n).join(", ")))
            }
            Err(e) => Err(format!("{} can't be read: {e}", path.display())),
        }
    }

    /// Eshvi's own.
    pub fn own() -> Theme {
        Theme::parse(OWN[0].1).expect("Eshvi's own themes are right")
    }

    pub fn ui(&self, name: &str) -> Style {
        find(&self.ui, name).unwrap_or_default()
    }

    /// How a text looks that something is wrong with (`Severity::span`), or that nothing uses.
    pub fn problem(&self, name: &str) -> Style {
        find(&self.ui, name).unwrap_or_else(|| match UNDER.iter().find(|(u, _)| name == *u) {
            Some((_, like)) => Style { wavy: self.ui(like).fg, ..Style::default() },
            None => Style { fg: self.ui("line_number").fg, ..Style::default() },
        })
    }

    /// What is behind the line numbers and the marks beside them.
    pub fn gutter(&self) -> u32 {
        self.ui("gutter").bg.unwrap_or_else(|| {
            let part = |shift: u32| {
                let of = |color: u32| (color >> shift) & 0xff;
                ((of(self.background) * 24 + of(self.foreground)) / 25) << shift
            };
            part(16) | part(8) | part(0)
        })
    }

    /// What is behind the line that the cursor is in: like the gutter's, if the theme has none.
    pub fn cursor_line(&self) -> u32 {
        self.ui("cursor_line").bg.unwrap_or_else(|| self.gutter())
    }

    /// The bracket at the cursor and the one that goes with it.
    pub fn bracket(&self) -> Style {
        find(&self.ui, "bracket.match").unwrap_or(Style { bg: self.ui("search.match").bg, bold: true, ..Style::default() })
    }

    /// The word at the cursor, wherever it shows.
    pub fn word(&self) -> Style {
        find(&self.ui, WORD).unwrap_or(Style { underline: true, ..Style::default() })
    }

    /// The letter to type to jump to a place.
    pub fn jump(&self) -> Style {
        find(&self.ui, "jump").unwrap_or(Style { bold: true, ..self.ui("search.current") })
    }

    /// The rest of the text while one is typed.
    pub fn faint(&self) -> Style {
        Style { fg: self.ui("line_number").fg, ..Style::default() }
    }

    /// The dots after a line that others are hidden under.
    pub fn fold(&self) -> Style {
        find(&self.ui, "fold").unwrap_or(Style { fg: self.ui("line_number").fg, bg: self.ui("selection").bg, ..Style::default() })
    }

    /// What a language server says between the words.
    pub fn inlay_hint(&self) -> Style {
        find(&self.ui, "inlay_hint").unwrap_or(Style { fg: self.ui("line_number").fg, ..Style::default() })
    }

    /// The line at the edge of a block.
    pub fn guide(&self) -> Style {
        Style { fg: find(&self.ui, "guide").unwrap_or_else(|| self.ui("line_number")).fg, ..Style::default() }
    }

    /// The mark at a line that is different from what git has.
    pub fn change(&self, change: Change) -> Style {
        let (name, like) = match change {
            Change::Added => ("change.added", "hint"),
            Change::Modified => ("change.modified", "info"),
            Change::RemovedBelow | Change::RemovedAbove => ("change.removed", "error"),
        };
        find(&self.ui, name).unwrap_or(Style { fg: self.ui(like).fg, ..Style::default() })
    }

    /// `None`: it is plain text.
    pub fn syntax(&self, name: &str) -> Option<Style> {
        find(&self.syntax, name)
    }

    /// Give the shared drawing these colors, by the names of Neovim's that it looks for.
    pub fn apply(&self, editor: &mut Editor) {
        let error = self.ui("error").fg.unwrap_or(0xf14c4c);
        editor.default_colors = DefaultColors { fg: self.foreground, bg: self.background, sp: error };
        let whole = Style { fg: Some(self.foreground), bg: Some(self.background), ..Style::default() };
        let groups = [
            ("Pmenu", "popup"),
            ("NormalFloat", "popup"),
            ("PmenuSel", "popup.selection"),
            ("Search", "search.match"),
            ("CurSearch", "search.current"),
            ("LineNr", "line_number"),
            ("Cursor", "cursor"),
            ("DiagnosticError", "error"),
            ("DiagnosticWarn", "warning"),
            ("DiagnosticInfo", "info"),
            ("DiagnosticHint", "hint"),
            (ui::popup::ACCENT, "accent"),
        ];
        editor.term_colors = self.terminal;
        editor.hl_groups.clear();
        for (id, (group, name)) in (1..).zip(groups) {
            let Some(style) = find(&self.ui, name) else { continue };
            // (What a popup's selection doesn't say is the popup's.)
            let under = if name.starts_with("popup.") { whole.with(self.ui("popup")) } else { Style::default() };
            editor.hl.insert(id, under.with(style).attr());
            editor.hl_groups.insert(group.to_owned(), id);
        }
        editor.hl_generation += 1;
    }
}

/// The ids up to this one are `Theme::apply`'s.
pub const LAST_GROUP: HlId = 99;

/// Code in popups and previews: read by the grammars that files use, in the theme's colors.
pub struct Colors {
    pub languages: Arc<Languages>,
    pub theme: Arc<Theme>,
}

impl CodeColors for Colors {
    /// (All of it is read, whatever the `ranges`: a grammar needs what is before them.)
    fn spans(&self, lines: &[String], ranges: &[Range<usize>], lang: &str, fg: Color32) -> Option<Vec<Option<Vec<Span>>>> {
        let text = lines.join("\n");
        let found = self.languages.highlight(&text, lang)?;
        let mut out = vec![None; lines.len()];
        let (mut start, mut next) = (0, 0);
        for (i, line) in lines.iter().enumerate() {
            let end = start + line.len();
            while found.get(next).is_some_and(|s| s.end <= start) {
                next += 1;
            }
            if ranges.iter().any(|r| r.contains(&i)) {
                let on_line = found[next..].iter().take_while(|s| s.start < end);
                let spans = on_line.filter(|s| s.start.max(start) < s.end.min(end)).filter_map(|s| {
                    let Style { fg: own, bold, italic, .. } = self.theme.syntax(&s.name)?;
                    Some(Span { start: s.start.max(start) - start, end: s.end.min(end) - start, color: own.map_or(fg, rgb), bold, italic })
                });
                out[i] = Some(spans.collect());
            }
            start = end + 1;
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fg(fg: u32) -> Style {
        Style { fg: Some(fg), ..Style::default() }
    }

    #[test]
    fn a_name_without_a_style_has_its_first_parts() {
        let theme = Theme::own();
        assert_eq!(theme.syntax("function.macro"), Some(fg(0xc94f6d)));
        assert_eq!(theme.syntax("function.method"), theme.syntax("function"));
        assert_eq!(theme.syntax("keyword.conditional.ternary"), theme.syntax("keyword"));
        assert_eq!(theme.syntax("variable"), None);
        assert_eq!(theme.syntax("variable.parameter"), None);
        // A color alone is behind the text where that is what is colored.
        assert_eq!(theme.ui("selection"), Style { bg: Some(0x2b3b51), ..Style::default() });
        assert_eq!(theme.ui("line_number"), fg(0x71839b));
        assert_eq!(theme.ui("no.such"), Style::default());
    }

    #[test]
    fn what_is_wrong_has_a_wavy_line() {
        let wavy = |c| Style { wavy: Some(c), ..Style::default() };
        let own = Theme::own();
        assert_eq!((own.problem("diagnostic.error"), own.problem("diagnostic.unused")), (wavy(0xc94f6d), fg(0x738091)));
        assert_eq!((own.problem("diagnostic.error").attr().underline, own.problem("diagnostic.error").attr().special), (Underline::Curl, Some(0xc94f6d)));
        // A theme that doesn't have the names, and one that says more.
        let mut theme = Theme::parse("[ui]\nbackground = \"#000000\"\nforeground = \"#ffffff\"\nwarning = \"#010203\"\nline_number = \"#040506\"\n\"diagnostic.hint\" = { wavy = \"#070809\", bold = true }").unwrap();
        assert_eq!((theme.problem("diagnostic.warning"), theme.problem("diagnostic.unused")), (wavy(0x010203), fg(0x040506)));
        assert_eq!(theme.problem("diagnostic.hint"), Style { bold: true, ..wavy(0x070809) });
        theme.ui.clear();
        assert_eq!(theme.problem("diagnostic.error"), Style::default());
    }

    #[test]
    fn eshvis_own_themes_have_the_same_names() {
        let names = |t: &Theme| {
            let mut names: Vec<String> = t.ui.keys().chain(t.syntax.keys()).cloned().collect();
            names.sort();
            names
        };
        let all: Vec<Theme> = OWN.iter().map(|(_, text)| Theme::parse(text).unwrap()).collect();
        assert_eq!(names(&all[0]), names(&all[1]));
        assert!(all.iter().all(|t| t.terminal.iter().all(Option::is_some)));
    }

    #[test]
    fn a_theme_is_a_file_or_one_of_eshvis_own() {
        let dir = std::env::temp_dir().join(format!("eshvi-themes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(Theme::load(&dir, "night"), Ok(Theme::own()));
        let write = |text: &str| std::fs::write(dir.join("mine.toml"), text).unwrap();
        write("[ui]\nbackground = \"#000000\"\nforeground = \"#ffffff\"\nselection = { fg = \"#010203\", bold = true }\n");
        let mine = Theme::load(&dir, "mine").unwrap();
        assert_eq!((Theme::own().gutter(), mine.gutter()), (0x1f2b3a, 0x0a0a0a), "a theme without one has nearly its background");
        assert_eq!((mine.background, mine.ui("selection")), (0, Style { fg: Some(0x010203), bold: true, ..Style::default() }));
        for (text, wrong) in [
            ("[ui]\nbackground = \"#000000\"", "needs a foreground"),
            ("[ui]\nbackground = \"black\"\nforeground = \"#ffffff\"", "background: \"black\" isn't a color"),
            ("[ui", "error"),
            ("[ui]\nbackground = \"#000000\"\nforeground = \"#ffffff\"\n[colors]", "colors"),
        ] {
            write(text);
            assert!(Theme::load(&dir, "mine").is_err_and(|e| e.contains("mine.toml") && e.contains(wrong)), "{text}: {:?}", Theme::load(&dir, "mine"));
        }
        assert!(Theme::load(&dir, "none").is_err_and(|e| e.contains("night, day")));
        assert!(Theme::load(&dir, "../mine").is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Popups and messages find the theme's colors under the names they look for.
    #[test]
    fn the_shared_drawing_has_the_themes_colors() {
        let mut editor = Editor::new();
        Theme::own().apply(&mut editor);
        let popup = ui::popup::PopupTheme::from_editor(&editor);
        assert_eq!((popup.bg, popup.sel_bg, popup.sel_fg), (rgb(0x212e3f), rgb(0x3c5372), rgb(0xcdcecf)));
        assert_eq!(popup.accent, rgb(0x719cd6));
        assert_eq!(ui::decorations::DecoColors::from_editor(&editor).warning, rgb(0xdbc074));
        assert!(editor.hl.keys().all(|id| *id <= LAST_GROUP));
    }

    #[test]
    fn a_span_over_lines_is_on_each_of_them() {
        let nowhere = std::env::temp_dir().join("eshvi-has-nothing-here");
        let colors = Colors { languages: Arc::new(Languages::new(nowhere.clone(), nowhere)), theme: Arc::new(Theme::own()) };
        let lines: Vec<String> = ["/* é", "", "end */ fn f() {}", "fn g() {}"].map(String::from).to_vec();
        let first = 0..3;
        let spans = colors.spans(&lines, std::slice::from_ref(&first), "rs", Color32::WHITE).unwrap();
        let on = |i: usize| spans[i].as_ref().map(|s| s.iter().map(|s| (&lines[i][s.start..s.end], s.color, s.italic)).collect::<Vec<_>>());
        let (comment, keyword) = (rgb(0x738091), rgb(0x9d79d6));
        assert_eq!(on(0).unwrap(), [("/* é", comment, true)]);
        assert_eq!(on(1).unwrap(), []);
        assert_eq!(on(2).unwrap()[..2], [("end */", comment, true), ("fn", keyword, false)]);
        assert_eq!(on(3), None);
        assert!(colors.spans(&lines, std::slice::from_ref(&first), "klingon", Color32::WHITE).is_none());
    }
}
