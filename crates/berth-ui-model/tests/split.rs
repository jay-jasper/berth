//! 分屏：一个系统窗口里的几栏（分屏规格 3.1、3.2、3.5）。
use berth_ui_model::model::{AppModel, Effect, Event};
use term_proto::msg::{
    AttentionItem, PaneActivity, PaneState, RemovePane, Snapshot, StateOp, StatePatch,
    command_envelope::Command, state_op,
};

type Fx = Vec<Effect>;

fn pane(id: &str) -> PaneState {
    PaneState {
        id: id.into(),
        argv: vec!["zsh".into()],
        cols: 80,
        rows: 24,
        alive: true,
        created_unix_ms: 1,
        ..Default::default()
    }
}

fn snap(ids: &[&str]) -> Snapshot {
    Snapshot {
        instance: "i".into(),
        panes: ids.iter().map(|id| pane(id)).collect(),
        ..Default::default()
    }
}

fn patch(op: state_op::Op) -> Event {
    Event::Patch(StatePatch {
        epoch: 9,
        ops: vec![StateOp { op: Some(op) }],
    })
}

fn removed(id: &str) -> Event {
    patch(state_op::Op::RemovePane(RemovePane { id: id.into() }))
}

fn replacement(id: &str, old: &str) -> PaneState {
    PaneState {
        replaces: old.into(),
        ..pane(id)
    }
}

fn gone(fx: &Fx) -> Vec<u64> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::ViewGone(w) => Some(*w),
            _ => None,
        })
        .collect()
}

fn split(m: &mut AppModel, window: u64, from: u64, show: Option<&str>) -> Fx {
    m.handle(Event::Split {
        window,
        from,
        show: show.map(str::to_string),
        argv: vec!["zsh".into()],
        cwd: "/".into(),
        tab: String::new(),
    })
}

/// 窗口 1 显示 p1，旁边一栏 100 显示 p2。
fn two() -> AppModel {
    let mut m = AppModel::new();
    m.handle(Event::Connected(snap(&["p1", "p2", "p3"])));
    m.handle(Event::WindowOpened {
        window: 1,
        cols: 80,
        rows: 24,
    });
    split(&mut m, 100, 1, Some("p2"));
    m
}

fn frames(fx: &Fx) -> Vec<&term_proto::frame_msg::Frame> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Send(f) => Some(f),
            _ => None,
        })
        .collect()
}

fn new_pane_cmd(fx: &Fx) -> Option<(u64, String)> {
    frames(fx).into_iter().find_map(|f| match f {
        term_proto::frame_msg::Frame::Command(c) => match &c.command {
            Some(Command::NewPane(n)) => Some((c.cmd_id, n.near.clone())),
            _ => None,
        },
        _ => None,
    })
}

#[test]
fn a_new_column_waits_for_its_own_shell() {
    let mut m = two();
    let fx = split(&mut m, 101, 1, None);
    let (cmd_id, near) = new_pane_cmd(&fx).expect("opens a shell");
    assert_eq!(near, "p1");
    // 出现之前空着，不拿别的 pane 充数。
    m.handle(patch(state_op::Op::UpsertPane(pane("p1"))));
    assert_eq!(m.selected(101), None);
    m.handle(Event::CommandAck {
        cmd_id,
        pane: "new".into(),
        undo_secs: 0,
    });
    m.handle(patch(state_op::Op::UpsertPane(pane("new"))));
    assert_eq!(m.selected(101), Some("new"));
    assert_eq!((m.selected(1), m.selected(100)), (Some("p1"), Some("p2")));
}

#[test]
fn a_column_whose_shell_never_starts_goes_away() {
    let mut m = two();
    let (cmd_id, _) = new_pane_cmd(&split(&mut m, 101, 1, None)).unwrap();
    let fx = m.handle(Event::CommandRejected {
        cmd_id,
        message: "no".into(),
    });
    assert!(fx.contains(&Effect::ViewGone(101)), "{fx:?}");
    // 没连上时也一样。
    m.handle(Event::Disconnected);
    let fx = split(&mut m, 102, 1, None);
    assert!(fx.contains(&Effect::ViewGone(102)));
    // 在等的时候断线：重连之后不会再来了。
    let mut m = two();
    split(&mut m, 101, 1, None);
    m.handle(Event::Disconnected);
    let fx = m.handle(Event::Connected(snap(&["p1", "p2", "p3"])));
    assert!(fx.contains(&Effect::ViewGone(101)), "{fx:?}");
}

