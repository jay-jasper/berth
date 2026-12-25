//! 每个窗口看哪个工作区的哪个标签（工作区与标签页规格 5.3）。标签的内容在 daemon，这里只记窗口的选择。

use std::collections::HashMap;

use berth_ui_model::model::WindowId;
use term_proto::msg::{Tab, WindowLayout, Workspace, tab::Kind};

#[derive(Default)]
pub struct WindowTabs {
    by_window: HashMap<WindowId, (String, String)>,
}

impl WindowTabs {
    pub fn show(&mut self, w: WindowId, ws: &str, tab: &str) {
        self.by_window.insert(w, (ws.to_string(), tab.to_string()));
    }

    pub fn current(&self, w: WindowId) -> Option<(&str, &str)> {
        self.by_window
            .get(&w)
            .map(|(a, b)| (a.as_str(), b.as_str()))
    }

    pub fn forget(&mut self, w: WindowId) {
        self.by_window.remove(&w);
    }
}

/// 一个窗口与 daemon 的标签分屏对到哪了：最后一次对上的、自己改了正要交（或刚交）的。只记树与大小，焦点每个窗口自己的。
#[derive(Clone, Debug, Default)]
pub struct Kept {
    synced: Option<WindowLayout>,
    mine: Option<WindowLayout>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sync {
    Keep,
    /// daemon 那边换了 pane：按它重摆。
    Relayout,
    /// 自己改了：交过去（`structural`：换了 pane，马上交；只改大小的停下来再交）。
    Send {
        structural: bool,
    },
}

fn panes(l: &WindowLayout) -> Vec<String> {
    l.root
        .as_ref()
        .map(berth_ui_model::wtree::leaves)
        .unwrap_or_default()
}

/// 窗口现在的分屏 `now` 与 daemon 存的 `daemon` 对一下。daemon 只改了大小（别的窗口拖的）就留着自己的、也不回写，免得两个窗口来回抢。
pub fn reconcile(k: &mut Kept, daemon: &WindowLayout, now: &WindowLayout) -> Sync {
    let norm = |l: &WindowLayout| WindowLayout {
        root: l.root.clone(),
        focused: String::new(),
    };
    let (d, n) = (norm(daemon), norm(now));
    if k.synced.as_ref() != Some(&d) {
        let echo = k.mine.as_ref() == Some(&d);
        let differ = panes(&d) != panes(&n);
        k.synced = Some(d);
        if echo {
            return Sync::Keep;
        }
        if differ {
            k.mine = None;
            return Sync::Relayout;
        }
        k.mine = Some(n);
        return Sync::Keep;
    }
    if Some(&n) == k.mine.as_ref() || Some(&n) == k.synced.as_ref() {
        return Sync::Keep;
    }
    let structural = panes(&n) != panes(k.synced.as_ref().expect("set above"));
    k.mine = Some(n);
    Sync::Send { structural }
}

/// 按 daemon 的重摆过了：从它开始对。
pub fn synced_to(layout: &WindowLayout) -> Kept {
    Kept {
        synced: Some(WindowLayout {
            root: layout.root.clone(),
            focused: String::new(),
        }),
        mine: None,
    }
}

/// 终端标签的分屏；改动 / 文件标签没有。
pub fn layout_of(tab: &Tab) -> Option<WindowLayout> {
    match &tab.kind {
        Some(Kind::Terminal(l)) => Some(l.clone()),
        _ => None,
    }
}

/// 把 `tab` 往左（-1）、往右（1）挪一格后的位置；已经在头上、尾上是 None。
pub fn moved(ws: &Workspace, tab: &str, by: isize) -> Option<u32> {
    let i = ws.tabs.iter().position(|t| t.id == tab)? as isize + by;
    (0..ws.tabs.len() as isize).contains(&i).then_some(i as u32)
}

/// 把 `tab` 拖到 `onto` 上松手：`after` = 落在它的右半边（放到它后面），否则放到前面。
/// 给 `TabMove` 的位置（daemon 先拿掉它再插到这里）；没动、找不到：None。
pub fn dropped(ws: &Workspace, tab: &str, onto: &str, after: bool) -> Option<u32> {
    if tab == onto {
        return None;
    }
    let from = ws.tabs.iter().position(|t| t.id == tab)?;
    let rest: Vec<&str> = ws
        .tabs
        .iter()
        .filter(|t| t.id != tab)
        .map(|t| t.id.as_str())
        .collect();
    let at = rest.iter().position(|t| *t == onto)? + usize::from(after);
    (at != from).then_some(at as u32)
}

/// 除了 `tab` 以外的标签（「关闭其他」）。
pub fn others(ws: &Workspace, tab: &str) -> Vec<String> {
    ws.tabs
        .iter()
        .filter(|t| t.id != tab)
        .map(|t| t.id.clone())
        .collect()
}

/// 关掉 `closed` 之后切到哪个：右边的，没有就左边的。
pub fn after_close(ws: &Workspace, closed: &str) -> Option<String> {
    let i = ws.tabs.iter().position(|t| t.id == closed)?;
    ws.tabs
        .get(i + 1)
        .or_else(|| i.checked_sub(1).and_then(|j| ws.tabs.get(j)))
        .map(|t| t.id.clone())
}

#[cfg(test)]
mod tests {

