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

/// 终端标签的分屏；改动 / 文件标签没有。
pub fn layout_of(tab: &Tab) -> Option<WindowLayout> {
    match &tab.kind {
        Some(Kind::Terminal(l)) => Some(l.clone()),
        _ => None,
    }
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
}