#[test]
fn closing_a_pane_folds_its_column_but_never_the_last_one() {
    let mut m = two();
    let fx = m.handle(removed("p2"));
    assert!(fx.contains(&Effect::ViewGone(100)), "{fx:?}");
    assert!(!fx.contains(&Effect::ViewGone(1)));
    m.handle(Event::WindowClosed(100));
    // 只剩一栏：照旧换成下一个 pane。
    let fx = m.handle(removed("p1"));
    assert!(!fx.iter().any(|e| matches!(e, Effect::ViewGone(_))));
    assert_eq!(m.selected(1), Some("p3"));

    // 两栏的 pane 同时没了：留一栏。
    let mut m = two();
    m.handle(Event::Disconnected);
    let fx = m.handle(Event::Connected(snap(&["p3"])));
    let gone = fx.iter().filter(|e| matches!(e, Effect::ViewGone(_)));
    assert_eq!(gone.count(), 1, "{fx:?}");
    let left = [1, 100].map(|w| m.selected(w)).into_iter().flatten();
    assert_eq!(left.collect::<Vec<_>>(), ["p3"]);
}

#[test]
fn picking_a_pane_shown_beside_moves_the_focus_there() {
    let mut m = two();
    let fx = m.handle(Event::Select {
        window: 1,
        pane: "p2".into(),
    });
    assert!(fx.contains(&Effect::FocusView(100)), "{fx:?}");
    assert_eq!(m.selected(1), Some("p1"));
    assert_eq!(m.view_showing(1, "p2"), Some(100));
    // 别的系统窗口里显示着的不算。
    m.handle(Event::WindowOpened {
        window: 2,
        cols: 80,
        rows: 24,
    });
    m.handle(Event::Select {
        window: 2,
        pane: "p2".into(),
    });
    assert_eq!(m.selected(2), Some("p2"));
}

#[test]
fn a_restored_pane_keeps_its_column() {
    // 连着时：新的先出现，旧的再没。
    let mut m = two();
    m.handle(patch(state_op::Op::UpsertPane(replacement("p2b", "p2"))));
    let fx = m.handle(removed("p2"));
    assert_eq!(gone(&fx), [0u64; 0]);
    assert_eq!(m.selected(100), Some("p2b"));
    // 断线期间换的：快照里有新的、没有旧的。
    let mut m = two();
    m.handle(Event::Disconnected);
    let mut s = snap(&["p1"]);
    s.instance = "after-reboot".into();
    s.panes.push(replacement("p2b", "p2"));
    let fx = m.handle(Event::Connected(s));
    assert_eq!(gone(&fx), [0u64; 0]);
    assert_eq!((m.selected(1), m.selected(100)), (Some("p1"), Some("p2b")));
}

/// 终审 I3：第一栏还没收完，第二栏的 pane 也没了。
#[test]
fn panes_closing_in_quick_succession_leave_a_working_column() {
    let mut m = two();
    assert_eq!(gone(&m.handle(removed("p2"))), [100]);
    let fx = m.handle(removed("p1"));
    assert_eq!(gone(&fx), [0u64; 0], "the last one stays");
    assert_eq!(m.selected(1), Some("p3"));
    m.handle(Event::WindowClosed(100));
    // 窗口程序收不掉的（已经是最后一栏）：回来接着用。
    let mut m = two();
    m.handle(removed("p2"));
    m.handle(Event::ViewKept(100));
    assert_eq!(m.selected(100), Some("p1"));
    // 一栏的 pane 没了、旁边那栏还在等它的 shell：等不到时它自己选一个，不留空。
    let mut m = two();
    let (cmd_id, _) = new_pane_cmd(&split(&mut m, 101, 1, None)).unwrap();
    m.handle(Event::WindowClosed(100));
    assert_eq!(gone(&m.handle(removed("p1"))), [1]);
    let fx = m.handle(Event::CommandRejected {
        cmd_id,
        message: "no".into(),
    });
    assert_eq!(gone(&fx), [0u64; 0]);
    assert_eq!(m.selected(101), Some("p2"));
}

