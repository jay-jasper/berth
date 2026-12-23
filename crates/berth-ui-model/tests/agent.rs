//! S2a 计划 3 Task 1：agent 状态、按 turn 的未读与 MarkSeen。
use berth_ui_model::model::{AppModel, Effect, Event};
use term_proto::frame_msg::Frame;
use term_proto::msg::command_envelope::Command;
use term_proto::msg::{
    AgentState, PaneActivity, PaneState, PaneStatus, Snapshot, StateOp, StatePatch, state_op,
};

fn status(turn: u64, seen: u64, state: AgentState) -> PaneStatus {
    PaneStatus {
        state: state as i32,
        turn,
        seen_turn: seen,
        app: "claude-code".into(),
        ..Default::default()
    }
}

fn pane(id: &str, st: Option<PaneStatus>, created: u64) -> PaneState {
    PaneState {
        id: id.into(),
        argv: vec!["/bin/zsh".into()],
        cols: 80,
        rows: 24,
        alive: true,
        created_unix_ms: created,
        status: st,
        ..Default::default()
    }
}

/// p1（普通）、p2（agent，turn 1 / seen 1）。
fn base() -> Vec<PaneState> {
    vec![
        pane("p1", None, 1),
        pane("p2", Some(status(1, 1, AgentState::Idle)), 2),
    ]
}

fn snapshot(panes: Vec<PaneState>) -> Event {
    Event::Connected(Snapshot {
        windows: Default::default(),
        workspaces: Default::default(),
        layouts: Vec::new(),
        repos: Vec::new(),
        worktrees: Vec::new(),
        feed: Vec::new(),
        attention: Vec::new(),
        instance: "i".into(),
        epoch: 1,
        panes,
    })
}

fn upsert(p: PaneState, epoch: u64) -> Event {
    Event::Patch(StatePatch {
        epoch,
        ops: vec![StateOp {
            op: Some(state_op::Op::UpsertPane(p)),
        }],
    })
}

fn open(m: &mut AppModel, w: u64) {
    m.handle(Event::WindowOpened {
        window: w,
        cols: 80,
        rows: 24,
    });
}

