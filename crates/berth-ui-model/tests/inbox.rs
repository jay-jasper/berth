//! S2b 计划 1 Task 5：收件箱镜像与「点一条」。
use berth_ui_model::model::{AppModel, Effect, Event};
use term_proto::frame_msg::Frame;
use term_proto::msg::command_envelope::Command;
use term_proto::msg::{
    AttentionItem, PaneState, RemoveAttention, Snapshot, StateOp, StatePatch, state_op,
};

fn pane(id: &str, created: u64) -> PaneState {
    PaneState {
        id: id.into(),
        argv: vec!["/bin/zsh".into()],
        cols: 80,
        rows: 24,
        alive: true,
        created_unix_ms: created,
        ..Default::default()
    }
}

fn item(id: u64, pane: &str, read: bool) -> AttentionItem {
    AttentionItem {
        id,
        pane: pane.into(),
        read,
        ..Default::default()
    }
}

fn setup(attention: Vec<AttentionItem>) -> AppModel {
    let mut m = AppModel::new();
    m.handle(Event::Connected(Snapshot {
        windows: Default::default(),
        workspaces: Default::default(),
        layouts: Vec::new(),
        repos: Vec::new(),
        worktrees: Vec::new(),
        feed: Vec::new(),
        instance: "i".into(),
        epoch: 1,
        panes: vec![pane("p1", 1), pane("p2", 2)],
        attention,
    }));
    m.handle(Event::WindowOpened {
        window: 1,
        cols: 80,
        rows: 24,
    });
    m
}

fn mark_reads(fx: &[Effect]) -> Vec<(Vec<u64>, bool)> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Send(Frame::Command(c)) => match &c.command {
                Some(Command::MarkRead(m)) => Some((m.ids.clone(), m.unread)),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[test]
fn inbox_follows_snapshot_and_patches() {
    let mut m = setup(vec![item(1, "p1", true), item(2, "p2", false)]);
    m.handle(Event::Patch(StatePatch {
        epoch: 2,
        ops: vec![
            StateOp {
                op: Some(state_op::Op::UpsertAttention(item(3, "p1", false))),
            },
            StateOp {
                op: Some(state_op::Op::RemoveAttention(RemoveAttention { id: 1 })),
            },
        ],
    }));
    let ids: Vec<u64> = m.inbox().iter().map(|i| i.id).collect();
    assert_eq!(ids, [3, 2]);
    assert_eq!(m.inbox_unread(), 2);
}

#[test]
fn open_item_selects_pane_and_marks_read() {
    let mut m = setup(vec![item(5, "p2", false)]);
    let fx = m.handle(Event::OpenInboxItem { window: 1, id: 5 });
    assert_eq!(m.selected(1), Some("p2"));
    assert_eq!(mark_reads(&fx), [(vec![5], false)]);
}

#[test]
fn open_item_of_missing_pane_only_marks_read() {
    let mut m = setup(vec![item(5, "gone", false)]);
    let fx = m.handle(Event::OpenInboxItem { window: 1, id: 5 });
    assert_eq!(m.selected(1), Some("p1"));
    assert_eq!(mark_reads(&fx), [(vec![5], false)]);
}

#[test]
fn open_read_item_sends_nothing() {
    let mut m = setup(vec![item(5, "p2", true)]);
    let fx = m.handle(Event::OpenInboxItem { window: 1, id: 5 });
    assert!(mark_reads(&fx).is_empty());
    assert_eq!(m.selected(1), Some("p2"));
}

fn mark_seens(fx: &[Effect]) -> Vec<String> {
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

fn add(m: &mut AppModel, epoch: u64, it: AttentionItem) -> Vec<Effect> {
    m.handle(Event::Patch(StatePatch {
        epoch,
        ops: vec![StateOp {
            op: Some(state_op::Op::UpsertAttention(it)),
        }],
    }))
}

#[test]
fn watching_a_plain_pane_marks_its_items_read() {
    // 审查 I4：普通 shell pane 的通知在用户看着它时也算看过。
    let mut m = setup(vec![]);
    m.handle(Event::WindowFocused(1));
    assert_eq!(mark_seens(&add(&mut m, 2, item(1, "p1", false))), ["p1"]);
    // 同一条不重发；别的 pane 的不发
    assert!(mark_seens(&add(&mut m, 3, item(2, "p2", false))).is_empty());
    assert!(mark_seens(&m.handle(Event::WindowFocused(1))).is_empty());
    // 新的一条再发
    assert_eq!(mark_seens(&add(&mut m, 4, item(3, "p1", false))), ["p1"]);
    // 失焦时不发；选中 p2 时发
    m.handle(Event::WindowBlurred(1));
    assert!(mark_seens(&add(&mut m, 5, item(4, "p1", false))).is_empty());
    assert_eq!(
        mark_seens(&m.handle(Event::Select {
            window: 1,
            pane: "p2".into()
        })),
        ["p2"]
    );
}
