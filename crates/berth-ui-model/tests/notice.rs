//! S2b 计划 3 Task 2：系统通知的弹出、撤回与点击。
use berth_ui_model::model::{AppModel, Effect, Event};
use term_proto::frame_msg::Frame;
use term_proto::msg::command_envelope::Command;
use term_proto::msg::{
    AttentionItem, NotifyEvent, PaneState, RemoveAttention, Snapshot, StateOp, StatePatch, state_op,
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

/// p1、p2；窗口 1 选中 p1、有焦点。
fn setup(items: Vec<AttentionItem>) -> AppModel {
    let mut m = AppModel::new();
    m.handle(Event::Connected(Snapshot {
        instance: "i".into(),
        epoch: 1,
        panes: vec![pane("p1", 1), pane("p2", 2)],
        attention: items,
        ..Default::default()
    }));
    m.handle(Event::WindowOpened {
        window: 1,
        cols: 80,
        rows: 24,
    });
    m
}

fn patch(epoch: u64, ops: Vec<state_op::Op>) -> Event {
    Event::Patch(StatePatch {
        epoch,
        ops: ops.into_iter().map(|op| StateOp { op: Some(op) }).collect(),
    })
}

fn notify(item_id: u64, pane: &str, background_only: bool) -> state_op::Op {
    state_op::Op::Notify(NotifyEvent {
        item_id,
        pane: pane.into(),
        title: "t".into(),
        body: "b".into(),
        background_only,
        unix_ms: 7,
    })
}

fn notices(fx: &[Effect]) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Notice { id, .. } => Some(id.clone()),
            _ => None,
        })
        .collect()
}

