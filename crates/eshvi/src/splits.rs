//! Where the splits are in the window: a row with its file's name on top of each, a line
//! between two that can be moved, and where one that is dragged would go.

use ed_proto::{Area, Frame, Place, Side, ViewId};
use egui::{Pos2, Rect, Vec2};

/// A split on the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub view: ViewId,
    /// The row with the file's name.
    pub header: Rect,
    pub text: Rect,
    /// Where it ends at the right: the line there, or the window's edge. (The line has half a column
    /// that no text is in.)
    pub edge: f32,
}

impl Placed {
    pub fn all(&self) -> Rect {
        self.header.union(self.text).with_max_x(self.edge)
    }

    /// How many whole cells the text has room for: columns and rows.
    pub fn cells(&self, cell: Vec2) -> (usize, usize) {
        let size = self.text.size();
        // (A little less than a cell too little is rounding.)
        let fit = |room: f32, one: f32| ((room / one + 0.01).floor() as usize).max(1);
        (fit(size.x, cell.x), fit(size.y, cell.y))
    }
}

/// A line between two parts of the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    pub id: u32,
    /// It goes down, and moves sideways.
    pub across: bool,
    /// Its place in the window, as `ResizeSplit` has it.
    pub at: f32,
    pub from: Pos2,
    pub to: Pos2,
    /// Where it can be grabbed.
    pub grab: Rect,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Splits {
    pub placed: Vec<Placed>,
    pub lines: Vec<Line>,
}

/// How far above and below a line that goes across it can be grabbed. (One that goes down has
/// a column of its own.)
const REACH: f32 = 3.0;

/// Put the splits into `room`, for text with cells of this size.
pub fn place(frame: &Frame, room: Rect, header: f32, cell: Vec2) -> Splits {
    let x = |share: f32| (room.min.x + share * room.width()).round();
    let y = |share: f32| (room.min.y + share * room.height()).round();
    // (Shares are sums, so an edge can be a hair off.)
    let inside = |share: f32| (0.001..0.999).contains(&share);
    let placed = frame.views.iter().map(|v| {
        let Area { x: left, y: top, width, height } = v.area;
        // (The gutter goes up to the line at its left; the text at the other side doesn't.)
        let left = x(left);
        let edge = x(v.area.x + width).max(left);
        let right = edge - if inside(v.area.x + width) { (cell.x / 2.0).floor() } else { 0.0 };
        let (top, bottom) = (y(top), y(top + height));
        let middle = (top + header).min(bottom);
        Placed {
            view: v.view,
            header: Rect::from_min_max(Pos2::new(left, top), Pos2::new(right.max(left), middle)),
            text: Rect::from_min_max(Pos2::new(left, middle), Pos2::new(right.max(left), bottom)),
            edge,
        }
    });
    let lines = frame.dividers.iter().map(|d| {
        let (from, to) = if d.across { (Pos2::new(x(d.at), y(d.from)), Pos2::new(x(d.at), y(d.to))) } else { (Pos2::new(x(d.from), y(d.at)), Pos2::new(x(d.to), y(d.at))) };
        let reach = if d.across { Vec2::new((cell.x / 2.0).max(REACH), 0.0) } else { Vec2::new(0.0, REACH) };
        Line { id: d.id, across: d.across, at: d.at, from, to, grab: Rect::from_min_max(from, to).expand2(reach) }
    });
    Splits { placed: placed.collect(), lines: lines.collect() }
}

/// How near an edge a dropped split goes beside the one there, as a share of its size.
const EDGE: f32 = 0.25;

impl Splits {
    pub fn get(&self, view: ViewId) -> Option<&Placed> {
        self.placed.iter().find(|p| p.view == view)
    }

    pub fn at(&self, pos: Pos2) -> Option<&Placed> {
        self.placed.iter().find(|p| p.all().contains(pos))
    }

    /// Where the split `dragged` (or a file, for `None`) goes if it is dropped at `pos`, and the
    /// room it would take.
    pub fn drop_at(&self, dragged: Option<ViewId>, pos: Pos2) -> Option<(ViewId, Place, Rect)> {
        let target = self.at(pos).filter(|p| Some(p.view) != dragged)?;
        let all = target.all();
        let from_min = (pos - all.min) / all.size();
        let edges = [(Side::Left, from_min.x), (Side::Right, 1.0 - from_min.x), (Side::Up, from_min.y), (Side::Down, 1.0 - from_min.y)];
        let (side, away) = edges.into_iter().min_by(|a, b| a.1.total_cmp(&b.1)).expect("there are four");
        if away >= EDGE {
            return Some((target.view, Place::Swap, all));
        }
        let half = match side {
            Side::Left => Rect::from_min_max(all.min, Pos2::new(all.center().x, all.max.y)),
            Side::Right => Rect::from_min_max(Pos2::new(all.center().x, all.min.y), all.max),
            Side::Up => Rect::from_min_max(all.min, Pos2::new(all.max.x, all.center().y)),
            Side::Down => Rect::from_min_max(Pos2::new(all.min.x, all.center().y), all.max),
        };
        Some((target.view, Place::Beside(side), half))
    }

