//! Markdown as a page, over the text of its split or in a split beside that. The engine knows
//! nothing of it: to it that is a split with the file, whose cursor the page follows.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ed_proto::{Command, FileId, Mode, Side, ViewFrame, ViewId, SEARCH_CURRENT, SEARCH_MATCH};
use egui::text_selection::LabelSelectionState;
use egui::{Context, UiBuilder};
use lists::{PreviewSearch, PreviewWin, SearchMatch};
use preview::doc_access::LinkTarget;
use preview::{CurrentMark, MarkColors, Previews};
use ui::code::CodeColors;
use ui::decorations::DecoColors;
use ui::focus::Focus;
use ui::popup::{mix, PopupTheme};
use ui::renderer::rgb;
use ui::style::Chrome;

use super::Window;
use crate::splits::Placed;

/// A split that shows a page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Page {
    file: FileId,
    /// It was opened beside the file's text, whose cursor it follows.
    pub beside: bool,
    /// The cursor's line.
    line: u32,
    /// Nothing was typed or selected in it since it is shown. (That may still go on when it is
    /// asked for.)
    quiet: bool,
}

impl Page {
    fn new(file: FileId, beside: bool) -> Self {
        Self { file, beside, line: 0, quiet: false }
    }
}

/// A split that was asked for, to have a page in it.
struct Coming {
    file: FileId,
    /// Those that there were before.
    known: Vec<ViewId>,
    /// The one that gets the keyboard back.
    back: ViewId,
    since: Instant,
}

#[derive(Default)]
pub struct Pages {
    views: HashMap<ViewId, Page>,
    coming: Option<Coming>,
    /// Those that there were the last time (`session.rs`), and since when they are waited for.
    pub back: Option<(Vec<(usize, bool)>, Instant)>,
    pub shown: Previews,
    /// The files whose texts the engine sends.
    followed: Vec<FileId>,
}

/// How long a split is waited for.
const PATIENCE: Duration = Duration::from_secs(2);

impl Pages {
    pub fn get(&self, view: ViewId) -> Option<&Page> {
        self.views.get(&view)
    }
}

/// What the search found in the lines of `view`, and the one that the cursor is on.
fn searched(view: &ViewFrame) -> Option<PreviewSearch> {
    let mut search = PreviewSearch::default();
    let at = view.cursors.first().map(|c| c.pos).unwrap_or_default();
    for line in &view.lines {
        for span in &line.spans {
            let Some(text) = line.text.get(span.start as usize..span.end as usize).filter(|t| !t.is_empty()) else { continue };
            if &*span.name != SEARCH_MATCH && &*span.name != SEARCH_CURRENT {
                continue;
            }
            if &*span.name == SEARCH_CURRENT || (line.number == at.line && (span.start..span.end).contains(&at.byte)) {
                search.current = Some(SearchMatch { line: line.number as usize + 1, col: span.start as usize, text: text.to_owned() });
            }
            if !search.texts.iter().any(|t| t == text) {
                search.texts.push(text.to_owned());
            }
        }
    }
    (!search.texts.is_empty()).then_some(search)
}

impl Window {
    pub(super) fn is_markdown(&self, file: FileId) -> bool {
        self.tab(file).is_some_and(|t| t.language.as_deref() == Some("markdown"))
    }

    /// The header of this split has the button for the preview.
    pub(super) fn has_eye(&self, view: ViewId) -> bool {
        match self.pages.get(view) {
            Some(page) => !page.beside,
            None => self.view_frame(view).is_some_and(|v| self.is_markdown(v.file)),
        }
    }

    fn view_frame(&self, view: ViewId) -> Option<&ViewFrame> {
        self.frame.as_ref()?.views.iter().find(|v| v.view == view)
    }

    /// `:Preview`
    pub(super) fn toggle_page(&mut self, beside: bool) {
        let Some(view) = self.active().map(|v| v.view) else { return };
        self.go_to_text();
        self.toggle_page_of(view, beside);
    }

