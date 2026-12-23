//! 哪几栏在哪个系统窗口里、怎么分的（分屏规格 3.1）。纯逻辑：不碰外壳与模型。

use std::collections::BTreeMap;

use berth_shell::layout::{Axis, LayoutTree};
use berth_ui_model::model::WindowId;
use term_proto::msg::{LayoutNode, WindowLayout};

/// 分出来的栏从这里起编号：每个系统窗口的第一栏与窗口同号，不会撞。
const FIRST: WindowId = 1 << 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Leaf(WindowId),
    Split {
        axis: Axis,
        children: Vec<Node>,
        /// 各孩子的尺寸（点）；空 = 均分。
        sizes: Vec<f32>,
    },
}

#[derive(Debug)]
struct Win {
    root: Node,
    active: WindowId,
    /// 当前栏临时占满窗口。换栏、分栏、收起、换位置时还原；不存进布局。
    zoomed: bool,
}

#[derive(Debug)]
pub struct Splits {
    wins: BTreeMap<WindowId, Win>,
    next: WindowId,
}

impl Default for Splits {
    fn default() -> Splits {
        Splits {
            wins: BTreeMap::new(),
            next: FIRST,
        }
    }
}

/// 一栏在窗口里的位置（窗口算作 1 × 1）：左、上、右、下。
type Rect = [f32; 4];

impl Node {
    fn leaves(&self, out: &mut Vec<WindowId>) {
        match self {
            Node::Leaf(v) => out.push(*v),
            Node::Split { children, .. } => children.iter().for_each(|c| c.leaves(out)),
        }
    }

    /// 把叶子 `at` 沿 `axis` 分成两栏，新的在后面。已经在同方向的一层里时加进那一层。
    fn split(&mut self, at: WindowId, axis: Axis, new: WindowId) -> bool {
        if *self == Node::Leaf(at) {
            *self = Node::Split {
                axis,
                children: vec![Node::Leaf(at), Node::Leaf(new)],
                sizes: Vec::new(),
            };
            return true;
        }
        let Node::Split {
            axis: mine,
            children,
            sizes,
        } = self
        else {
            return false;
        };
        if *mine == axis
            && let Some(i) = children.iter().position(|c| *c == Node::Leaf(at))
        {
            children.insert(i + 1, Node::Leaf(new));
            sizes.clear();
            return true;
        }
        children.iter_mut().any(|c| c.split(at, axis, new))
    }

    /// 去掉叶子 `v`；剩一个孩子的那层收掉，和上一层同方向的并进上一层。返回 None = 什么都不剩。
    fn without(self, v: WindowId) -> Option<Node> {
        let Node::Split {
            axis,
            children,
            mut sizes,
        } = self
        else {
            return (self != Node::Leaf(v)).then_some(self);
        };
        let before = children.len();
        let mut kept: Vec<Node> = Vec::new();
        for c in children {
            match c.without(v) {
                Some(Node::Split {
                    axis: a,
                    children: inner,
                    ..
                }) if a == axis => {
                    sizes.clear();
                    kept.extend(inner);
                }
                Some(c) => kept.push(c),
                None => {}
            }
        }
        if kept.len() != before {
            sizes.clear();
        }
        match kept.len() {
            0 => None,
            1 => kept.pop(),
            _ => Some(Node::Split {
                axis,
                children: kept,
                sizes,
            }),
        }
    }

    fn swap(&mut self, a: WindowId, b: WindowId) {
        match self {
            Node::Leaf(v) if *v == a => *v = b,
            Node::Leaf(v) if *v == b => *v = a,
            Node::Leaf(_) => {}
            Node::Split { children, .. } => children.iter_mut().for_each(|c| c.swap(a, b)),
        }
    }

    fn rects(&self, r: Rect, out: &mut Vec<(WindowId, Rect)>) {
        let (axis, children, sizes) = match self {
            Node::Leaf(v) => return out.push((*v, r)),
            Node::Split {
                axis,
                children,
                sizes,
            } => (axis, children, sizes),
        };
        let total: f32 = sizes.iter().sum();
        let (lo, hi) = match axis {
            Axis::Horizontal => (0, 2),
            Axis::Vertical => (1, 3),
        };
        let mut at = r[lo];
        for (i, c) in children.iter().enumerate() {
            let share = match sizes.get(i) {
                Some(s) if total > 0.0 => s / total,
                _ => 1.0 / children.len() as f32,
            };
            let mut inner = r;
            inner[lo] = at;
            at += (r[hi] - r[lo]) * share;
            inner[hi] = at;
            c.rects(inner, out);
        }
    }

