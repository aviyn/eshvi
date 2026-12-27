//! How the window is divided among splits.

use ed_proto::{Area, ViewId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Down,
    Up,
    Right,
}

impl Side {
    /// Beside, not above or below.
    fn across(self) -> bool {
        matches!(self, Side::Left | Side::Right)
    }

    fn after(self) -> bool {
        matches!(self, Side::Right | Side::Down)
    }
}

#[derive(Clone, Debug)]
enum Node {
    View(ViewId),
    /// Side by side (`across`) or one above the other, each with its share; those add up to 1.
    Group { across: bool, parts: Vec<(f32, Node)> },
}

#[derive(Clone, Debug)]
pub struct Splits {
    root: Node,
    /// The one that has the whole window for now.
    zoomed: Option<ViewId>,
}

const WHOLE: Area = Area { x: 0.0, y: 0.0, width: 1.0, height: 1.0 };
/// The least share of its group a split keeps.
const LEAST: f32 = 0.05;

impl Splits {
    pub fn new(view: ViewId) -> Splits {
        Splits { root: Node::View(view), zoomed: None }
    }

    /// Every split and its place, from the left and the top; only the zoomed one, if there is
    /// one.
    pub fn areas(&self) -> Vec<(ViewId, Area)> {
        match self.zoomed {
            Some(view) => vec![(view, WHOLE)],
            None => self.all(),
        }
    }

    fn all(&self) -> Vec<(ViewId, Area)> {
        let mut areas = Vec::new();
        self.root.areas(WHOLE, &mut areas);
        areas
    }

    pub fn views(&self) -> Vec<ViewId> {
        self.all().into_iter().map(|(v, _)| v).collect()
    }

    /// Put `new` at `side` of `view`, with half of its room.
    pub fn split(&mut self, view: ViewId, new: ViewId, side: Side) {
        self.zoomed = None;
        self.root.split(view, new, side);
    }

    /// Take `view` out; whether there was another to take its room. Its neighbor gets that.
    pub fn remove(&mut self, view: ViewId) -> bool {
        self.zoomed = None;
        !matches!(self.root, Node::View(_)) && self.root.remove(view)
    }

    /// Put `view` along the whole of `side`.
    pub fn move_to(&mut self, view: ViewId, side: Side) {
        if !self.remove(view) {
            return;
        }
        let root = std::mem::replace(&mut self.root, Node::View(view));
        let count = match &root {
            Node::Group { across, parts } if *across == side.across() => parts.len(),
            _ => 1,
        } as f32;
        let new = (1.0 / (count + 1.0), Node::View(view));
        let rest = (count / (count + 1.0), root);
        let parts = if side.after() { vec![rest, new] } else { vec![new, rest] };
        self.root = Node::Group { across: side.across(), parts };
        self.root.flatten();
    }

    /// The split that is at `side` of `view`: of several, the one beside its middle.
    pub fn beside(&self, view: ViewId, side: Side) -> Option<ViewId> {
        let areas = self.all();
        let from = areas.iter().find(|(v, _)| *v == view)?.1;
        let (x, y) = (from.x + from.width / 2.0, from.y + from.height / 2.0);
        // How far an area is in that direction, and whether it is on the line through the middle.
        let distance = |a: &Area| match side {
            Side::Left => from.x - (a.x + a.width),
            Side::Right => a.x - (from.x + from.width),
            Side::Up => from.y - (a.y + a.height),
            Side::Down => a.y - (from.y + from.height),
        };
        let faces = |a: &Area| if side.across() { a.y <= y && y <= a.y + a.height } else { a.x <= x && x <= a.x + a.width };
        areas
            .iter()
            .filter(|(v, a)| *v != view && distance(a) > -0.001 && faces(a))
            .min_by(|a, b| distance(&a.1).total_cmp(&distance(&b.1)))
            .map(|(v, _)| *v)
    }

