//! The popups at the cursor (`ui::lsp_popups`), with what the `gui_bridge` Lua plugin sends
//! for them, and the colors of code in them.

use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use nvim_bridge::gui::{GuiEvent, SyntaxStyle};
pub use ui::lsp_popups::{style_popup_ui, PopupCtx, PopupLimits};

#[derive(Default)]
pub struct LspPopups {
    popups: ui::lsp_popups::LspPopups,
    /// Syntax theme for code in popups, from the colorscheme.
    syntax: Option<Arc<crate::syntect_colors::Theme>>,
}

impl Deref for LspPopups {
    type Target = ui::lsp_popups::LspPopups;

    fn deref(&self) -> &Self::Target {
        &self.popups
    }
}

impl DerefMut for LspPopups {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.popups
    }
}

impl LspPopups {
    /// The code theme from the colorscheme, for markdown in other popups.
    pub fn syntax(&self) -> Option<Arc<crate::syntect_colors::Theme>> {
        self.syntax.clone()
    }

    pub fn handle(&mut self, ev: GuiEvent) {
        match ev {
            GuiEvent::Hover { contents, kind } => {
                let markdown = if kind == "markdown" { contents } else { format!("```\n{contents}\n```") };
                self.popups.hover(&markdown);
            }
            GuiEvent::Docs { contents, win } => self.popups.docs(&contents, win),
            GuiEvent::DocsScroll(rows) => self.popups.scroll_docs(rows),
            GuiEvent::Syntax(colors) => {
                let xml = syntax_theme(&colors);
                match syntect::highlighting::ThemeSet::load_from_reader(&mut std::io::Cursor::new(xml.as_bytes())) {
                    Ok(theme) => self.syntax = Some(Arc::new(crate::syntect_colors::Theme(theme))),
                    Err(e) => log::warn!("syntax theme: {e}"),
                }
            }
            GuiEvent::Signature(help) => self.popups.signature(help),
            GuiEvent::Diagnostic(d) => self.popups.diagnostics(d),
            GuiEvent::PopupClose(None) => self.popups.close_all(),
            GuiEvent::PopupClose(Some(kind)) => self.popups.close(kind),
            GuiEvent::Sidebar(_)
            | GuiEvent::DecoColors(_)
            | GuiEvent::DiffColors(_)
            | GuiEvent::TermColors(_)
            | GuiEvent::Copy(_)
            | GuiEvent::Preview(_)
            | GuiEvent::PreviewText { .. }
            | GuiEvent::Progress(_)
            | GuiEvent::PumDoc { .. }
            | GuiEvent::Options { .. }
            | GuiEvent::Status(_)
            | GuiEvent::Cwd { .. }
            | GuiEvent::OpenSession { .. }
            | GuiEvent::OpenFolder { .. }
            | GuiEvent::Folder { .. }
            | GuiEvent::Buffer { .. }
            | GuiEvent::Explorer(_)
            | GuiEvent::Git(_)
            | GuiEvent::TermDebug(_)
            | GuiEvent::GitDiff { .. }
            | GuiEvent::Diagnostics(_)
            | GuiEvent::Problems(_)
            | GuiEvent::Panel { .. }
            | GuiEvent::Navigate(_)
            | GuiEvent::Windows(_)
            | GuiEvent::TabsModified(_)
            | GuiEvent::Unsaved(_)
            | GuiEvent::TabDirs(_)
            | GuiEvent::Saved(_)
            | GuiEvent::DiffSaved(_)
            | GuiEvent::DiffEdit { .. }
            | GuiEvent::AgentEnv(_)
            | GuiEvent::Session(_)
            | GuiEvent::Menu(_)
            | GuiEvent::PopupMenu(_)
            | GuiEvent::PickerOpen(_)
            | GuiEvent::PickerClose(_)
            | GuiEvent::PickerPreview(_)
            | GuiEvent::PickerItems { .. }
            | GuiEvent::PickerTyped { .. }
            | GuiEvent::TreeSet(_)
            | GuiEvent::TreeSelect { .. }
            | GuiEvent::TreeMenu { .. }
            | GuiEvent::TreeUnregister(_)
            | GuiEvent::TreeRegister(_)
            | GuiEvent::TreeShow { .. }
            | GuiEvent::Outline(_)
            | GuiEvent::Action(_) => {}
        }
    }
}