fn unnotices(fx: &[Effect]) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Unnotice(id) => Some(id.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn background_notice_only_when_unfocused() {
    let mut m = setup(vec![item(5, "p2", false), item(6, "p2", false)]);
    assert!(notices(&m.handle(patch(2, vec![notify(5, "p2", true)]))).is_empty());
    m.handle(Event::WindowBlurred(1));
    assert_eq!(
        notices(&m.handle(patch(3, vec![notify(6, "p2", true)]))),
        ["item-6"]
    );
}

#[test]
fn no_notice_for_visible_pane() {
    let mut m = setup(vec![item(5, "p1", false), item(6, "p2", false)]);
    assert!(notices(&m.handle(patch(2, vec![notify(5, "p1", false)]))).is_empty());
    let fx = m.handle(patch(3, vec![notify(6, "p2", false)]));
    assert_eq!(notices(&fx), ["item-6"]);
    let Some(Effect::Notice {
        title,
        body,
        unix_ms,
        ..
    }) = fx.iter().find(|e| matches!(e, Effect::Notice { .. }))
    else {
        unreachable!()
    };
    assert_eq!((title.as_str(), body.as_str(), *unix_ms), ("t", "b", 7));
}

#[test]
fn read_item_withdraws_notice() {
    let mut m = setup(vec![item(6, "p2", false), item(7, "p2", false)]);
    m.handle(patch(
        2,
        vec![notify(6, "p2", false), notify(7, "p2", false)],
    ));
    let fx = m.handle(patch(
        3,
        vec![state_op::Op::UpsertAttention(item(6, "p2", true))],
    ));
    assert_eq!(unnotices(&fx), ["item-6"]);
    let fx = m.handle(patch(
        4,
        vec![state_op::Op::RemoveAttention(RemoveAttention { id: 7 })],
    ));
    assert_eq!(unnotices(&fx), ["item-7"]);
    // 没弹过的不撤
    assert!(
        unnotices(&m.handle(patch(
            5,
            vec![state_op::Op::UpsertAttention(item(6, "p2", true))]
        )))
        .is_empty()
    );
}

#[test]
fn replayed_notice_for_read_item_is_dropped() {
    let mut m = setup(vec![item(6, "p2", true)]);
    assert!(
        notices(&m.handle(patch(
            2,
            vec![notify(6, "p2", false), notify(99, "p2", false)]
        )))
        .is_empty()
    );
}

#[test]
fn press_selects_pane_and_raises() {
    let mut m = setup(vec![item(6, "p2", false)]);
    m.handle(Event::WindowBlurred(1));
    let fx = m.handle(Event::NoticePressed("item-6".into()));
    assert_eq!(m.selected(1), Some("p2"));
    assert!(
        fx.iter().any(|e| matches!(e, Effect::RaiseWindow(1))),
        "{fx:?}"
    );
    assert!(fx.iter().any(|e| matches!(e, Effect::Send(Frame::Command(c)) if matches!(&c.command, Some(Command::MarkRead(r)) if r.ids == [6]))));
}

#[test]
fn press_for_missing_pane_is_ignored() {
    let mut m = setup(vec![item(6, "gone", false)]);
    let fx = m.handle(Event::NoticePressed("item-6".into()));
    assert_eq!(m.selected(1), Some("p1"));
    assert!(!fx.iter().any(|e| matches!(e, Effect::RaiseWindow(_))));
    assert!(fx.iter().any(|e| matches!(e, Effect::Send(Frame::Command(c)) if matches!(&c.command, Some(Command::MarkRead(_))))));
    // 不认识的 id
    assert!(m.handle(Event::NoticePressed("nonsense".into())).is_empty());
}

fn reconnect(m: &mut AppModel, instance: &str, items: Vec<AttentionItem>) -> Vec<Effect> {
    m.handle(Event::Disconnected);
    m.handle(Event::Connected(Snapshot {
        instance: instance.into(),
        epoch: 9,
        panes: vec![pane("p1", 1), pane("p2", 2)],
        attention: items,
        ..Default::default()
    }))
}

#[test]
fn reconnect_withdraws_notices_read_meanwhile() {
    // 审查 I1：断线期间条目被读掉 / 没了，重连后撤掉弹过的通知。
    let mut m = setup(vec![
        item(6, "p2", false),
        item(7, "p2", false),
        item(8, "p2", false),
    ]);
    m.handle(patch(
        2,
        vec![
            notify(6, "p2", false),
            notify(7, "p2", false),
            notify(8, "p2", false),
        ],
    ));
    let fx = reconnect(&mut m, "i", vec![item(6, "p2", true), item(8, "p2", false)]);
    assert_eq!(unnotices(&fx), ["item-6", "item-7"]);
    assert!(notices(&fx).is_empty(), "item 8 is already showing");
}

#[test]
fn new_daemon_instance_withdraws_all_notices() {
    // daemon 重启后条目 id 从头编：旧通知全部撤掉，不和新条目对错号。
    let mut m = setup(vec![item(6, "p2", false)]);
    m.handle(patch(2, vec![notify(6, "p2", false)]));
    let fx = reconnect(&mut m, "j", vec![item(6, "p1", true)]);
    assert_eq!(unnotices(&fx), ["item-6"]);
}

#[test]
fn reconnect_notifies_items_missed_meanwhile() {
    // 审查 I2：重连追平时 Notify 补丁被折进快照，错过的条目由快照补弹。
    use term_proto::msg::{AttentionKind, AttentionOrigin};
    let mut m = setup(vec![]);
    let mut blocked = item(9, "p2", false);
    blocked.kind = AttentionKind::Blocked as i32;
    blocked.title = "claude-code：等批准".into();
    blocked.origin = AttentionOrigin::TerminalOutput as i32;
    blocked.created_unix_ms = 1234;
    let mut plain = item(10, "p2", false);
    plain.kind = AttentionKind::Notification as i32;
    let mut done = item(11, "p2", false);
    done.kind = AttentionKind::TurnDone as i32;
    let fx = reconnect(&mut m, "i", vec![blocked, plain, done]);
    // 窗口有焦点：等批准的弹；完成的（只在后台弹）与普通通知不弹
    assert_eq!(notices(&fx), ["item-9"]);
    let Some(Effect::Notice { title, unix_ms, .. }) =
        fx.iter().find(|e| matches!(e, Effect::Notice { .. }))
    else {
        unreachable!()
    };
    assert_eq!(
        (title.as_str(), *unix_ms),
        ("终端输出：claude-code：等批准", 1234)
    );
    // 再来一次同样的快照或回放：不重复弹
    assert!(notices(&m.handle(patch(10, vec![notify(9, "p2", false)]))).is_empty());
}