    fn at_path(&mut self, path: &[usize]) -> Option<&mut Node> {
        let Some((i, rest)) = path.split_first() else {
            return Some(self);
        };
        match self {
            Node::Split { children, .. } => children.get_mut(*i)?.at_path(rest),
            Node::Leaf(_) => None,
        }
    }

    fn layout(&self) -> LayoutTree {
        match self {
            Node::Leaf(v) => LayoutTree::Leaf(crate::app::slot(*v)),
            Node::Split {
                axis,
                children,
                sizes,
            } => LayoutTree::Split {
                axis: *axis,
                children: children.iter().map(Node::layout).collect(),
                sizes_pt: (0..children.len()).map(|i| sizes.get(i).copied()).collect(),
            },
        }
    }

    /// 存的样子。没有 pane 的栏略去（剩一栏的那层收掉）。
    fn save(&self, pane: &dyn Fn(WindowId) -> Option<String>) -> Option<LayoutNode> {
        match self {
            Node::Leaf(v) => Some(LayoutNode {
                pane: pane(*v)?,
                ..Default::default()
            }),
            Node::Split {
                axis,
                children,
                sizes,
            } => {
                let mut kept: Vec<LayoutNode> = children
                    .iter()
                    .enumerate()
                    .filter_map(|(i, c)| {
                        let mut n = c.save(pane)?;
                        n.size = sizes.get(i).map_or(0, |s| s.round().max(1.0) as u32);
                        Some(n)
                    })
                    .collect();
                if kept.len() == 1 {
                    let mut only = kept.remove(0);
                    only.size = 0;
                    return Some(only);
                }
                (!kept.is_empty()).then_some(LayoutNode {
                    vertical: *axis == Axis::Vertical,
                    children: kept,
                    ..Default::default()
                })
            }
        }
    }
}

impl Splits {
    /// 新开的系统窗口：一栏，与窗口同号。
    pub fn open(&mut self, window: WindowId) {
        self.wins.insert(
            window,
            Win {
                root: Node::Leaf(window),
                active: window,
                zoomed: false,
            },
        );
    }

    /// 系统窗口关了；返回它的各栏。
    pub fn close_window(&mut self, window: WindowId) -> Vec<WindowId> {
        let views = self.views(window);
        self.wins.remove(&window);
        views
    }

    pub fn windows(&self) -> Vec<WindowId> {
        self.wins.keys().copied().collect()
    }

    pub fn views(&self, window: WindowId) -> Vec<WindowId> {
        let mut out = Vec::new();
        if let Some(w) = self.wins.get(&window) {
            w.root.leaves(&mut out);
        }
        out
    }

    /// 现在看得见的几栏，当前栏在前。
    pub fn shown(&self, window: WindowId) -> Vec<WindowId> {
        let active = self.active(window);
        let mut views = self.views(window);
        if self.covered(window) > 0 {
            views.retain(|v| Some(*v) == active);
        }
        views.sort_by_key(|v| Some(*v) != active);
        views
    }

    /// 没放大时 `view` 占窗口的几分之几：(宽, 高)。
    pub fn share(&self, view: WindowId) -> Option<(f32, f32)> {
        let win = self.wins.get(&self.window_of(view)?)?;
        let mut all = Vec::new();
        win.root.rects([0.0, 0.0, 1.0, 1.0], &mut all);
        let r = all.iter().find(|(v, _)| *v == view)?.1;
        Some((r[2] - r[0], r[3] - r[1]))
    }

    /// 这一栏在哪个系统窗口。
    pub fn window_of(&self, view: WindowId) -> Option<WindowId> {
        self.wins
            .keys()
            .copied()
            .find(|w| self.views(*w).contains(&view))
    }

    /// 系统窗口的当前栏。
    pub fn active(&self, window: WindowId) -> Option<WindowId> {
        self.wins.get(&window).map(|w| w.active)
    }