    pub(super) fn toggle_page_of(&mut self, view: ViewId, beside: bool) {
        let Some((file, active)) = self.view_frame(view).map(|v| v.file).zip(self.frame.as_ref().map(|f| f.active)) else { return };
        if self.pages.get(view).is_some_and(|p| p.beside) {
            // (It is only there for the page.)
            return self.send(Command::CloseView(view));
        }
        if beside {
            if let Some((other, _)) = self.pages.views.iter().find(|(_, p)| p.beside && p.file == file) {
                return self.send(Command::CloseView(*other));
            }
        }
        let was = self.pages.views.remove(&view).is_some();
        if !was && !self.is_markdown(file) {
            return self.complain("Only Markdown has a preview");
        }
        if beside {
            let known = self.frame.iter().flat_map(|f| f.views.iter().map(|v| v.view)).collect();
            self.pages.coming = Some(Coming { file, known, back: active, since: Instant::now() });
            self.send(Command::ShowFile { file, view, beside: Some(Side::Right) });
        } else if !was {
            self.pages.views.insert(view, Page::new(file, false));
            if view == active && self.mode() != Mode::Normal {
                self.send(Command::Keys("<Esc>".into()));
            }
        }
        self.follow_pages();
    }

    /// `Esc` in a page: what a search marked there goes, or else the page, or from one beside
    /// the text it goes there.
    pub(super) fn leaves_page(&mut self) -> bool {
        let Some((view, file)) = self.active().map(|v| (v.view, v.file)) else { return false };
        let Some(page) = self.pages.get(view).copied() else { return false };
        if self.mode() != Mode::Normal || !self.editor.cmdline.is_empty() {
            return false;
        }
        self.messages.dismiss_all(&mut self.editor);
        if self.pages.shown.win(view.0.into()).is_some_and(|w| w.search.is_some()) {
            self.send(Command::Keys(":nohlsearch<CR>".into()));
        } else if page.beside {
            let text = self.frame.iter().flat_map(|f| &f.views).find(|v| v.file == file && self.pages.get(v.view).is_none()).map(|v| v.view);
            text.into_iter().for_each(|v| self.send(Command::FocusView(v)));
        } else {
            self.toggle_page_of(view, false);
        }
        true
    }

    /// The pages for the splits as they are now.
    pub(super) fn follow_pages(&mut self) {
        let Some(frame) = &self.frame else { return };
        if let Some((back, since)) = self.pages.back.take() {
            let views = back.iter().map(|(at, beside)| frame.views.get(*at).filter(|v| self.is_markdown(v.file)).map(|v| (v.view, Page::new(v.file, *beside))));
            match views.collect::<Option<Vec<_>>>() {
                Some(views) => self.pages.views.extend(views),
                None if since.elapsed() < PATIENCE => self.pages.back = Some((back, since)),
                None => {}
            }
        }
        if let Some(coming) = self.pages.coming.take() {
            match frame.views.iter().find(|v| v.file == coming.file && !coming.known.contains(&v.view)) {
                Some(new) => {
                    self.pages.views.insert(new.view, Page::new(coming.file, true));
                    self.engine.send(Command::FocusView(coming.back));
                }
                None if coming.since.elapsed() < PATIENCE => self.pages.coming = Some(coming),
                None => {}
            }
        }
        // (Whoever types or selects wants to see it.)
        let edits = !matches!(frame.mode, Mode::Normal | Mode::Line | Mode::Confirm);
        let mut views = std::mem::take(&mut self.pages.views);
        views.retain(|view, page| {
            let Some(shown) = frame.views.iter().find(|v| v.view == *view) else { return false };
            if edits && *view == frame.active && page.quiet {
                return false;
            }
            page.quiet |= !edits;
            // (A link to another file of Markdown goes to its page.)
            page.file = shown.file;
            self.is_markdown(shown.file)
        });
        let mut wins = Vec::new();
        for (view, page) in &mut views {
            let own = frame.views.iter().find(|v| v.view == *view);
            // The text beside: the active split, if that has it.
            let text = frame.views.iter().filter(|v| v.file == page.file && v.view != *view);
            let text = text.max_by_key(|v| v.view == frame.active);
            let leads = if page.beside && *view != frame.active { text.or(own) } else { own };
            let Some(leads) = leads else { continue };
            page.line = leads.cursors.first().map_or(page.line, |c| c.pos.line);
            let path = self.tab(page.file).and_then(|t| t.path.as_ref()).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            wins.push(PreviewWin { win: view.0.into(), buf: page.file.0.into(), line: page.line as usize + 1, side: page.beside, path, search: searched(leads) });
        }
        let mut files: Vec<FileId> = views.values().map(|p| p.file).collect();
        files.sort();
        files.dedup();
        self.pages.views = views;
        self.pages.shown.set_wins(wins);
        if files != self.pages.followed {
            self.pages.followed = files.clone();
            self.send(Command::FollowTexts(files));
        }
    }

    /// The splits with pages, by their place, for the next time.
    pub(super) fn pages_now(&self) -> Vec<(usize, bool)> {
        let views = self.frame.iter().flat_map(|f| f.views.iter().enumerate());
        views.filter_map(|(at, v)| Some((at, self.pages.get(v.view)?.beside))).collect()
    }