    /// Make `view` wider (`across`) or higher by `share` of the window, or less so.
    pub fn resize(&mut self, view: ViewId, across: bool, share: f32) {
        self.root.resize(view, across, share, 1.0);
    }

    /// Give all the same room.
    pub fn balance(&mut self) {
        self.root.balance();
    }

    pub fn zoomed(&self) -> bool {
        self.zoomed.is_some()
    }

    /// Give `view` the whole window, or all their room back.
    pub fn zoom(&mut self, view: Option<ViewId>) {
        self.zoomed = view;
    }
}

impl Node {
    fn areas(&self, area: Area, out: &mut Vec<(ViewId, Area)>) {
        match self {
            Node::View(view) => out.push((*view, area)),
            Node::Group { across, parts } => {
                let mut from = 0.0;
                for (share, node) in parts {
                    let part = if *across {
                        Area { x: area.x + area.width * from, width: area.width * share, ..area }
                    } else {
                        Area { y: area.y + area.height * from, height: area.height * share, ..area }
                    };
                    node.areas(part, out);
                    from += share;
                }
            }
        }
    }

    fn has(&self, view: ViewId) -> bool {
        match self {
            Node::View(v) => *v == view,
            Node::Group { parts, .. } => parts.iter().any(|(_, n)| n.has(view)),
        }
    }

    fn split(&mut self, view: ViewId, new: ViewId, side: Side) {
        match self {
            Node::View(v) if *v == view => {
                let halves = [Node::View(view), Node::View(new)].map(|n| (0.5, n));
                let mut parts = Vec::from(halves);
                if !side.after() {
                    parts.reverse();
                }
                *self = Node::Group { across: side.across(), parts };
            }
            Node::View(_) => {}
            Node::Group { parts, .. } => {
                parts.iter_mut().for_each(|(_, n)| n.split(view, new, side));
                self.flatten();
            }
        }
    }

    /// (Only for a group.) Whether `view` was in it.
    fn remove(&mut self, view: ViewId) -> bool {
        let Node::Group { parts, .. } = self else { return false };
        let Some(i) = parts.iter().position(|(_, n)| n.has(view)) else { return false };
        if !parts[i].1.remove(view) {
            let (share, _) = parts.remove(i);
            parts[i.saturating_sub(1)].0 += share;
        }
        if parts.len() == 1 {
            *self = parts.remove(0).1;
        }
        self.flatten();
        true
    }

    /// Take groups out of groups that go the same way.
    fn flatten(&mut self) {
        let Node::Group { across, parts } = self else { return };
        let mut flat = Vec::new();
        for (share, node) in parts.drain(..) {
            match node {
                Node::Group { across: a, parts } if a == *across => flat.extend(parts.into_iter().map(|(s, n)| (s * share, n))),
                node => flat.push((share, node)),
            }
        }
        *parts = flat;
    }

    /// `size` is this node's share of the window in that direction.
    fn resize(&mut self, view: ViewId, across: bool, share: f32, size: f32) {
        let Node::Group { across: a, parts } = self else { return };
        let Some(i) = parts.iter().position(|(_, n)| n.has(view)) else { return };
        if *a != across {
            return parts[i].1.resize(view, across, share, size);
        }
        // The innermost group that goes that way is the one that changes.
        if parts[i].1.divides(view, across) {
            let size = size * parts[i].0;
            return parts[i].1.resize(view, across, share, size);
        }
        let other = if i + 1 < parts.len() { i + 1 } else { i - 1 };
        let both = parts[i].0 + parts[other].0;
        let least = LEAST.min(both / 2.0);
        parts[i].0 = (parts[i].0 + share / size).clamp(least, both - least);
        parts[other].0 = both - parts[i].0;
    }

    /// Whether a group in here that goes that way has `view`.
    fn divides(&self, view: ViewId, across: bool) -> bool {
        match self {
            Node::View(_) => false,
            Node::Group { across: a, parts } => parts.iter().any(|(_, n)| n.has(view) && (*a == across || n.divides(view, across))),
        }
    }

