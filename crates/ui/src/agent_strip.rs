//! The agent panel's tab strip: drawn by `paint_strip` (pure, with snapshot tests) from what
//! `agent_panel.rs` holds, and the Changes chip it shows.

use egui::{Color32, FontId, Pos2, Rect, Vec2};

use crate::agent_status::AgentState;
use crate::changes::Changes;
use crate::decorations::DecoColors;
use crate::icons::IconTextures;
use crate::popup::mix;
use crate::style::{self, Chrome, Glyph};
use crate::tab_strip;

/// A tab of the strip.
pub struct StripTab {
    /// The tab's id, what the buttons name.
    pub id: i64,
    pub title: String,
    pub current: bool,
    pub exited: bool,
    /// What it is doing: running is a pulsing dot, waiting a solid warning-colored one.
    pub state: AgentState,
    /// It went idle while not shown: a solid dot.
    pub unseen: bool,
}

/// The most urgent thing the agents have to say, for the dot on the title bar's agent toggle
/// while the panel is hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    /// One waits for the user.
    Waiting,
    /// One works.
    Running,
    /// One went idle while not shown.
    Unseen,
}

impl Signal {
    /// The color of its dot. (One that runs pulses.)
    pub fn color(self, ctx: &egui::Context, accent: Color32, warning: Color32) -> Color32 {
        match self {
            Signal::Waiting => warning,
            Signal::Running => {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
                accent.gamma_multiply(0.55 + 0.45 * (ctx.input(|i| i.time) as f32 * 4.0).sin())
            }
            Signal::Unseen => accent,
        }
    }
}

/// The most urgent of the agents' states (`unseen` is each one's flag): waiting, then running,
/// then unseen idle; none when there is nothing to report.
pub fn most_urgent(agents: impl IntoIterator<Item = (AgentState, bool)>) -> Option<Signal> {
    agents
        .into_iter()
        .filter_map(|(state, unseen)| match state {
            AgentState::Waiting => Some(Signal::Waiting),
            AgentState::Running => Some(Signal::Running),
            AgentState::Idle => unseen.then_some(Signal::Unseen),
        })
        .min_by_key(|s| *s as u8)
}

/// What the agents changed, for the chip.
#[derive(Clone)]
pub struct ChangesChip {
    pub added: usize,
    pub removed: usize,
    /// The numbers changed since the popup was last open: a dot.
    pub unseen: bool,
    pub open: bool,
    /// The colors of "+n" and "−n".
    pub colors: (Color32, Color32),
}

impl ChangesChip {
    /// The chip at the strip's right end; none while nothing is changed.
    pub fn of(changes: &Changes, deco: &DecoColors) -> Option<Self> {
        (!changes.is_empty()).then(|| {
            let (added, removed) = changes.totals();
            Self { added, removed, unseen: changes.unseen, open: changes.popup, colors: (deco.added, deco.deleted) }
        })
    }
}

/// What the strip draws.
pub struct Strip<'a> {
    pub tabs: &'a [StripTab],
    /// The panel has the keyboard.
    pub focused: bool,
    /// The color of the panel's content, which the current tab joins.
    pub content_bg: Color32,
    /// Show the history button (the default tool is Claude).
    pub resume: bool,
    pub changes: Option<ChangesChip>,
    /// The dot of a tab that waits for the user: the theme's warning color.
    pub warning: Color32,
    /// The panel fills the editor's place: the maximize button shows "restore".
    pub maximized: bool,
}

/// Where the strip's buttons were drawn, and whether something pulses.
#[derive(Default)]
pub struct StripOut {
    pub buttons: Vec<(Rect, AgentButton)>,
    pub animating: bool,
}