    /// ⌘C is for what is selected in a page.
    pub(super) fn page_has_selection(&self, ctx: &Context) -> bool {
        !self.pages.views.is_empty() && ctx.with_plugin::<LabelSelectionState, _>(|s| s.has_selection()).unwrap_or(false)
    }

    pub(super) fn show_page(&mut self, ui: &mut egui::Ui, painter: &egui::Painter, placed: &Placed) {
        let (rect, win) = (placed.text, i64::from(placed.view.0));
        let (fg, bg) = (rgb(self.theme.foreground), rgb(self.theme.background));
        let warning = DecoColors::from_editor(&self.editor).warning;
        let theme = PopupTheme { fg, bg, ..PopupTheme::from_editor(&self.editor) };
        let mut child = ui.new_child(UiBuilder::new().max_rect(rect).layer_id(painter.layer_id()));
        child.set_clip_rect(rect.intersect(painter.clip_rect()));
        let base = self.config.font().size;
        let size = self.config.preview.font_size.map_or(self.fonts.size, |size| (size * (base + self.zoom) / base).clamp(6.0, 72.0));
        let fonts = if size == self.fonts.size { self.fonts.clone() } else { self.fonts.with_size(size) };
        preview::style_page(&mut child, &theme, &fonts, warning);
        if self.drag.is_some() {
            child.style_mut().interaction.selectable_labels = false;
        }
        // (egui scrolls what is under the pointer, whatever is drawn over it.)
        let scrolls = !ui.input(|i| i.pointer.latest_pos()).is_some_and(|p| super::popup_at(ui.ctx(), p));
        let colors: Arc<dyn CodeColors> = self.code_colors();
        let chrome = Chrome::from_editor(&self.editor);
        let first = ui.ctx().graphics(|g| g.get(painter.layer_id()).map_or(0, |l| l.all_entries().len()));
        self.pages.shown.show(&mut child, win, Some(&colors), &fonts, fg, scrolls, &chrome, &mut self.icons);
        if let Some(search) = self.pages.shown.win(win).and_then(|p| p.search.clone()) {
            let colors = |name: &str, or: egui::Color32| {
                let style = self.theme.ui(name);
                MarkColors { bg: style.bg.map_or(or, rgb), fg: Some(style.fg.map_or(fg, rgb)) }
            };
            let cursor = colors(SEARCH_CURRENT, mix(bg, egui::Color32::from_rgb(0xff, 0x8c, 0x00), 0.8));
            let current = self.pages.shown.current_match(win);
            let current = current.as_ref().map(|(shapes, nth, text)| CurrentMark { shapes: shapes.clone(), nth: *nth, text, colors: cursor });
            let marks = preview::search_marks(ui.ctx(), painter.layer_id(), first, &search.texts, colors(SEARCH_MATCH, mix(bg, egui::Color32::YELLOW, 0.5)), current);
            painter.with_clip_rect(rect.intersect(painter.clip_rect())).extend(marks);
        }
        // The Outline goes along when the page is scrolled.
        if let Some((buf, line)) = self.pages.shown.take_scrolled() {
            let follows = self.explorer.outline_follow;
            let outline = self.explorer.outline();
            if follows && outline.buf == Some(buf) && outline.select_line(line) {
                ui.ctx().request_repaint();
            }
        }
        self.open_links(ui.ctx(), Some(placed.view));
    }

    /// Open what was clicked in the page of `view`, or in a popup: files here, and only web
    /// pages and mail elsewhere.
    pub(super) fn open_links(&mut self, ctx: &Context, view: Option<ViewId>) {
        let of = view.and_then(|v| self.view_frame(v)).and_then(|v| self.tab(v.file)).and_then(|t| t.path.as_deref()).and_then(Path::parent);
        let dir = of.map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
        for (url, target) in preview::take_links(ctx, &dir, view.is_none()) {
            match target {
                LinkTarget::File(path, _) if path.is_dir() => self.complain(&format!("That is a folder: {}", path.display())),
                LinkTarget::File(path, _) => {
                    view.into_iter().for_each(|v| self.send(Command::FocusView(v)));
                    self.set_focus(Focus::Editor);
                    self.send(Command::Open { path, at: None, beside: None });
                }
                LinkTarget::Missing(name) => self.complain(&format!("File not found: {name}")),
                LinkTarget::Refused(why) => self.editor.push_message("wmsg", &format!("Not opened: {url} ({why})")),
                _ => {}
            }
        }
    }
}