    /// 这一栏成了它那个窗口的当前栏；返回是不是换了。
    pub fn focus(&mut self, view: WindowId) -> bool {
        let Some(w) = self.window_of(view).and_then(|w| self.wins.get_mut(&w)) else {
            return false;
        };
        let changed = std::mem::replace(&mut w.active, view) != view;
        w.zoomed &= !changed;
        changed
    }

    /// 同一个窗口里有别的栏、而且当前栏不是它：画面要压暗。
    pub fn is_dimmed(&self, view: WindowId) -> bool {
        self.window_of(view)
            .is_some_and(|w| self.active(w) != Some(view))
    }

    /// 把 `view` 分成两栏，返回新的一栏（成为当前栏）。
    pub fn split(&mut self, view: WindowId, axis: Axis) -> Option<WindowId> {
        let w = self.window_of(view)?;
        let new = self.next;
        let win = self.wins.get_mut(&w)?;
        if !win.root.split(view, axis, new) {
            return None;
        }
        self.next += 1;
        (win.active, win.zoomed) = (new, false);
        Some(new)
    }

    /// 收起一栏（不会收起最后一栏）；返回收起后的当前栏。
    pub fn collapse(&mut self, view: WindowId) -> Option<WindowId> {
        let w = self.window_of(view)?;
        let views = self.views(w);
        if views.len() < 2 {
            return None;
        }
        // 焦点给它前面的那一栏，没有就给后面的。
        let i = views.iter().position(|v| *v == view)?;
        let next = views[if i > 0 { i - 1 } else { 1 }];
        let win = self.wins.get_mut(&w)?;
        let root = std::mem::replace(&mut win.root, Node::Leaf(next));
        win.root = root.without(view)?;
        win.zoomed = false;
        if win.active == view {
            win.active = next;
        }
        Some(win.active)
    }

    /// 当前栏占满窗口，再来一次还原；只有一栏时什么也不做（false）。
    pub fn toggle_zoom(&mut self, window: WindowId) -> bool {
        let many = self.views(window).len() > 1;
        let Some(w) = self.wins.get_mut(&window).filter(|_| many) else {
            return false;
        };
        w.zoomed = !w.zoomed;
        true
    }

    /// 有一栏占满窗口时，被它盖住的还有几栏。
    pub fn covered(&self, window: WindowId) -> usize {
        match self.wins.get(&window) {
            Some(w) if w.zoomed => self.views(window).len() - 1,
            _ => 0,
        }
    }

    /// 与那一边挨着的一栏对调位置；那一边没有时不动（false）。
    pub fn swap(&mut self, view: WindowId, side: Side) -> bool {
        let Some(other) = self.neighbor(view, side) else {
            return false;
        };
        let win = self.window_of(view).and_then(|w| self.wins.get_mut(&w));
        let Some(win) = win else { return false };
        win.root.swap(view, other);
        win.zoomed = false;
        true
    }

