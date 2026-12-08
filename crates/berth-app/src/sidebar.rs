//! 侧栏的内容：从 `AppModel` 算出每一行（S1b 计划 3 Global Constraints）。

use berth_shell::nsh::{Ring, SidebarRow};
use berth_ui_model::model::{AgentView, AppModel, ConnState, PaneView, WindowId};
use term_proto::msg::{AgentBlockedKind, AgentState, StatusSource};

/// 命令名最多显示的字符数（超过截断加「…」）。
const NAME_MAX: usize = 24;
/// 行尾消息最多显示的字符数。
const MSG_MAX: usize = 32;

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        s.chars().take(max).chain(['…']).collect()
    } else {
        s.to_string()
    }
}

fn ring(st: &AgentView) -> (Ring, &'static str) {
    match st.state {
        AgentState::None | AgentState::Idle => (Ring::Idle, "○"),
        AgentState::Working => (Ring::Working, "◐"),
        AgentState::Blocked => (Ring::Attention, "◉"),
        AgentState::Done => (Ring::Done, "●"),
        AgentState::Error => (Ring::Error, "✕"),
    }
}

fn state_text(st: &AgentView) -> &'static str {
    match (st.state, st.kind) {
        (AgentState::None | AgentState::Idle, _) => "空闲",
        (AgentState::Working, _) => "在跑",
        (AgentState::Blocked, Some(AgentBlockedKind::Permission)) => "等批准",
        (AgentState::Blocked, Some(AgentBlockedKind::Question)) => "等回答",
        (AgentState::Blocked, Some(AgentBlockedKind::Auth)) => "等登录",
        (AgentState::Blocked, _) => "等待",
        (AgentState::Done, _) => "完成",
        (AgentState::Error, _) => "出错",
    }
}

fn source_text(s: StatusSource) -> &'static str {
    match s {
        StatusSource::Hook => "hook",
        StatusSource::Osc7501 => "OSC 7501",
        StatusSource::Osc9 => "OSC 9",
        StatusSource::Unknown => "未知",
    }
}

/// 选中 pane 的 agent 状态与来源，如「claude-code：等批准（来源：hook）」。
pub fn status_line(model: &AppModel, window: WindowId) -> Option<String> {
    let id = model.selected(window)?;
    let p = model.panes().iter().find(|p| p.id == id)?;
    let st = p.status.as_ref()?;
    let who = if st.app.is_empty() { &p.name } else { &st.app };
    Some(format!(
        "{who}：{}（来源：{}）",
        state_text(st),
        source_text(st.source)
    ))
}

/// `<id 前 6 位> <命令名>`。
pub fn label(p: &PaneView) -> String {
    let short: String = p.id.chars().take(6).collect();
    let name = truncate(&p.name, NAME_MAX);
    format!("{short} {name}")
}