/// Draw the agent panel's tab strip into `strip`: a tab per agent (a pulsing dot while it
/// works, a warning one while it waits for the user, an accent one when it went idle unseen,
/// dimmed once it exited, "×" on hover, and its state as the tooltip), the
/// history button when asked, "+" for a new agent, the Changes chip and "×" at the end to
/// hide the panel.
pub fn paint_strip(painter: &egui::Painter, strip: Rect, model: &Strip, chrome: &Chrome, font: &FontId, icons: &mut IconTextures) -> StripOut {
    let (fg, panel, accent) = (chrome.fg, chrome.panel, chrome.accent);
    let focused = model.focused;
    let content_bg = model.content_bg;
    let ctx = painter.ctx().clone();
    let painter = painter.with_clip_rect(strip.intersect(painter.clip_rect()));
    let mut out = StripOut::default();
    painter.rect_filled(strip, 0.0, panel);
    painter.hline(strip.x_range(), strip.max.y - 0.5, egui::Stroke::new(style::HAIRLINE, chrome.line()));

    let hover = ctx.input(|i| i.pointer.hover_pos()).filter(|p| strip.contains(*p));
    let (icon_w, dot_w) = ((font.size * 0.8).round(), style::button_size(strip.height()));
    let h0 = strip.height();
    let close = Rect::from_min_max(Pos2::new(strip.max.x - 4.0 - strip.height(), strip.min.y), Pos2::new(strip.max.x - 4.0, strip.max.y));
    // The maximize button, left of "×" (the panel fills the editor's place; again: back).
    let maximize = Rect::from_min_size(Pos2::new(close.min.x - h0, strip.min.y), Vec2::splat(h0));
    // What the agents changed, left of the maximize button: "+8 −3" (a dot when that
    // changed unseen); opens the Changes popup. Nothing changed: none.
    // Its room is kept first: long titles (Claude Code names its
    // terminal after the task) or several agents mustn't push it out.
    let chip = model.changes.as_ref().map(|c| {
        let small = style::scaled(font, style::SMALL);
        let plus_g = painter.layout_no_wrap(format!("+{}", c.added), small.clone(), c.colors.0);
        let minus_g = painter.layout_no_wrap(format!("−{}", c.removed), small, c.colors.1);
        let dot_w = if c.unseen { 10.0 } else { 0.0 };
        let w = 10.0 + dot_w + plus_g.size().x + 6.0 + minus_g.size().x + 10.0;
        let rect = Rect::from_min_max(Pos2::new(maximize.min.x - 4.0 - w, strip.min.y + 4.0), Pos2::new(maximize.min.x - 4.0, strip.max.y - 4.0));
        (rect, plus_g, minus_g, dot_w, c.unseen, c.open, c.colors)
    });
    // The tabs share what's left (less "+"); titles too long for their
    // share are cut with "…".
    let buttons = if model.resume { 2.0 } else { 1.0 };
    let tabs_end = chip.as_ref().map_or(maximize.min.x, |c| c.0.min.x) - 4.0 - buttons * (strip.height() + 2.0);
    let fixed = tab_strip::tab_width(icon_w, 0.0, dot_w);
    let share = (tabs_end - strip.min.x) / model.tabs.len().max(1) as f32;
    let title_max = (share - fixed).max(font.size * 1.5);
    let time = ctx.input(|i| i.time);
    let mut x = strip.min.x;
    let look = tab_strip::TabLook { chrome, content_bg, focused, height: strip.height() };
    for tab in model.tabs {
        let mut color = chrome.text(tab.current && focused);
        if tab.exited {
            color = chrome.dim(color);
        }
        let title = tab_strip::cut_title(&painter, &tab.title, font, color, title_max);
        let rect = Rect::from_min_size(Pos2::new(x, strip.min.y), Vec2::new(tab_strip::tab_width(icon_w, title.size().x, dot_w), strip.height()));
        x = rect.max.x;
        // Status in the "×" slot: a pulsing dot while it works, a solid warning one while it
        // waits for the user, an accent one when it went idle unseen.
        let dot = match tab.state {
            AgentState::Running => {
                out.animating = true;
                Some(accent.gamma_multiply(0.55 + 0.45 * (time as f32 * 4.0).sin()))
            }
            AgentState::Waiting => Some(model.warning),
            AgentState::Idle => tab.unseen.then_some(accent),
        };
        // Like the editor's file tabs: the current one in the panel's color, joined to it,
        // with an accent on top while focused (`paint_tab`).
        let hit = tab_strip::paint_tab(&painter, &look, rect, tab.current, title, color, icon_w, hover, dot, &mut |p, icon, color| {
            // An asterisk, the agent's mark.
            let c = Pos2::new(icon.min.x + icon_w * 0.4, icon.center().y);
            let r = icon_w * 0.32;
            let icon_color = if tab.current && !tab.exited { mix(accent, fg, style::TINT) } else { color };
            for k in 0..3 {
                let a = std::f32::consts::PI * (k as f32 / 3.0 + 0.5);
                let d = Vec2::new(a.cos(), a.sin()) * r;
                p.line_segment([c - d, c + d], egui::Stroke::new(style::STROKE, icon_color));
            }
        });
        if hit.hovered {
            out.buttons.push((hit.slot, AgentButton::CloseTab(tab.id)));
            tab_strip::show_strip_tooltip(&ctx, rect, if tab.exited { "Exited" } else { tab.state.label() });
        }
        out.buttons.push((rect, AgentButton::Tab(tab.id)));
    }
    // "+" and, at the right end, "×" (hide the panel).
    let h = strip.height();
    // The history icon (Claude's past conversations) comes before "+".
    if model.resume {
        let resume = Rect::from_min_size(Pos2::new(x + 2.0, strip.min.y), Vec2::splat(h));
        let on = hover.is_some_and(|p| resume.contains(p));
        style::paint_button_fill(&painter, resume, chrome, panel, on, false);
        icons.paint_codicon(&painter, "history", resume.center(), style::icon_size(h), chrome.text(on));
        out.buttons.push((resume, AgentButton::Resume));
        if on {
            tab_strip::show_strip_tooltip(&ctx, resume, "Resume Conversation");
        }
        x = resume.max.x;
    }
    let plus = Rect::from_min_size(Pos2::new(x + 2.0, strip.min.y), Vec2::splat(h));
    style::glyph_button(&painter, Glyph::Plus, plus.center(), h, chrome, panel, hover.is_some_and(|p| plus.contains(p)));
    out.buttons.push((plus, AgentButton::New));
    if maximize.min.x > plus.max.x {
        let on = hover.is_some_and(|p| maximize.contains(p));
        style::paint_button_fill(&painter, maximize, chrome, panel, on, false);
        icons.paint_codicon(&painter, if model.maximized { "screen-normal" } else { "screen-full" }, maximize.center(), style::icon_size(h), chrome.text(on));
        out.buttons.push((maximize, AgentButton::Maximize));
        if on {
            tab_strip::show_strip_tooltip(&ctx, maximize, maximize_label(model.maximized));
        }
    }
    if close.min.x > plus.max.x {
        style::glyph_button(&painter, Glyph::Cross, close.center(), h, chrome, panel, hover.is_some_and(|p| close.contains(p)));
        out.buttons.push((close, AgentButton::Hide));
    }
    if let Some((chip, plus_g, minus_g, dot_w, unseen, open, colors)) = chip {
        if chip.min.x > plus.max.x + 4.0 {
            let hovered = hover.is_some_and(|p| chip.contains(p));
            let level = if open || hovered { style::ON } else { style::SUBTLE };
            painter.rect_filled(chip, style::round(chip.height()), chrome.shade(panel, level));
            let mut cx = chip.min.x + 10.0;
            if unseen {
                painter.circle_filled(Pos2::new(cx + 2.5, chip.center().y), 3.0, accent);
                cx += dot_w;
            }
            let (pw, ph) = (plus_g.size().x, plus_g.size().y);
            painter.galley(Pos2::new(cx, chip.center().y - ph / 2.0), plus_g, colors.0);
            let mh = minus_g.size().y;
            painter.galley(Pos2::new(cx + pw + 6.0, chip.center().y - mh / 2.0), minus_g, colors.1);
            out.buttons.push((chip, AgentButton::Changes));
        }
    }
    out
}