    /// `view` 那一边挨着的一栏；有几个时取挨着的边最长的。
    pub fn neighbor(&self, view: WindowId, side: Side) -> Option<WindowId> {
        const NEAR: f32 = 1e-4;
        let win = self.wins.get(&self.window_of(view)?)?;
        let mut all = Vec::new();
        win.root.rects([0.0, 0.0, 1.0, 1.0], &mut all);
        let me = all.iter().find(|(v, _)| *v == view)?.1;
        // (我的哪条边, 对方的哪条边, 另一个方向的起止)
        let (mine, theirs, lo, hi) = match side {
            Side::Left => (0, 2, 1, 3),
            Side::Right => (2, 0, 1, 3),
            Side::Up => (1, 3, 0, 2),
            Side::Down => (3, 1, 0, 2),
        };
        all.iter()
            .filter(|(v, r)| *v != view && (r[theirs] - me[mine]).abs() < NEAR)
            .map(|(v, r)| (*v, r[hi].min(me[hi]) - r[lo].max(me[lo])))
            .filter(|(_, shared)| *shared > NEAR)
            // 一样长时取前面的（max_by 取最后一个，所以倒着看）。
            .rev()
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(v, _)| v)
    }

    /// 分隔条拖完了：`path` 那一层各孩子的尺寸。
    pub fn set_sizes(&mut self, window: WindowId, path: &[usize], new: &[f32]) {
        let node = self
            .wins
            .get_mut(&window)
            .and_then(|w| w.root.at_path(path));
        if let Some(Node::Split {
            children, sizes, ..
        }) = node
            && children.len() == new.len()
            && new.iter().all(|s| s.is_finite() && *s > 0.0)
        {
            *sizes = new.to_vec();
        }
    }

    pub fn layout(&self, window: WindowId) -> Option<LayoutTree> {
        self.wins.get(&window).map(|w| match w.zoomed {
            true => Node::Leaf(w.active).layout(),
            false => w.root.layout(),
        })
    }

    /// 所有窗口的布局，交给 daemon 存。没有 pane 的窗口略去。
    pub fn save(&self, pane: &dyn Fn(WindowId) -> Option<String>) -> Vec<WindowLayout> {
        self.wins
            .values()
            .filter_map(|w| {
                Some(WindowLayout {
                    root: Some(w.root.save(pane)?),
                    focused: pane(w.active).unwrap_or_default(),
                })
            })
            .collect()
    }

    /// 一个窗口的布局（它当前标签的分屏）；没有 pane 的不算。
    pub fn save_one(
        &self,
        window: WindowId,
        pane: &dyn Fn(WindowId) -> Option<String>,
    ) -> Option<WindowLayout> {
        let w = self.wins.get(&window)?;
        Some(WindowLayout {
            root: Some(w.root.save(pane)?),
            focused: pane(w.active).unwrap_or_default(),
        })
    }

    /// 按存着的布局摆好 `window`（刚开、一栏）。`known`：这个 pane 还在。
    /// 返回每一栏显示什么；空 = 没有一个还在，照旧一栏。
    pub fn restore(
        &mut self,
        window: WindowId,
        saved: &WindowLayout,
        known: &dyn Fn(&str) -> bool,
    ) -> Vec<(WindowId, String)> {
        let Some(root) = saved.root.as_ref() else {
            return Vec::new();
        };
        let mut shown: Vec<(WindowId, String)> = Vec::new();
        let mut next = self.next;
        let Some(root) = load(root, 0, known, &mut |pane| {
            // 同一个窗口里不重复显示一个 pane。
            if shown.iter().any(|(_, p)| p == pane) {
                return None;
            }
            // 第一栏与窗口同号。
            let v = match shown.is_empty() {
                true => window,
                false => {
                    next += 1;
                    next - 1
                }
            };
            shown.push((v, pane.to_string()));
            Some(v)
        }) else {
            return Vec::new();
        };
        self.next = next;
        let active = shown
            .iter()
            .find(|(_, p)| *p == saved.focused)
            .map_or(window, |(v, _)| *v);
        self.wins.insert(
            window,
            Win {
                root,
                active,
                zoomed: false,
            },
        );
        shown
    }
}

/// 深度与 daemon 那边的上限一致；更深的不看。
const MAX_DEPTH: usize = 16;

