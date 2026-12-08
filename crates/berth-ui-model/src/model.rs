//! 应用状态：连接、pane 列表镜像、窗口的选中与未读（S1b 规格 5.4；计划 2 Global Constraints）。
//! `handle` 吃一个事件、吐要做的事；不碰 IO，窗口层（计划 3）负责把效果落地。

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use term_proto::frame_msg::Frame;
use term_proto::msg::{PaneActivity, PaneState, Snapshot, StatePatch, state_op};

pub type WindowId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnState {
    Connecting,
    Connected,
    Disconnected,
}

/// 侧栏里的一个 pane。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneView {
    pub id: String,
    /// 命令名：argv[0] 的文件名。
    pub name: String,
    pub alive: bool,
    pub exit_code: Option<i32>,
    pub attached: bool,
    pub out_seq: u64,
    pub cols: u16,
    pub rows: u16,
    created: u64,
}

impl PaneView {
    fn from_state(p: &PaneState) -> PaneView {
        let name = p
            .argv
            .first()
            .map(|a| a.rsplit(['/', '\\']).next().unwrap_or(a).to_string())
            .unwrap_or_default();
        PaneView {
            id: p.id.clone(),
            name,
            alive: p.alive,
            exit_code: p.exit_code,
            attached: p.attached,
            out_seq: p.out_seq,
            cols: u16::try_from(p.cols).unwrap_or(u16::MAX),
            rows: u16::try_from(p.rows).unwrap_or(u16::MAX),
            created: p.created_unix_ms,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// 握手完成，带着 daemon 的状态快照。
    Connected(Snapshot),
    Disconnected,
    Patch(StatePatch),
    Activity(PaneActivity),
    WindowOpened {
        window: WindowId,
        cols: u16,
        rows: u16,
    },
    WindowClosed(WindowId),
    WindowFocused(WindowId),
    Select {
        window: WindowId,
        pane: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Send(Frame),
    RedrawCanvas(WindowId),
    RedrawSidebar,
    Reconnect { after: Duration },
}

#[derive(Debug, Default)]
struct Window {
    selected: Option<String>,
    /// 这个窗口看过的每个 pane 的 `out_seq`。
    seen: HashMap<String, u64>,
    cols: u16,
    rows: u16,
}

pub struct AppModel {
    conn: ConnState,
    instance: Option<String>,
    epoch: u64,
    /// 按创建时间排序。
    panes: Vec<PaneView>,
    windows: BTreeMap<WindowId, Window>,
    focused: Option<WindowId>,
}

impl Default for AppModel {
    fn default() -> Self {
        AppModel::new()
    }
}

impl AppModel {
    pub fn new() -> AppModel {
        AppModel {
            conn: ConnState::Connecting,
            instance: None,
            epoch: 0,
            panes: Vec::new(),
            windows: BTreeMap::new(),
            focused: None,
        }
    }

    pub fn conn(&self) -> ConnState {
        self.conn
    }

    pub fn panes(&self) -> &[PaneView] {
        &self.panes
    }

    pub fn selected(&self, w: WindowId) -> Option<&str> {
        self.windows.get(&w)?.selected.as_deref()
    }

    pub fn is_unread(&self, w: WindowId, pane: &str) -> bool {
        let (Some(win), Some(p)) = (self.windows.get(&w), self.pane(pane)) else {
            return false;
        };
        win.selected.as_deref() != Some(pane)
            && p.out_seq > win.seen.get(pane).copied().unwrap_or(0)
    }

    /// 握手用的 (instance, epoch)：同一实例时 daemon 只补发错过的补丁。
    pub fn resume(&self) -> Option<(String, u64)> {
        Some((self.instance.clone()?, self.epoch))
    }

    fn pane(&self, id: &str) -> Option<&PaneView> {
        self.panes.iter().find(|p| p.id == id)
    }

    pub fn handle(&mut self, ev: Event) -> Vec<Effect> {
        let mut fx = Vec::new();
        match ev {
            Event::Connected(s) => self.on_connected(s, &mut fx),
            Event::Disconnected => {
                self.conn = ConnState::Disconnected;
                fx.push(Effect::RedrawSidebar);
            }
            Event::Patch(p) => self.on_patch(p, &mut fx),
            Event::Activity(a) => self.on_activity(a, &mut fx),
            Event::WindowOpened { window, cols, rows } => {
                let seen = self
                    .panes
                    .iter()
                    .map(|p| (p.id.clone(), p.out_seq))
                    .collect();
                self.windows.insert(
                    window,
                    Window {
                        selected: None,
                        seen,
                        cols,
                        rows,
                    },
                );
                self.focused = Some(window);
                self.ensure_selections(&mut fx);
                fx.push(Effect::RedrawSidebar);
            }
            Event::WindowClosed(window) => {
                self.set_selection(window, None, &mut fx);
                self.windows.remove(&window);
                if self.focused == Some(window) {
                    self.focused = None;
                }
            }
            Event::WindowFocused(window) => {
                if self.windows.contains_key(&window) {
                    self.focused = Some(window);
                }
            }
            Event::Select { window, pane } => {
                if self.windows.contains_key(&window) && self.pane(&pane).is_some() {
                    self.set_selection(window, Some(pane), &mut fx);
                }
            }
        }
        fx
    }

    fn on_connected(&mut self, s: Snapshot, fx: &mut Vec<Effect>) {
        let same_instance = self.instance.as_deref() == Some(s.instance.as_str());
        let mut panes: Vec<PaneView> = s.panes.iter().map(PaneView::from_state).collect();
        if same_instance {
            // 同一个 daemon：计数可比，取较大者（快照可能比 PaneActivity 旧）。
            for p in &mut panes {
                if let Some(old) = self.pane(&p.id) {
                    p.out_seq = p.out_seq.max(old.out_seq);
                }
            }
        } else {
            // 新实例：计数从头开始，旧的已看值没有意义，当作都看过。
            for win in self.windows.values_mut() {
                win.seen = panes.iter().map(|p| (p.id.clone(), p.out_seq)).collect();
            }
        }
        panes.sort_by_key(|p| p.created);
        self.panes = panes;
        self.instance = Some(s.instance);
        self.epoch = s.epoch;
        self.conn = ConnState::Connected;
        self.prune_selections(fx);
        self.ensure_selections(fx);
        fx.push(Effect::RedrawSidebar);
    }

    fn on_patch(&mut self, patch: StatePatch, fx: &mut Vec<Effect>) {
        self.epoch = patch.epoch;
        for op in patch.ops {
            match op.op {
                Some(state_op::Op::UpsertPane(p)) => {
                    let mut view = PaneView::from_state(&p);
                    match self.panes.iter_mut().find(|x| x.id == view.id) {
                        Some(slot) => {
                            // 补丁里的 out_seq 可能落后于 PaneActivity。
                            view.out_seq = view.out_seq.max(slot.out_seq);
                            *slot = view;
                        }
                        None => self.panes.push(view),
                    }
                }
                Some(state_op::Op::RemovePane(r)) => self.panes.retain(|p| p.id != r.id),
                None => {}
            }
        }
        self.panes.sort_by_key(|p| p.created);
        self.prune_selections(fx);
        self.ensure_selections(fx);
        fx.push(Effect::RedrawSidebar);
    }

    fn on_activity(&mut self, a: PaneActivity, fx: &mut Vec<Effect>) {
        let Some(p) = self.panes.iter_mut().find(|p| p.id == a.pane) else {
            return;
        };
        p.out_seq = p.out_seq.max(a.out_seq);
        let out_seq = p.out_seq;
        for win in self.windows.values_mut() {
            if win.selected.as_deref() == Some(a.pane.as_str()) {
                win.seen.insert(a.pane.clone(), out_seq);
            }
        }
        fx.push(Effect::RedrawSidebar);
    }

    /// 选中的 pane 已经不在：清掉（之后由 `ensure_selections` 改选）。
    fn prune_selections(&mut self, fx: &mut Vec<Effect>) {
        let gone: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(_, w)| {
                w.selected
                    .as_deref()
                    .is_some_and(|id| self.pane(id).is_none())
            })
            .map(|(id, _)| *id)
            .collect();
        for w in gone {
            self.set_selection(w, None, fx);
        }
    }

    /// 没有选中的窗口选第一个 pane。
    fn ensure_selections(&mut self, fx: &mut Vec<Effect>) {
        let Some(first) = self.panes.first().map(|p| p.id.clone()) else {
            return;
        };
        let empty: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(_, w)| w.selected.is_none())
            .map(|(id, _)| *id)
            .collect();
        for w in empty {
            self.set_selection(w, Some(first.clone()), fx);
        }
    }

    /// 改变一个窗口显示的 pane；选中即把它的输出记为已看。
    fn set_selection(&mut self, w: WindowId, pane: Option<String>, fx: &mut Vec<Effect>) {
        let out_seq = pane
            .as_deref()
            .and_then(|id| self.pane(id))
            .map(|p| p.out_seq);
        let Some(win) = self.windows.get_mut(&w) else {
            return;
        };
        if let (Some(id), Some(seq)) = (pane.as_ref(), out_seq) {
            win.seen.insert(id.clone(), seq);
        }
        if win.selected == pane {
            return;
        }
        win.selected = pane;
        fx.push(Effect::RedrawCanvas(w));
        fx.push(Effect::RedrawSidebar);
    }
}