/// A click target in the agent panel's tab strip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentButton {
    /// A tab, by id: shows that agent.
    Tab(i64),
    /// A tab's "×": ends that agent.
    CloseTab(i64),
    /// What the agents changed: opens the Changes popup.
    Changes,
    New,
    /// Past conversations (Claude only): the list to resume from.
    Resume,
    /// Fill the editor's place with the panel, or give it back.
    Maximize,
    Hide,
}

/// The maximize button's tooltip (and the menu item's name when it is on).
pub fn maximize_label(maximized: bool) -> &'static str {
    if maximized {
        "Restore Agent Panel"
    } else {
        "Maximize Agent Panel"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(id: i64, title: &str, current: bool) -> StripTab {
        StripTab { id, title: title.into(), current, exited: false, state: AgentState::Idle, unseen: false }
    }

    /// A strip with an agent at work, the current one, one that went quiet unseen and an exited one.
    fn some_tabs() -> Vec<StripTab> {
        vec![
            StripTab { state: AgentState::Running, ..tab(1, "Fix the bug in the parser", false) },
            tab(2, "Claude 2", true),
            StripTab { unseen: true, ..tab(3, "Codex 1", false) },
            StripTab { exited: true, ..tab(4, "Claude 4", false) },
        ]
    }

    const WARNING: Color32 = Color32::from_rgb(0xcc, 0xa7, 0x00);

    fn chip() -> ChangesChip {
        ChangesChip { added: 8, removed: 3, unseen: false, open: false, colors: (Color32::from_rgb(0x58, 0xa6, 0x4a), Color32::from_rgb(0xe0, 0x5d, 0x5d)) }
    }

    fn model(tabs: &[StripTab], focused: bool, resume: bool, changes: Option<ChangesChip>) -> Strip<'_> {
        Strip { tabs, focused, content_bg: Color32::TRANSPARENT, resume, changes, warning: WARNING, maximized: false }
    }

    /// The strip, dark and light: tabs with their dots, the history button, "+", the
    /// Changes chip and "×"; focused or not; a narrow panel, which cuts titles with "…".
    #[test]
    fn the_strip() {
        use egui_kittest::Harness;
        let mut results = egui_kittest::SnapshotResults::new();
        for (theme, chrome, _) in crate::style::testing::themes() {
            for (name, width, count, focused, resume, changes) in [
                ("focused", 560.0, 4, true, true, Some(chip())),
                ("unfocused", 560.0, 4, false, true, Some(chip())),
                ("plain", 560.0, 4, true, false, None),
                ("narrow", 330.0, 2, true, true, Some(ChangesChip { unseen: true, ..chip() })),
            ] {
                let mut harness = Harness::builder().with_size(Vec2::new(width, 28.0)).with_pixels_per_point(2.0).with_render_cursor(false).wgpu().build_ui(move |ui| {
                    let screen = ui.ctx().content_rect();
                    ui.painter().rect_filled(screen, 0.0, chrome.bg);
                    let tabs: Vec<StripTab> = some_tabs().into_iter().take(count).collect();
                    let changes = changes.clone();
                    let m = model(&tabs, focused, resume, changes);
                    paint_strip(ui.painter(), screen, &m, &chrome, &FontId::proportional(12.0), &mut IconTextures::default());
                });
                harness.run();
                harness.snapshot(format!("agent_strip_{name}_{theme}"));
                results.extend_harness(&mut harness);
            }
        }
        results.unwrap();
    }

    /// The strip while the panel is maximized: the button shows "restore".
    #[test]
    fn the_strip_maximized() {
        use egui_kittest::Harness;
        let mut results = egui_kittest::SnapshotResults::new();
        for (theme, chrome, _) in crate::style::testing::themes() {
            let mut harness = Harness::builder().with_size(Vec2::new(560.0, 28.0)).with_pixels_per_point(2.0).with_render_cursor(false).wgpu().build_ui(move |ui| {
                let screen = ui.ctx().content_rect();
                ui.painter().rect_filled(screen, 0.0, chrome.bg);
                let tabs: Vec<StripTab> = some_tabs().into_iter().take(2).collect();
                let m = Strip { maximized: true, ..model(&tabs, true, true, Some(chip())) };
                paint_strip(ui.painter(), screen, &m, &chrome, &FontId::proportional(12.0), &mut IconTextures::default());
            });
            harness.run();
            harness.snapshot(format!("agent_strip_maximized_{theme}"));
            results.extend_harness(&mut harness);
        }
        results.unwrap();
    }

    /// Every state in one strip: running, waiting (the current tab too), idle, idle and unseen.
    #[test]
    fn the_strip_shows_running_waiting_idle_and_unseen() {
        use egui_kittest::Harness;
        let mut results = egui_kittest::SnapshotResults::new();
        for (theme, chrome, _) in crate::style::testing::themes() {
            for (name, current) in [("waiting_current", 2), ("running_current", 1)] {
                let mut harness = Harness::builder().with_size(Vec2::new(560.0, 28.0)).with_pixels_per_point(2.0).with_render_cursor(false).wgpu().build_ui(move |ui| {
                    let screen = ui.ctx().content_rect();
                    ui.painter().rect_filled(screen, 0.0, chrome.bg);
                    let tabs = vec![
                        StripTab { state: AgentState::Running, current: current == 1, ..tab(1, "Fix the parser", false) },
                        StripTab { state: AgentState::Waiting, current: current == 2, ..tab(2, "Review the diff", false) },
                        tab(3, "Claude 3", false),
                        StripTab { unseen: true, ..tab(4, "Codex 1", false) },
                    ];
                    let m = model(&tabs, true, true, None);
                    paint_strip(ui.painter(), screen, &m, &chrome, &FontId::proportional(12.0), &mut IconTextures::default());
                });
                harness.run();
                harness.snapshot(format!("agent_strip_states_{name}_{theme}"));
                results.extend_harness(&mut harness);
            }
        }
        results.unwrap();
    }

    #[test]
    fn the_toggle_shows_the_most_urgent_state_and_nothing_when_there_is_none() {
        use AgentState::*;
        assert_eq!(most_urgent([]), None);
        assert_eq!(most_urgent([(Idle, false), (Idle, false)]), None);
        assert_eq!(most_urgent([(Idle, false), (Idle, true)]), Some(Signal::Unseen));
        assert_eq!(most_urgent([(Idle, true), (Running, false)]), Some(Signal::Running));
        assert_eq!(most_urgent([(Running, false), (Waiting, false), (Idle, true)]), Some(Signal::Waiting));
    }

    #[test]
    fn the_strip_reports_its_buttons_in_the_order_a_press_looks_for_them() {
        use egui_kittest::Harness;
        let chrome = crate::style::testing::themes()[0].1;
        let buttons_at = |width: f32, resume: bool, changes: bool| {
            let out = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let sink = out.clone();
            let mut harness = Harness::builder().with_size(Vec2::new(width, 28.0)).build_ui(move |ui| {
                let tabs = some_tabs();
                let m = model(&tabs, true, resume, changes.then(chip));
                *sink.borrow_mut() = paint_strip(ui.painter(), ui.ctx().content_rect(), &m, &chrome, &FontId::proportional(12.0), &mut IconTextures::default()).buttons;
            });
            harness.run();
            let buttons = out.borrow().clone();
            buttons
        };
        let wide = buttons_at(700.0, true, true);
        let kinds: Vec<AgentButton> = wide.iter().map(|&(_, b)| b).collect();
        // A tab per agent, then the history button, "+", "×" and the chip.
        assert_eq!(kinds.iter().filter(|b| matches!(b, AgentButton::Tab(_))).count(), 4);
        for b in [AgentButton::Resume, AgentButton::New, AgentButton::Maximize, AgentButton::Hide, AgentButton::Changes] {
            assert!(kinds.contains(&b), "{b:?} in {kinds:?}");
        }
        // The buttons don't overlap each other or the tabs.
        let rect = |b: AgentButton| wide.iter().find(|(_, k)| *k == b).unwrap().0;
        let tabs_end = (1..=4).map(|i| rect(AgentButton::Tab(i)).max.x).fold(0.0, f32::max);
        assert!(rect(AgentButton::Resume).min.x >= tabs_end && rect(AgentButton::New).min.x >= rect(AgentButton::Resume).max.x);
        assert!(rect(AgentButton::Changes).min.x > rect(AgentButton::New).max.x && rect(AgentButton::Maximize).min.x >= rect(AgentButton::Changes).max.x);
        assert!(rect(AgentButton::Hide).min.x >= rect(AgentButton::Maximize).max.x);
        // Without Claude as the default tool there is no history button; with nothing changed, no chip.
        let plain: Vec<AgentButton> = buttons_at(700.0, false, false).iter().map(|&(_, b)| b).collect();
        assert!(!plain.contains(&AgentButton::Resume) && !plain.contains(&AgentButton::Changes));
        assert!(plain.contains(&AgentButton::New) && plain.contains(&AgentButton::Hide) && plain.contains(&AgentButton::Maximize));
    }
}