    /// How many splits are beside each other in that direction, at most.
    fn count(&self, across: bool) -> usize {
        match self {
            Node::View(_) => 1,
            Node::Group { across: a, parts } => {
                let counts = parts.iter().map(|(_, n)| n.count(across));
                if *a == across { counts.sum() } else { counts.max().unwrap_or(1) }
            }
        }
    }

    fn balance(&mut self) {
        let Node::Group { across, parts } = self else { return };
        let counts: Vec<f32> = parts.iter().map(|(_, n)| n.count(*across) as f32).collect();
        let total: f32 = counts.iter().sum();
        for ((share, node), count) in parts.iter_mut().zip(counts) {
            *share = count / total;
            node.balance();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const V: [ViewId; 5] = [ViewId(0), ViewId(1), ViewId(2), ViewId(3), ViewId(4)];

    fn areas(splits: &Splits) -> Vec<(u32, [i32; 4])> {
        splits.areas().iter().map(|(v, a)| (v.0, [a.x, a.y, a.width, a.height].map(|n| (n * 100.0).round() as i32))).collect()
    }

    #[test]
    fn splitting_and_closing() {
        let mut splits = Splits::new(V[0]);
        splits.split(V[0], V[1], Side::Right);
        splits.split(V[1], V[2], Side::Down);
        splits.split(V[1], V[3], Side::Right);
        assert_eq!(areas(&splits), [(0, [0, 0, 50, 100]), (1, [50, 0, 25, 50]), (3, [75, 0, 25, 50]), (2, [50, 50, 50, 50])]);
        assert!(splits.remove(V[2]));
        assert_eq!(areas(&splits), [(0, [0, 0, 50, 100]), (1, [50, 0, 25, 100]), (3, [75, 0, 25, 100])]);
        splits.balance();
        assert_eq!(areas(&splits)[1], (1, [33, 0, 33, 100]));
        assert!(splits.remove(V[0]) && splits.remove(V[3]));
        assert_eq!(areas(&splits), [(1, [0, 0, 100, 100])]);
        assert!(!splits.remove(V[1]));
    }

    #[test]
    fn finding_the_one_beside() {
        let mut splits = Splits::new(V[0]);
        splits.split(V[0], V[1], Side::Right);
        splits.split(V[1], V[2], Side::Down);
        assert_eq!(splits.beside(V[2], Side::Left), Some(V[0]));
        assert_eq!(splits.beside(V[2], Side::Up), Some(V[1]));
        assert_eq!(splits.beside(V[2], Side::Right), None);
        assert!([Some(V[1]), Some(V[2])].contains(&splits.beside(V[0], Side::Right)));
    }

    #[test]
    fn moving_resizing_and_zooming() {
        let mut splits = Splits::new(V[0]);
        splits.split(V[0], V[1], Side::Right);
        splits.split(V[1], V[2], Side::Right);
        splits.move_to(V[2], Side::Up);
        assert_eq!(areas(&splits)[0], (2, [0, 0, 100, 50]));
        splits.move_to(V[2], Side::Left);
        assert_eq!(areas(&splits).iter().map(|a| a.0).collect::<Vec<_>>(), [2, 0, 1]);
        splits.balance();
        splits.resize(V[0], true, 0.1);
        assert_eq!(areas(&splits), [(2, [0, 0, 33, 100]), (0, [33, 0, 43, 100]), (1, [77, 0, 23, 100])]);
        splits.resize(V[0], true, 5.0);
        assert_eq!(areas(&splits)[2].1[2], 5);
        splits.resize(V[0], false, 0.1);
        splits.zoom(Some(V[1]));
        assert_eq!(areas(&splits), [(1, [0, 0, 100, 100])]);
        splits.zoom(None);
        assert_eq!(splits.areas().len(), 3);
    }
}
