//! 侧栏的内容：从 `AppModel` 算出每一行（S1b 计划 3 Global Constraints）。

use berth_shell::nsh::SidebarRow;
use berth_ui_model::model::{AppModel, ConnState, PaneView, WindowId};

/// 命令名最多显示的字符数（超过截断加「…」）。
const NAME_MAX: usize = 24;

/// `<id 前 6 位> <命令名>`。
pub fn label(p: &PaneView) -> String {
    let short: String = p.id.chars().take(6).collect();
    let name: String = if p.name.chars().count() > NAME_MAX {
        p.name.chars().take(NAME_MAX).chain(['…']).collect()
    } else {
        p.name.clone()
    };
    format!("{short} {name}")
}

pub fn rows(model: &AppModel, window: WindowId) -> Vec<SidebarRow> {
    let selected = model.selected(window);
    model
        .panes()
        .iter()
        .map(|p| SidebarRow {
            id: p.id.clone(),
            label: label(p),
            status: if p.alive {
                "●".to_string()
            } else {
                format!("✕ {}", p.exit_code.unwrap_or(-1))
            },
            unread: model.is_unread(window, &p.id),
            selected: selected == Some(p.id.as_str()),
        })
        .collect()
}

pub fn footer(conn: ConnState) -> String {
    match conn {
        ConnState::Connected => "已连接",
        ConnState::Disconnected => "已断开，正在重连…",
        ConnState::Connecting => "正在连接…",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use berth_ui_model::model::{AppModel, ConnState, Event};
    use term_proto::msg::{PaneActivity, PaneState, Snapshot};

    fn pane(id: &str, argv0: &str, alive: bool, exit: Option<i32>, created: u64) -> PaneState {
        PaneState {
            id: id.into(),
            argv: vec![argv0.into()],
            alive,
            exit_code: exit,
            created_unix_ms: created,
            cols: 80,
            rows: 24,
            ..Default::default()
        }
    }

    #[test]
    fn sidebar_rows_follow_model_order() {
        let mut m = AppModel::new();
        m.handle(Event::Connected(Snapshot {
            instance: "i".into(),
            epoch: 1,
            panes: vec![
                pane("p2bbbbbbbb", "/bin/vim", false, Some(3), 2),
                pane("p1aaaaaaaa", "/bin/zsh", true, None, 1),
            ],
        }));
        m.handle(Event::WindowOpened {
            window: 1,
            cols: 80,
            rows: 24,
        });
        m.handle(Event::Activity(PaneActivity {
            pane: "p2bbbbbbbb".into(),
            out_seq: 4,
        }));
        let r = rows(&m, 1);
        assert_eq!(r.len(), 2);
        assert_eq!(
            (r[0].id.as_str(), r[0].label.as_str(), r[0].status.as_str()),
            ("p1aaaaaaaa", "p1aaaa zsh", "●")
        );
        assert!(r[0].selected && !r[0].unread);
        assert_eq!(
            (r[1].label.as_str(), r[1].status.as_str()),
            ("p2bbbb vim", "✕ 3")
        );
        assert!(!r[1].selected && r[1].unread);
    }

    #[test]
    fn sidebar_label_is_short() {
        let mut m = AppModel::new();
        m.handle(Event::Connected(Snapshot {
            instance: "i".into(),
            epoch: 1,
            panes: vec![pane(
                "p1aaaaaaaa",
                "/usr/local/bin/a-very-long-command-name-that-goes-on",
                true,
                None,
                1,
            )],
        }));
        let l = label(&m.panes()[0]);
        assert!(l.starts_with("p1aaaa a-very"), "{l}");
        assert!(l.ends_with('…'), "{l}");
        assert!(l.chars().count() <= 6 + 1 + 25, "{l}");
    }

    #[test]
    fn footer_reflects_connection() {
        assert_eq!(footer(ConnState::Connected), "已连接");
        assert_eq!(footer(ConnState::Disconnected), "已断开，正在重连…");
        assert_eq!(footer(ConnState::Connecting), "正在连接…");
    }
}