fn marks(fx: &[Effect]) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Send(Frame::Command(c)) => match &c.command {
                Some(Command::MarkSeen(m)) if !m.unseen => Some(m.pane.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn select(m: &mut AppModel, w: u64, p: &str) -> Vec<Effect> {
    m.handle(Event::Select {
        window: w,
        pane: p.into(),
    })
}

/// 连上、开窗口 1 并给它焦点（选中 p1）。
fn setup(panes: Vec<PaneState>) -> AppModel {
    let mut m = AppModel::new();
    m.handle(snapshot(panes));
    open(&mut m, 1);
    m.handle(Event::WindowFocused(1));
    m
}

#[test]
fn agent_pane_unread_follows_turn() {
    let mut m = setup(vec![
        pane("p1", None, 1),
        pane("p2", Some(status(2, 1, AgentState::Done)), 2),
        pane("p3", Some(status(1, 1, AgentState::Working)), 3),
    ]);
    assert!(m.is_unread(1, "p2"));
    m.handle(Event::Activity(PaneActivity {
        pane: "p3".into(),
        out_seq: 9,
    }));
    assert!(!m.is_unread(1, "p3"), "agent pane ignores output count");
    assert!(m.panes()[1].status.is_some());
    assert!(m.panes()[0].status.is_none());
}

#[test]
fn selecting_agent_pane_in_focused_window_marks_seen() {
    let mut m = setup(vec![
        pane("p1", None, 1),
        pane("p2", Some(status(2, 1, AgentState::Done)), 2),
    ]);
    assert_eq!(marks(&select(&mut m, 1, "p2")), ["p2"]);
    assert!(!m.is_unread(1, "p2"));
    select(&mut m, 1, "p1");
    assert!(marks(&select(&mut m, 1, "p2")).is_empty());
}

#[test]
fn turn_ending_while_watching_marks_seen() {
    let mut m = setup(base());
    select(&mut m, 1, "p2");
    let fx = m.handle(upsert(
        pane("p2", Some(status(2, 1, AgentState::Done)), 2),
        2,
    ));
    assert_eq!(marks(&fx), ["p2"]);
}

#[test]
fn blurred_window_does_not_mark_seen() {
    let mut m = setup(base());
    select(&mut m, 1, "p2");
    m.handle(Event::WindowBlurred(1));
    let fx = m.handle(upsert(
        pane("p2", Some(status(2, 1, AgentState::Done)), 2),
        2,
    ));
    assert!(marks(&fx).is_empty());
    assert!(m.is_unread(1, "p2"), "user is elsewhere: stays unread");
    assert_eq!(marks(&m.handle(Event::WindowFocused(1))), ["p2"]);
}

#[test]
fn input_marks_seen() {
    let mut m = setup(base());
    select(&mut m, 1, "p2");
    m.handle(Event::WindowBlurred(1));
    m.handle(upsert(
        pane("p2", Some(status(2, 1, AgentState::Done)), 2),
        2,
    ));
    let fx = m.handle(Event::Text {
        window: 1,
        text: "y".into(),
    });
    assert_eq!(marks(&fx), ["p2"]);
}

#[test]
fn only_focused_window_marks_seen() {
    let mut m = setup(base());
    open(&mut m, 2);
    select(&mut m, 1, "p2");
    select(&mut m, 2, "p2");
    m.handle(Event::WindowFocused(1));
    let fx = m.handle(upsert(
        pane("p2", Some(status(2, 1, AgentState::Done)), 2),
        2,
    ));
    assert_eq!(marks(&fx), ["p2"]);
}

#[test]
fn reconnect_marks_selected_seen() {
    let mut m = setup(base());
    select(&mut m, 1, "p2");
    m.handle(Event::Disconnected);
    let fx = m.handle(snapshot(vec![
        pane("p1", None, 1),
        pane("p2", Some(status(3, 1, AgentState::Done)), 2),
    ]));
    assert_eq!(marks(&fx), ["p2"]);
}

#[test]
fn status_cleared_does_not_flash_output_unread() {
    let mut m = setup(base());
    m.handle(Event::Activity(PaneActivity {
        pane: "p2".into(),
        out_seq: 7,
    }));
    let mut plain = pane("p2", None, 2);
    plain.out_seq = 7;
    m.handle(upsert(plain, 2));
    assert!(m.panes()[1].status.is_none());
    assert!(!m.is_unread(1, "p2"));
}

#[test]
fn mark_seen_sent_once_per_turn() {
    let mut m = setup(base());
    select(&mut m, 1, "p2");
    let mut total = 0;
    for (i, msg) in ["a", "b", "c"].iter().enumerate() {
        let mut st = status(2, 1, AgentState::Done);
        st.msg = (*msg).into();
        total += marks(&m.handle(upsert(pane("p2", Some(st), 2), 2 + i as u64))).len();
    }
    assert_eq!(total, 1);
}

#[test]
fn select_marks_seen_even_when_blurred() {
    // 点侧栏会让画布失焦：点选本身就是在看（审查 I1）。
    let mut m = setup(vec![
        pane("p1", None, 1),
        pane("p2", Some(status(2, 1, AgentState::Done)), 2),
    ]);
    m.handle(Event::WindowBlurred(1));
    assert_eq!(marks(&select(&mut m, 1, "p2")), ["p2"]);
}

#[test]
fn auto_selected_pane_in_new_window_marks_seen() {
    // 新窗口自动选中第一个 pane（审查 I3）。
    let mut m = AppModel::new();
    m.handle(snapshot(vec![pane(
        "p2",
        Some(status(2, 1, AgentState::Done)),
        1,
    )]));
    let fx = m.handle(Event::WindowOpened {
        window: 1,
        cols: 80,
        rows: 24,
    });
    assert_eq!(marks(&fx), ["p2"]);
}

#[test]
fn activity_after_status_cleared_does_not_flash() {
    // daemon 先发状态清掉的补丁、再发输出计数（审查 I4）。
    let mut m = setup(base());
    open(&mut m, 2);
    select(&mut m, 2, "p1");
    m.handle(upsert(pane("p2", None, 2), 2));
    m.handle(Event::Activity(PaneActivity {
        pane: "p2".into(),
        out_seq: 5,
    }));
    assert!(!m.is_unread(1, "p2"));
    assert!(!m.is_unread(2, "p2"));
    // 之后的输出照常算未读
    m.handle(Event::Activity(PaneActivity {
        pane: "p2".into(),
        out_seq: 6,
    }));
    assert!(m.is_unread(2, "p2"));
}

#[test]
fn cli_unread_is_cleared_by_looking_again() {
    // `berth inbox unread` 把 seen_turn 退回之后，再看一次要能标回已读（审查 I5）。
    let mut m = setup(vec![
        pane("p1", None, 1),
        pane("p2", Some(status(2, 1, AgentState::Done)), 2),
    ]);
    assert_eq!(marks(&select(&mut m, 1, "p2")), ["p2"]);
    m.handle(upsert(
        pane("p2", Some(status(2, 2, AgentState::Done)), 2),
        2,
    ));
    let fx = m.handle(upsert(
        pane("p2", Some(status(2, 1, AgentState::Done)), 2),
        3,
    ));
    assert!(
        marks(&fx).is_empty(),
        "an explicit unread is not undone by a patch"
    );
    select(&mut m, 1, "p1");
    assert!(m.is_unread(1, "p2"));
    assert_eq!(marks(&select(&mut m, 1, "p2")), ["p2"]);
}