/// A TextMate theme (what syntect reads) from the colorscheme's syntax
/// colors. It has no background, so code keeps the popup's.
fn syntax_theme(colors: &std::collections::BTreeMap<String, SyntaxStyle>) -> String {
    // Role → TextMate scopes (the Sublime syntaxes syntect bundles).
    const SCOPES: &[(&str, &str)] = &[
        ("comment", "comment, punctuation.definition.comment"),
        ("string", "string, punctuation.definition.string"),
        ("escape", "constant.character.escape"),
        ("number", "constant.numeric"),
        ("constant", "constant.language, constant.other, constant.character, support.constant"),
        ("keyword", "keyword, storage, storage.type, storage.modifier"),
        ("operator", "keyword.operator"),
        ("function", "entity.name.function, support.function, variable.function"),
        ("macro", "support.macro, entity.name.macro, entity.name.function.macro"),
        (
            "type",
            "entity.name.type, entity.name.struct, entity.name.enum, entity.name.trait, entity.name.class, \
             entity.name.union, support.type, support.class, storage.type.numeric, storage.type.primitive",
        ),
        ("property", "variable.other.member, variable.other.property, entity.name.field, meta.field"),
        ("parameter", "variable.parameter"),
        ("module", "entity.name.namespace, entity.name.module, support.module"),
        ("attribute", "meta.annotation, meta.attribute, entity.other.attribute-name"),
    ];
    let settings = |s: &SyntaxStyle| {
        let style = match (s.bold, s.italic) {
            (true, true) => "bold italic",
            (true, false) => "bold",
            (false, true) => "italic",
            (false, false) => "",
        };
        format!(
            "<dict><key>foreground</key><string>#{:06x}</string><key>fontStyle</key><string>{style}</string></dict>",
            s.fg
        )
    };
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
         <key>name</key><string>eshvi-n</string><key>settings</key><array>",
    );
    // Global settings first: the text color, and no background.
    out.push_str("<dict><key>settings</key>");
    match colors.get("text") {
        Some(t) => out.push_str(&format!("<dict><key>foreground</key><string>#{:06x}</string></dict>", t.fg)),
        None => out.push_str("<dict/>"),
    }
    out.push_str("</dict>");
    for (role, scopes) in SCOPES {
        if let Some(style) = colors.get(*role) {
            out.push_str(&format!("<dict><key>scope</key><string>{scopes}</string><key>settings</key>{}</dict>", settings(style)));
        }
    }
    out.push_str("</array></dict></plist>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn syntax_theme_follows_the_colorscheme_without_a_background() {
        let style = |fg, italic| SyntaxStyle { fg, italic, bold: false };
        let colors = BTreeMap::from([
            ("text".to_owned(), style(0xcdcecf, false)),
            ("keyword".to_owned(), style(0xc678dd, false)),
            ("comment".to_owned(), style(0x60728a, true)),
        ]);
        let xml = syntax_theme(&colors);
        let theme = syntect::highlighting::ThemeSet::load_from_reader(&mut std::io::Cursor::new(xml.as_bytes())).unwrap();
        assert_eq!(theme.settings.background, None, "code blocks keep the popup's background");
        assert_eq!(theme.settings.foreground.map(|c| (c.r, c.g, c.b)), Some((0xcd, 0xce, 0xcf)));
        let keyword = theme.scopes.iter().find(|i| format!("{:?}", i.scope).contains("storage")).unwrap();
        assert_eq!(keyword.style.foreground.map(|c| (c.r, c.g, c.b)), Some((0xc6, 0x78, 0xdd)));
    }
}
