use berth_ui_model::model::{AppModel, ConnState, Effect, Event};
use term_proto::msg::{
    PaneActivity, PaneState, RemovePane, Snapshot, StateOp, StatePatch, state_op,
};

fn pane(id: &str, out_seq: u64, created: u64) -> PaneState {
    PaneState {
        id: id.into(),
        argv: vec!["/bin/zsh".into(), "-l".into()],
        cols: 80,
        rows: 24,
        alive: true,
        created_unix_ms: created,
        out_seq,
        ..Default::default()
    }
}

fn snap_in(instance: &str, panes: &[(&str, u64)]) -> Snapshot {
    Snapshot {
        instance: instance.into(),
        epoch: 1,
        panes: panes
            .iter()
            .enumerate()
            .map(|(i, (id, seq))| pane(id, *seq, 1000 + i as u64))
            .collect(),
    }
}

fn snap(panes: &[(&str, u64)]) -> Snapshot {
    snap_in("inst-a", panes)
}

fn upsert(id: &str) -> StatePatch {
    StatePatch {
        epoch: 2,
        ops: vec![StateOp {
            op: Some(state_op::Op::UpsertPane(pane(id, 0, 9000))),
        }],
    }
}

fn remove(id: &str) -> StatePatch {
    StatePatch {
        epoch: 3,
        ops: vec![StateOp {
            op: Some(state_op::Op::RemovePane(RemovePane { id: id.into() })),
        }],
    }
}

fn connected(ids: &[&str]) -> AppModel {
    let mut m = AppModel::new();
    let panes: Vec<(&str, u64)> = ids.iter().map(|id| (*id, 0)).collect();
    m.handle(Event::Connected(snap(&panes)));
    m
}

fn ids(m: &AppModel) -> Vec<String> {
    m.panes().iter().map(|p| p.id.clone()).collect()
}

fn activity(pane: &str, out_seq: u64) -> Event {
    Event::Activity(PaneActivity {
        pane: pane.into(),
        out_seq,
    })
}

fn open(m: &mut AppModel, window: u64) -> Vec<Effect> {
    m.handle(Event::WindowOpened {
        window,
        cols: 80,
        rows: 24,
    })
}

#[test]
fn snapshot_and_patches_build_the_pane_list() {
    let mut m = AppModel::new();
    assert_eq!(m.conn(), ConnState::Connecting);
    m.handle(Event::Connected(snap(&[("p1", 0), ("p2", 0)])));
    assert_eq!(m.conn(), ConnState::Connected);
    assert_eq!(ids(&m), ["p1", "p2"]);
    assert_eq!(m.panes()[0].name, "zsh");
    assert_eq!(m.resume(), Some(("inst-a".to_string(), 1)));
    let fx = m.handle(Event::Patch(remove("p1")));
    assert_eq!(ids(&m), ["p2"]);
    assert!(fx.contains(&Effect::RedrawSidebar));
    assert_eq!(m.resume(), Some(("inst-a".to_string(), 3)));
}

#[test]
fn opening_a_window_selects_the_first_pane() {
    let mut m = connected(&["p1", "p2"]);
    open(&mut m, 1);
    assert_eq!(m.selected(1), Some("p1"));
}

#[test]
fn empty_window_selects_the_first_pane_that_appears() {
    let mut m = connected(&[]);
    open(&mut m, 1);
    assert_eq!(m.selected(1), None);
    m.handle(Event::Patch(upsert("p9")));
    assert_eq!(m.selected(1), Some("p9"));
}

#[test]
fn activity_on_a_hidden_pane_is_unread_until_selected() {
    let mut m = connected(&["p1", "p2"]);
    open(&mut m, 1); // 显示 p1
    assert!(!m.is_unread(1, "p2"));
    m.handle(activity("p2", 3));
    assert!(m.is_unread(1, "p2"));
    m.handle(activity("p1", 5));
    assert!(!m.is_unread(1, "p1")); // 正在显示
    m.handle(Event::Select {
        window: 1,
        pane: "p2".into(),
    });
    assert!(!m.is_unread(1, "p2"));
    // 切走之后 p1 在显示期间的输出已看过
    assert!(!m.is_unread(1, "p1"));
}

#[test]
fn unread_is_per_window_and_survives_reconnect() {
    let mut m = connected(&["p1", "p2"]);
    open(&mut m, 1); // p1
    open(&mut m, 2);
    m.handle(Event::Select {
        window: 2,
        pane: "p2".into(),
    });
    m.handle(activity("p2", 4));
    assert!(m.is_unread(1, "p2"));
    assert!(!m.is_unread(2, "p2"));
    m.handle(Event::Disconnected);
    assert_eq!(m.conn(), ConnState::Disconnected);
    // 同一个 daemon 实例：断开期间 p1 有了新输出
    m.handle(Event::Connected(snap(&[("p1", 6), ("p2", 4)])));
    assert!(m.is_unread(2, "p1"));
    assert!(!m.is_unread(1, "p1"));
}

#[test]
fn a_new_daemon_instance_does_not_mark_everything_unread() {
    let mut m = connected(&["p1", "p2"]);
    open(&mut m, 1);
    m.handle(activity("p2", 50));
    m.handle(Event::Select {
        window: 1,
        pane: "p2".into(),
    });
    m.handle(Event::Disconnected);
    // daemon 重启：计数从头开始，不能拿旧的已看值比较
    m.handle(Event::Connected(snap_in("inst-b", &[("p1", 2), ("p2", 3)])));
    assert!(!m.is_unread(1, "p1"));
    m.handle(activity("p1", 3));
    assert!(m.is_unread(1, "p1"));
}

#[test]
fn stale_out_seq_from_patch_does_not_lower_it() {
    let mut m = connected(&["p1", "p2"]);
    open(&mut m, 1); // p1
    m.handle(activity("p2", 7));
    m.handle(Event::Patch(StatePatch {
        epoch: 5,
        ops: vec![StateOp {
            op: Some(state_op::Op::UpsertPane(pane("p2", 0, 1001))),
        }],
    }));
    assert_eq!(m.panes()[1].out_seq, 7);
    assert!(m.is_unread(1, "p2"));
}