    /// 拖到别的标签上：左半边放到它前面，右半边放到后面；拖到自己身上、放回原处：不动。
    #[test]
    fn dropping_a_tab_moves_it_before_or_after() {
        let ws = Workspace {
            tabs: ["a", "b", "c", "d"]
                .iter()
                .map(|id| term_proto::msg::Tab {
                    id: id.to_string(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        assert_eq!(dropped(&ws, "a", "c", true), Some(2)); // b c a d
        assert_eq!(dropped(&ws, "a", "c", false), Some(1)); // b a c d
        assert_eq!(dropped(&ws, "d", "a", false), Some(0)); // d a b c
        assert_eq!(dropped(&ws, "b", "a", true), None); // 原处
        assert_eq!(dropped(&ws, "b", "b", true), None);
    }
    use super::*;
    use term_proto::msg::{FileTab, LayoutNode};

    fn tab(id: &str) -> Tab {
        Tab {
            id: id.into(),
            kind: Some(Kind::File(FileTab::default())),
            ..Default::default()
        }
    }

    #[test]
    fn after_close_prefers_the_right_neighbour() {
        let ws = Workspace {
            tabs: vec![tab("a"), tab("b"), tab("c")],
            ..Default::default()
        };
        assert_eq!(after_close(&ws, "b").as_deref(), Some("c"));
        assert_eq!(after_close(&ws, "c").as_deref(), Some("b"));
        let one = Workspace {
            tabs: vec![tab("a")],
            ..Default::default()
        };
        assert_eq!(after_close(&one, "a"), None);
        assert_eq!(after_close(&ws, "zz"), None);
    }

    #[test]
    fn layout_of_terminal_tab() {
        let l = WindowLayout {
            root: Some(LayoutNode {
                pane: "p1".into(),
                ..Default::default()
            }),
            focused: "p1".into(),
        };
        let t = Tab {
            kind: Some(Kind::Terminal(l.clone())),
            ..Default::default()
        };
        assert_eq!(layout_of(&t), Some(l));
        assert_eq!(layout_of(&tab("f")), None);
    }

    #[test]
    fn two_windows_on_one_workspace_keep_their_own_tab() {
        let mut t = WindowTabs::default();
        t.show(1, "wt:a", "t1");
        t.show(2, "wt:a", "t2");
        t.show(1, "wt:a", "t3");
        assert_eq!(t.current(2), Some(("wt:a", "t2")));
        assert_eq!(t.current(1), Some(("wt:a", "t3")));
        t.forget(1);
        assert_eq!(t.current(1), None);
    }

    fn lay(panes: &[&str], size: u32, focused: &str) -> WindowLayout {
        WindowLayout {
            root: Some(LayoutNode {
                children: panes
                    .iter()
                    .map(|p| LayoutNode {
                        pane: (*p).into(),
                        size,
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            }),
            focused: focused.into(),
        }
    }

    #[test]
    fn own_changes_are_sent_and_their_echo_is_quiet() {
        let mut k = Kept::default();
        let d = lay(&["a", "b"], 100, "a");
        assert_eq!(reconcile(&mut k, &d, &d), Sync::Keep);
        // 自己拖了分隔条：只改大小，停下来再交。
        let mine = lay(&["a", "b"], 200, "a");
        assert_eq!(
            reconcile(&mut k, &d, &mine),
            Sync::Send { structural: false }
        );
        assert_eq!(reconcile(&mut k, &d, &mine), Sync::Keep, "not sent twice");
        // daemon 回过来同样的：不动。
        assert_eq!(reconcile(&mut k, &mine, &mine), Sync::Keep);
        // 换了 pane：马上交。
        let more = lay(&["a", "b", "c"], 200, "c");
        assert_eq!(
            reconcile(&mut k, &mine, &more),
            Sync::Send { structural: true }
        );
    }

    #[test]
    fn focus_alone_is_not_a_change() {
        let mut k = Kept::default();
        let d = lay(&["a", "b"], 100, "a");
        reconcile(&mut k, &d, &d);
        assert_eq!(
            reconcile(&mut k, &d, &lay(&["a", "b"], 100, "b")),
            Sync::Keep
        );
    }

    #[test]
    fn daemon_size_changes_are_not_echoed_back() {
        // 两个窗口看同一个标签：别的窗口改了大小，这边不回写。
        let mut k = Kept::default();
        let d = lay(&["a", "b"], 100, "a");
        reconcile(&mut k, &d, &d);
        let other = lay(&["a", "b"], 300, "a");
        assert_eq!(reconcile(&mut k, &other, &d), Sync::Keep);
        assert_eq!(reconcile(&mut k, &other, &d), Sync::Keep);
    }

    #[test]
    fn daemon_pane_changes_relayout() {
        let mut k = Kept::default();
        let d = lay(&["a", "b"], 100, "a");
        reconcile(&mut k, &d, &d);
        let fewer = lay(&["a"], 100, "a");
        assert_eq!(reconcile(&mut k, &fewer, &d), Sync::Relayout);
    }

    #[test]
    fn moving_and_closing_others() {
        let ws = Workspace {
            tabs: vec![tab("a"), tab("b"), tab("c")],
            ..Default::default()
        };
        assert_eq!(moved(&ws, "b", -1), Some(0));
        assert_eq!(moved(&ws, "b", 1), Some(2));
        assert_eq!(moved(&ws, "a", -1), None, "already first");
        assert_eq!(moved(&ws, "c", 1), None, "already last");
        assert_eq!(others(&ws, "b"), ["a", "c"]);
    }
}