fn load(
    n: &LayoutNode,
    depth: usize,
    known: &dyn Fn(&str) -> bool,
    view: &mut dyn FnMut(&str) -> Option<WindowId>,
) -> Option<Node> {
    if depth >= MAX_DEPTH {
        return None;
    }
    if n.children.is_empty() {
        return known(&n.pane)
            .then(|| view(&n.pane))
            .flatten()
            .map(Node::Leaf);
    }
    let mut kept = Vec::new();
    let mut sizes = Vec::new();
    for c in &n.children {
        if let Some(node) = load(c, depth + 1, known, view) {
            kept.push(node);
            sizes.push(c.size as f32);
        }
    }
    // 少了几栏、或者有没记尺寸的：这一层均分。
    if kept.len() != n.children.len() || sizes.contains(&0.0) {
        sizes.clear();
    }
    match kept.len() {
        0 => None,
        1 => kept.pop(),
        _ => Some(Node::Split {
            axis: match n.vertical {
                true => Axis::Vertical,
                false => Axis::Horizontal,
            },
            children: kept,
            sizes,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Axis::{Horizontal as H, Vertical as V};

    /// 左边 1，右边上下两栏 a、b。
    fn nested() -> (Splits, WindowId, WindowId) {
        let mut s = Splits::default();
        s.open(1);
        let a = s.split(1, H).unwrap();
        let b = s.split(a, V).unwrap();
        (s, a, b)
    }

    #[test]
    fn splitting_the_same_way_stays_in_one_row() {
        let mut s = Splits::default();
        s.open(1);
        let a = s.split(1, H).unwrap();
        let b = s.split(1, H).unwrap();
        assert!(a >= FIRST && b > a);
        assert_eq!(s.views(1), [1, b, a]);
        assert_eq!(s.active(1), Some(b));
        match s.layout(1).unwrap() {
            LayoutTree::Split {
                children, sizes_pt, ..
            } => {
                assert_eq!(children.len(), 3);
                assert_eq!(sizes_pt, [None, None, None]);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn collapsing_gives_the_space_back() {
        let (mut s, a, b) = nested();
        assert_eq!(s.collapse(a), Some(b));
        assert_eq!(s.views(1), [1, b]);
        assert_eq!(s.collapse(b), Some(1));
        assert_eq!(s.layout(1), Some(LayoutTree::Leaf(crate::app::slot(1))));
        assert_eq!(s.collapse(1), None, "the last column stays");
        // 收掉中间一层后同方向的并起来：左右 [1, 上下[a, 左右[b, c]]] 收起 a。
        let (mut s, a, b) = nested();
        let c = s.split(b, H).unwrap();
        s.collapse(a);
        assert_eq!(s.views(1), [1, b, c]);
        assert!(
            matches!(s.layout(1), Some(LayoutTree::Split { children, .. }) if children.len() == 3)
        );
        // 第一栏也能收起，窗口还是那个窗口。
        s.collapse(1);
        assert_eq!((s.window_of(b), s.windows()), (Some(1), vec![1]));
    }

    #[test]
    fn neighbors_follow_the_geometry() {
        let (mut s, a, b) = nested();
        assert_eq!(s.neighbor(a, Side::Left), Some(1));
        assert_eq!(s.neighbor(b, Side::Left), Some(1));
        assert_eq!(s.neighbor(a, Side::Down), Some(b));
        assert_eq!(s.neighbor(b, Side::Up), Some(a));
        assert_eq!(s.neighbor(1, Side::Right), Some(a), "ties go to the first");
        s.set_sizes(1, &[1], &[100.0, 300.0]);
        assert_eq!(s.neighbor(1, Side::Right), Some(b), "the longer edge wins");
        assert_eq!(s.neighbor(1, Side::Left), None);
        assert_eq!(s.neighbor(1, Side::Up), None);
    }

    #[test]
    fn a_zoomed_column_covers_the_others_until_something_changes() {
        let (mut s, a, b) = nested();
        s.set_sizes(1, &[], &[200.0, 400.0]);
        let whole = s.layout(1);
        let saved = s.save(&|v| Some(format!("p{v}")));
        assert!(s.toggle_zoom(1));
        assert_eq!(s.layout(1), Some(LayoutTree::Leaf(crate::app::slot(b))));
        assert_eq!((s.covered(1), s.views(1).len()), (2, 3));
        assert_eq!(s.shown(1), [b]);
        let (w, h) = s.share(b).unwrap();
        assert!((w - 2.0 / 3.0).abs() < 1e-4 && (h - 0.5).abs() < 1e-4);
        assert_eq!(s.save(&|v| Some(format!("p{v}"))), saved, "not saved");
        // 已经是当前栏：不还原。别的栏：还原。
        assert!(!s.focus(b) && s.covered(1) == 2);
        assert!(s.focus(a) && s.covered(1) == 0);
        assert_eq!(s.layout(1), whole);
        assert_eq!(s.shown(1), [a, 1, b]);
        for change in [
            |s: &mut Splits, v| s.toggle_zoom(s.window_of(v).unwrap()),
            |s: &mut Splits, v| s.split(v, H).is_some(),
            |s: &mut Splits, v| s.collapse(v).is_some(),
            |s: &mut Splits, v| s.swap(v, Side::Left),
        ] {
            let (mut s, a, _) = nested();
            s.focus(a);
            s.toggle_zoom(1);
            assert!(change(&mut s, a) && s.covered(1) == 0);
        }
        let mut one = Splits::default();
        one.open(1);
        assert!(!one.toggle_zoom(1), "a single column has nothing to cover");
    }

    #[test]
    fn swapping_moves_the_columns_and_not_the_sizes() {
        let (mut s, a, b) = nested();
        s.set_sizes(1, &[], &[200.0, 400.0]);
        assert!(s.swap(b, Side::Left));
        assert_eq!((s.views(1), s.active(1)), (vec![b, a, 1], Some(b)));
        let Some(LayoutTree::Split { sizes_pt, .. }) = s.layout(1) else {
            panic!()
        };
        assert_eq!(sizes_pt, [Some(200.0), Some(400.0)]);
        assert!(!s.swap(b, Side::Left) && !s.swap(b, Side::Up));
        assert!(s.swap(a, Side::Down));
        assert_eq!(s.views(1), [b, 1, a]);
    }

    #[test]
    fn windows_do_not_mix() {
        let (mut s, a, _) = nested();
        s.open(2);
        let c = s.split(2, H).unwrap();
        assert_eq!((s.window_of(a), s.window_of(c)), (Some(1), Some(2)));
        assert_eq!(s.neighbor(c, Side::Right), None);
        assert!(s.is_dimmed(1) && !s.is_dimmed(c) && s.is_dimmed(2));
        assert!(s.focus(2) && !s.focus(2));
        assert_eq!(s.close_window(2), [2, c]);
        assert_eq!(s.window_of(c), None);
        s.open(3);
        assert!(!s.is_dimmed(3));
    }

    #[test]
    fn untouched_layers_keep_their_sizes() {
        let (mut s, _, b) = nested();
        s.set_sizes(1, &[], &[200.0, 400.0]);
        s.set_sizes(1, &[1], &[50.0, 70.0]);
        s.set_sizes(1, &[1], &[50.0]); // 数目不对的不理
        s.set_sizes(1, &[0, 3], &[1.0, 1.0]);
        s.split(b, V);
        let Some(LayoutTree::Split {
            sizes_pt, children, ..
        }) = s.layout(1)
        else {
            panic!()
        };
        assert_eq!(sizes_pt, [Some(200.0), Some(400.0)]);
        assert!(
            matches!(&children[1], LayoutTree::Split { sizes_pt, .. } if sizes_pt == &[None; 3])
        );
    }

    #[test]
    fn a_layout_survives_saving() {
        let (mut s, a, b) = nested();
        s.set_sizes(1, &[], &[200.0, 400.0]);
        s.focus(a);
        let name = |v: WindowId| Some(format!("p{v}"));
        let saved = s.save(&name);
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].focused, format!("p{a}"));

        let mut t = Splits::default();
        t.open(1);
        let shown = t.restore(1, &saved[0], &|_| true);
        let panes: Vec<&str> = shown.iter().map(|(_, p)| p.as_str()).collect();
        assert_eq!(panes, ["p1", &format!("p{a}"), &format!("p{b}")]);
        assert_eq!(shown[0].0, 1);
        assert_eq!(t.active(1), Some(shown[1].0));
        let back: std::collections::HashMap<_, _> = shown.into_iter().collect();
        assert_eq!(t.save(&|v| back.get(&v).cloned()), saved);
        // 恢复之后新分的不撞号。
        let new = t.split(1, H).unwrap();
        assert!(!back.contains_key(&new));
    }

    #[test]
    fn missing_panes_leave_no_holes() {
        let (s, a, _) = nested();
        let saved = s.save(&|v| Some(format!("p{v}")));
        let gone = format!("p{a}");
        let mut t = Splits::default();
        t.open(1);
        assert_eq!(t.restore(1, &saved[0], &|p| p != gone).len(), 2);
        assert_eq!(t.views(1).len(), 2);
        assert!(t.restore(1, &saved[0], &|_| false).is_empty());
        // 还在等 pane 的栏不存。
        assert_eq!(
            s.save(&|v| (v == 1).then(|| "x".into()))[0].root,
            Some(LayoutNode {
                pane: "x".into(),
                ..Default::default()
            })
        );
        assert!(s.save(&|_| None).is_empty());
    }

    #[test]
    fn save_one_round_trips_restore() {
        let (s, _, _) = nested();
        let name = |v: WindowId| Some(format!("p{v}"));
        let one = s.save_one(1, &name).unwrap();
        assert_eq!(vec![one.clone()], s.save(&name));
        let mut t = Splits::default();
        t.open(1);
        let shown: std::collections::HashMap<_, _> =
            t.restore(1, &one, &|_| true).into_iter().collect();
        assert_eq!(t.save_one(1, &|v| shown.get(&v).cloned()), Some(one));
        assert_eq!(s.save_one(99, &name), None);
    }
}