/// 终审 I6：应用在后台时点通知，换的是刚才在用的那一栏。
#[test]
fn a_notification_opens_in_the_column_last_used() {
    let mut m = AppModel::new();
    let mut s = snap(&["p1", "p2", "p3"]);
    s.attention = vec![AttentionItem {
        id: 7,
        pane: "p3".into(),
        ..Default::default()
    }];
    m.handle(Event::Connected(s));
    m.handle(Event::WindowOpened {
        window: 1,
        cols: 80,
        rows: 24,
    });
    split(&mut m, 100, 1, Some("p2"));
    m.handle(Event::WindowFocused(100));
    m.handle(Event::WindowBlurred(100));
    m.handle(Event::NoticePressed("item-7".into()));
    assert_eq!((m.selected(1), m.selected(100)), (Some("p1"), Some("p3")));
}

#[test]
fn a_pane_looked_at_in_one_column_is_read_in_the_others() {
    let mut m = two();
    m.handle(Event::Activity(PaneActivity {
        pane: "p3".into(),
        out_seq: 5,
    }));
    assert!(m.is_unread(1, "p3") && m.is_unread(100, "p3"));
    m.handle(Event::Select {
        window: 1,
        pane: "p3".into(),
    });
    assert!(!m.is_unread(100, "p3"));
}

/// 点「并」的时候那个 pane 刚好没了：不拿新 shell 充数。
#[test]
fn placing_a_vanished_pane_beside_opens_nothing() {
    let mut m = two();
    let fx = split(&mut m, 101, 1, Some("nope"));
    assert!(new_pane_cmd(&fx).is_none());
    assert_eq!(gone(&fx), [101]);
}

#[test]
fn a_saved_layout_is_back_after_the_first_connect() {
    let mut m = AppModel::new();
    m.handle(Event::WindowOpened {
        window: 1,
        cols: 0,
        rows: 0,
    });
    for (window, pane) in [(1, "p2"), (100, "p3"), (101, "gone")] {
        m.handle(Event::Restored {
            window,
            host: 1,
            pane: pane.into(),
        });
    }
    let fx = m.handle(Event::Connected(snap(&["p1", "p2", "p3"])));
    assert_eq!((m.selected(1), m.selected(100)), (Some("p2"), Some("p3")));
    assert!(fx.contains(&Effect::ViewGone(101)));
    let subscribed: Vec<&str> = frames(&fx)
        .into_iter()
        .filter_map(|f| match f {
            term_proto::frame_msg::Frame::Subscribe(s) if !s.unsubscribe => Some(s.pane.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(subscribed.len(), 2, "{subscribed:?}");
}

/// `berth layout open` 开的窗口：连着的时候摆好就订阅，不能是空白的。
#[test]
fn a_window_laid_out_while_connected_shows_its_panes() {
    let mut m = AppModel::new();
    m.handle(Event::Connected(snap(&["p1", "p2", "p3"])));
    m.handle(Event::WindowOpened {
        window: 5,
        cols: 0,
        rows: 0,
    });
    let mut subscribed = Vec::new();
    for (window, pane) in [(5, "p2"), (300, "p3")] {
        let fx = m.handle(Event::Restored {
            window,
            host: 5,
            pane: pane.into(),
        });
        subscribed.extend(frames(&fx).into_iter().filter_map(|f| match f {
            term_proto::frame_msg::Frame::Subscribe(s) if !s.unsubscribe => Some(s.pane.clone()),
            _ => None,
        }));
    }
    assert_eq!((m.selected(5), m.selected(300)), (Some("p2"), Some("p3")));
    assert_eq!(subscribed, ["p2", "p3"]);
}