    /// The share of the window that `pos` is at, for a line.
    pub fn share(room: Rect, across: bool, pos: Pos2) -> f32 {
        let at = (pos - room.min) / room.size();
        if across { at.x } else { at.y }
    }
}

#[cfg(test)]
mod tests {
    use ed_proto::{Divider, FileId, Mode, ViewFrame};

    use super::*;

    fn frame(areas: &[(f32, f32, f32, f32)], dividers: Vec<Divider>) -> Frame {
        let views = areas.iter().zip(1..).map(|(&(x, y, width, height), n)| ViewFrame {
            view: ViewId(n),
            file: FileId(1),
            version: 0,
            area: Area { x, y, width, height },
            top_line: 0,
            skipped_rows: 0,
            left: 0,
            line_count: 1,
            tab: 8,
            wrap: true,
            number: true,
            relative_number: false,
            cursor_line: false,
            cursors: vec![],
            lines: vec![],
            scopes: vec![],
            within: vec![],
            jump: None,
        });
        Frame { views: views.collect(), dividers, active: ViewId(1), mode: Mode::Normal, zoomed: false, recording: None, inlay_hints: true }
    }

    /// One on the left, two above each other on the right.
    fn three() -> Splits {
        let dividers = vec![Divider { id: 0, across: true, at: 0.5, from: 0.0, to: 1.0 }, Divider { id: 1, across: false, at: 0.5, from: 0.5, to: 1.0 }];
        let frame = frame(&[(0.0, 0.0, 0.5, 1.0), (0.5, 0.0, 0.5, 0.5), (0.5, 0.5, 0.5, 0.5)], dividers);
        place(&frame, Rect::from_min_size(Pos2::new(100.0, 10.0), Vec2::new(800.0, 400.0)), 20.0, Vec2::new(8.0, 16.0))
    }

    #[test]
    fn a_line_has_a_column_and_a_name_has_a_row() {
        let s = three();
        let rect = |x0, y0, x1, y1| Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1));
        assert_eq!(s.placed[0], Placed { view: ViewId(1), header: rect(100.0, 10.0, 496.0, 30.0), text: rect(100.0, 30.0, 496.0, 410.0), edge: 500.0 });
        assert_eq!(s.placed[0].all(), rect(100.0, 10.0, 500.0, 410.0), "up to the line");
        assert_eq!(s.placed[1].all(), rect(500.0, 10.0, 900.0, 210.0));
        assert_eq!(s.placed[2].header, rect(500.0, 210.0, 900.0, 230.0));
        assert_eq!(s.placed[0].cells(Vec2::new(8.0, 16.0)), (49, 23));
        assert_eq!((s.lines[0].from, s.lines[0].to), (Pos2::new(500.0, 10.0), Pos2::new(500.0, 410.0)));
        assert_eq!(s.lines[1].grab, rect(500.0, 207.0, 900.0, 213.0));
        // Room for nothing is still a cell.
        let tiny = place(&frame(&[(0.0, 0.0, 1.0, 1.0)], vec![]), Rect::from_min_size(Pos2::ZERO, Vec2::new(5.0, 5.0)), 20.0, Vec2::new(8.0, 16.0));
        assert_eq!(tiny.placed[0].cells(Vec2::new(8.0, 16.0)), (1, 1));
    }

    #[test]
    fn a_split_goes_to_the_side_it_is_dropped_at() {
        let s = three();
        let drop = |x, y| s.drop_at(Some(ViewId(1)), Pos2::new(x, y));
        let place = |x, y| drop(x, y).map(|(view, place, _)| (view, place));
        assert_eq!(place(300.0, 200.0), None, "over itself");
        assert_eq!(s.drop_at(None, Pos2::new(300.0, 200.0)).map(|d| (d.0, d.1)), Some((ViewId(1), Place::Swap)), "a file");
        assert_eq!(place(700.0, 110.0), Some((ViewId(2), Place::Swap)));
        assert_eq!(place(510.0, 110.0), Some((ViewId(2), Place::Beside(Side::Left))));
        assert_eq!(place(890.0, 120.0), Some((ViewId(2), Place::Beside(Side::Right))));
        assert_eq!(place(700.0, 215.0), Some((ViewId(3), Place::Beside(Side::Up))));
        assert_eq!(place(700.0, 400.0), Some((ViewId(3), Place::Beside(Side::Down))));
        assert_eq!(drop(700.0, 400.0).unwrap().2, Rect::from_min_max(Pos2::new(500.0, 310.0), Pos2::new(900.0, 410.0)));
        assert_eq!(place(10.0, 10.0), None);
    }

    #[test]
    fn a_place_as_a_share_of_the_window() {
        let room = Rect::from_min_size(Pos2::new(100.0, 10.0), Vec2::new(800.0, 400.0));
        assert_eq!(Splits::share(room, true, Pos2::new(300.0, 0.0)), 0.25);
        assert_eq!(Splits::share(room, false, Pos2::new(300.0, 210.0)), 0.5);
    }
}