pub fn rows(model: &AppModel, window: WindowId) -> Vec<SidebarRow> {
    let selected = model.selected(window);
    model
        .panes()
        .iter()
        .map(|p| {
            let (ring, glyph) = p.status.as_ref().map_or((Ring::Plain, "●"), ring);
            SidebarRow {
                id: p.id.clone(),
                label: label(p),
                status: if p.alive {
                    glyph.to_string()
                } else {
                    format!("✕ {}", p.exit_code.unwrap_or(-1))
                },
                ring,
                msg: p
                    .status
                    .as_ref()
                    .map(|s| truncate(&s.msg, MSG_MAX))
                    .unwrap_or_default(),
                unread: model.is_unread(window, &p.id),
                selected: selected == Some(p.id.as_str()),
            }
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
    use berth_shell::nsh::Ring;
    use berth_ui_model::model::{AppModel, ConnState, Event};
    use term_proto::msg::{
        AgentBlockedKind, AgentState, PaneActivity, PaneState, PaneStatus, Snapshot, StatusSource,
    };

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
            attention: Vec::new(),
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
            attention: Vec::new(),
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

    fn agent(id: &str, created: u64, st: PaneStatus) -> PaneState {
        let mut p = pane(id, "/usr/local/bin/claude", true, None, created);
        p.status = Some(st);
        p
    }

    fn st(state: AgentState, kind: AgentBlockedKind, msg: &str) -> PaneStatus {
        PaneStatus {
            state: state as i32,
            kind: kind as i32,
            msg: msg.into(),
            app: "claude-code".into(),
            source: StatusSource::Hook as i32,
            ..Default::default()
        }
    }

    fn model(panes: Vec<PaneState>) -> AppModel {
        let mut m = AppModel::new();
        m.handle(Event::Connected(Snapshot {
            attention: Vec::new(),
            instance: "i".into(),
            epoch: 1,
            panes,
        }));
        m.handle(Event::WindowOpened {
            window: 1,
            cols: 80,
            rows: 24,
        });
        m
    }

    #[test]
    fn ring_follows_agent_state() {
        use AgentBlockedKind::{Permission, Unspecified};
        let cases = [
            (st(AgentState::Working, Unspecified, ""), Ring::Working, "◐"),
            (
                st(AgentState::Blocked, Permission, ""),
                Ring::Attention,
                "◉",
            ),
            (st(AgentState::Done, Unspecified, ""), Ring::Done, "●"),
            (st(AgentState::Error, Unspecified, ""), Ring::Error, "✕"),
            (st(AgentState::Idle, Unspecified, ""), Ring::Idle, "○"),
        ];
        for (s, ring, glyph) in cases {
            let m = model(vec![agent("p1aaaaaaaa", 1, s.clone())]);
            let r = &rows(&m, 1)[0];
            assert_eq!((r.ring, r.status.as_str()), (ring, glyph), "{s:?}");
        }
        let m = model(vec![pane("p1aaaaaaaa", "/bin/zsh", true, None, 1)]);
        let r = &rows(&m, 1)[0];
        assert_eq!((r.ring, r.status.as_str()), (Ring::Plain, "●"));
    }

    #[test]
    fn exited_agent_pane_shows_exit_code() {
        let mut p = agent(
            "p1aaaaaaaa",
            1,
            st(AgentState::Done, AgentBlockedKind::Unspecified, ""),
        );
        p.alive = false;
        p.exit_code = Some(3);
        let m = model(vec![p]);
        assert_eq!(rows(&m, 1)[0].status, "✕ 3");
    }

    #[test]
    fn row_msg_is_truncated() {
        let long = "x".repeat(40);
        let m = model(vec![
            agent(
                "p1aaaaaaaa",
                1,
                st(AgentState::Working, AgentBlockedKind::Unspecified, &long),
            ),
            agent(
                "p2bbbbbbbb",
                2,
                st(AgentState::Working, AgentBlockedKind::Unspecified, ""),
            ),
        ]);
        let r = rows(&m, 1);
        assert_eq!(r[0].msg, format!("{}…", "x".repeat(32)));
        assert_eq!(r[1].msg, "");
    }

    #[test]
    fn status_line_names_source() {
        let mut nameless = st(AgentState::Error, AgentBlockedKind::Unspecified, "");
        nameless.app = String::new();
        nameless.source = StatusSource::Osc7501 as i32;
        let m = model(vec![
            agent(
                "p1aaaaaaaa",
                1,
                st(AgentState::Blocked, AgentBlockedKind::Permission, ""),
            ),
            agent("p2bbbbbbbb", 2, nameless),
            pane("p3cccccccc", "/bin/zsh", true, None, 3),
        ]);
        assert_eq!(
            status_line(&m, 1).as_deref(),
            Some("claude-code：等批准（来源：hook）")
        );
        let mut m = m;
        m.handle(Event::Select {
            window: 1,
            pane: "p2bbbbbbbb".into(),
        });
        assert_eq!(
            status_line(&m, 1).as_deref(),
            Some("claude：出错（来源：OSC 7501）")
        );
        m.handle(Event::Select {
            window: 1,
            pane: "p3cccccccc".into(),
        });
        assert_eq!(status_line(&m, 1), None);
    }

    #[test]
    fn footer_reflects_connection() {
        assert_eq!(footer(ConnState::Connected), "已连接");
        assert_eq!(footer(ConnState::Disconnected), "已断开，正在重连…");
        assert_eq!(footer(ConnState::Connecting), "正在连接…");
    }
}
