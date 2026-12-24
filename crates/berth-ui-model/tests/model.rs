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
        windows: Default::default(),
        workspaces: Default::default(),
        layouts: Vec::new(),
        repos: Vec::new(),
        worktrees: Vec::new(),
        feed: Vec::new(),
        attention: Vec::new(),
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

// ---- Task 4：订阅、屏幕、尺寸、输入、新建关闭、重连 ----

use berth_ui_model::model::ScreenFrameIn;
use std::time::Duration;
use term_proto::frame_msg::Frame;
use term_proto::msg::{
    GridSize, KeyInput, ScreenDelta, ScreenSnapshot, command_envelope, pane_input,
};

fn sent(fx: &[Effect]) -> Vec<Frame> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Send(f) => Some(f.clone()),
            _ => None,
        })
        .collect()
}

fn subs_where(fx: &[Effect], unsubscribe: bool) -> Vec<String> {
    sent(fx)
        .into_iter()
        .filter_map(|f| match f {
            Frame::Subscribe(s) if s.unsubscribe == unsubscribe => Some(s.pane),
            _ => None,
        })
        .collect()
}

fn subs(fx: &[Effect]) -> Vec<String> {
    subs_where(fx, false)
}

fn unsubs(fx: &[Effect]) -> Vec<String> {
    subs_where(fx, true)
}

fn resizes(fx: &[Effect]) -> Vec<(String, u32, u32)> {
    sent(fx)
        .into_iter()
        .filter_map(|f| match f {
            Frame::PaneResize(r) => Some((r.pane, r.cols, r.rows)),
            _ => None,
        })
        .collect()
}

fn inputs(fx: &[Effect]) -> Vec<(String, pane_input::Event)> {
    sent(fx)
        .into_iter()
        .filter_map(|f| match f {
            Frame::PaneInput(i) => Some((i.pane, i.event?)),
            _ => None,
        })
        .collect()
}

fn screen_snap(pane: &str, seq: u64) -> Event {
    Event::Screen(ScreenFrameIn::Snapshot(ScreenSnapshot {
        pane: pane.into(),
        seq,
        size: Some(GridSize { cols: 80, rows: 24 }),
        ..Default::default()
    }))
}

fn screen_delta(pane: &str, seq: u64) -> Event {
    Event::Screen(ScreenFrameIn::Delta(ScreenDelta {
        pane: pane.into(),
        seq,
        size: Some(GridSize { cols: 80, rows: 24 }),
        ops: vec![],
        ..Default::default()
    }))
}

#[test]
fn selecting_subscribes_and_resizes_to_the_canvas() {
    let mut m = connected(&["p1", "p2"]);
    let fx = m.handle(Event::WindowOpened {
        window: 1,
        cols: 100,
        rows: 30,
    });
    assert_eq!(subs(&fx), ["p1"]);
    assert_eq!(resizes(&fx), [("p1".to_string(), 100, 30)]);
    let fx = m.handle(Event::Select {
        window: 1,
        pane: "p2".into(),
    });
    assert_eq!(subs(&fx), ["p2"]);
    assert_eq!(unsubs(&fx), ["p1"]);
    assert_eq!(resizes(&fx), [("p2".to_string(), 100, 30)]);
}

#[test]
fn subscription_is_refcounted_across_windows() {
    let mut m = connected(&["p1"]);
    open(&mut m, 1);
    let fx = open(&mut m, 2);
    assert!(subs(&fx).is_empty()); // 已经订阅过
    let fx = m.handle(Event::WindowClosed(2));
    assert!(unsubs(&fx).is_empty());
    let fx = m.handle(Event::WindowClosed(1));
    assert_eq!(unsubs(&fx), ["p1"]);
}

#[test]
fn only_the_focused_window_resizes() {
    let mut m = connected(&["p1"]);
    m.handle(Event::WindowOpened {
        window: 1,
        cols: 80,
        rows: 24,
    });
    m.handle(Event::WindowOpened {
        window: 2,
        cols: 120,
        rows: 40,
    }); // 窗口 2 有焦点
    let fx = m.handle(Event::CanvasResized {
        window: 1,
        cols: 90,
        rows: 20,
    });
    assert!(resizes(&fx).is_empty());
    let fx = m.handle(Event::WindowFocused(1));
    assert_eq!(resizes(&fx), [("p1".to_string(), 90, 20)]);
    let fx = m.handle(Event::CanvasResized {
        window: 1,
        cols: 91,
        rows: 21,
    });
    assert_eq!(resizes(&fx), [("p1".to_string(), 91, 21)]);
}

#[test]
fn screen_frames_reach_the_mirror_and_gaps_resubscribe() {
    let mut m = connected(&["p1"]);
    open(&mut m, 1);
    assert!(m.grid(1).is_none());
    let fx = m.handle(screen_snap("p1", 0));
    assert!(m.grid(1).is_some());
    assert!(fx.contains(&Effect::RedrawCanvas(1)));
    assert!(subs(&m.handle(screen_delta("p1", 1))).is_empty());
    let fx = m.handle(screen_delta("p1", 5));
    assert_eq!(subs(&fx), ["p1"]);
}

#[test]
fn removed_pane_is_deselected_and_unsubscribed() {
    let mut m = connected(&["p1", "p2"]);
    open(&mut m, 1); // 显示 p1
    let fx = m.handle(Event::Patch(remove("p1")));
    assert_eq!(m.selected(1), Some("p2"));
    assert_eq!(subs(&fx), ["p2"]);
    assert!(unsubs(&fx).is_empty()); // pane 已不在，不发退订
}

#[test]
fn input_goes_to_the_selected_live_pane() {
    let mut m = connected(&["p1"]);
    open(&mut m, 1);
    let key = KeyInput {
        ch: 'a' as u32,
        ..Default::default()
    };
    let fx = m.handle(Event::Key {
        window: 1,
        key: key.clone(),
    });
    assert_eq!(
        inputs(&fx),
        [("p1".to_string(), pane_input::Event::Key(key))]
    );
    let fx = m.handle(Event::Paste {
        window: 1,
        pane: "p1".into(),
        text: "multi\nline".into(),
        confirmed: true,
    });
    assert_eq!(
        inputs(&fx),
        [(
            "p1".to_string(),
            pane_input::Event::Paste("multi\nline".into())
        )]
    );
    let mut dead = pane("p1", 0, 1000);
    dead.alive = false;
    dead.exit_code = Some(0);
    m.handle(Event::Patch(StatePatch {
        epoch: 9,
        ops: vec![StateOp {
            op: Some(state_op::Op::UpsertPane(dead)),
        }],
    }));
    let fx = m.handle(Event::Text {
        window: 1,
        text: "x".into(),
    });
    assert!(inputs(&fx).is_empty());
}

#[test]
fn input_while_disconnected_is_dropped() {
    let mut m = connected(&["p1"]);
    open(&mut m, 1);
    m.handle(Event::Disconnected);
    let fx = m.handle(Event::Text {
        window: 1,
        text: "x".into(),
    });
    assert!(sent(&fx).is_empty());
}

#[test]
fn new_pane_uses_canvas_size_and_ack_selects_it() {
    let mut m = connected(&["p1"]);
    m.handle(Event::WindowOpened {
        window: 1,
        cols: 100,
        rows: 30,
    });
    let fx = m.handle(Event::NewPane {
        worktree: String::new(),
        window: 1,
        argv: vec!["zsh".into()],
        cwd: "/tmp".into(),
    });
    let (cmd_id, cmd) = sent(&fx)
        .into_iter()
        .find_map(|f| match f {
            Frame::Command(c) => Some((c.cmd_id, c.command?)),
            _ => None,
        })
        .unwrap();
    let command_envelope::Command::NewPane(np) = cmd else {
        panic!("expected NewPane");
    };
    assert_eq!(
        (np.cols, np.rows, np.argv),
        (100, 30, vec!["zsh".to_string()])
    );
    m.handle(Event::Patch(upsert("p9")));
    m.handle(Event::CommandAck {
        undo_secs: 0,
        cmd_id,
        pane: "p9".into(),
    });
    assert_eq!(m.selected(1), Some("p9"));
}

#[test]
fn close_pane_sends_the_command() {
    let mut m = connected(&["p1"]);
    let fx = m.handle(Event::ClosePane("p1".into()));
    assert!(sent(&fx).iter().any(|f| matches!(f,
        Frame::Command(c) if matches!(&c.command, Some(command_envelope::Command::ClosePane(p)) if p.pane == "p1"))));
}

#[test]
fn rename_sends_set_title() {
    let mut m = connected(&["p1"]);
    let fx = m.handle(Event::Rename {
        pane: "p1".into(),
        name: "api".into(),
    });
    assert!(sent(&fx).iter().any(|f| matches!(f,
        Frame::Command(c) if matches!(&c.command, Some(command_envelope::Command::SetTitle(t)) if t.pane == "p1" && t.title == "api"))));
}

/// 关掉之后说能恢复多久、按什么；恢复回来的选中它；没有可恢复的也说一声。
#[test]
fn a_closed_pane_can_be_brought_back() {
    let cmd_id = |fx: &[Effect]| {
        sent(fx)
            .iter()
            .find_map(|f| match f {
                Frame::Command(c) => Some(c.cmd_id),
                _ => None,
            })
            .unwrap()
    };
    let mut m = connected(&["p1", "p2"]);
    open(&mut m, 1);
    let closed = cmd_id(&m.handle(Event::ClosePane("p1".into())));
    m.handle(Event::CommandAck {
        cmd_id: closed,
        pane: "p1".into(),
        undo_secs: 60,
    });
    let text = m.toast_text(1).unwrap().to_string();
    assert!(
        text.starts_with("已关闭 ") && text.contains("60 秒"),
        "{text}"
    );
    let undo = cmd_id(&m.handle(Event::UndoClose(1)));
    m.handle(Event::CommandAck {
        cmd_id: undo,
        pane: "p7".into(),
        undo_secs: 0,
    });
    m.handle(Event::Patch(upsert("p7")));
    assert_eq!(m.selected(1), Some("p7"));
    let undo = cmd_id(&m.handle(Event::UndoClose(1)));
    m.handle(Event::CommandRejected {
        cmd_id: undo,
        message: "没有可以恢复的 pane".into(),
    });
    assert_eq!(m.toast_text(1), Some("没有可以恢复的 pane"));
    // 本来就退出了的：直接没了，不提示。
    let dead = cmd_id(&m.handle(Event::ClosePane("p2".into())));
    m.handle(Event::CommandAck {
        cmd_id: dead,
        pane: "p2".into(),
        undo_secs: 0,
    });
    assert_eq!(m.toast_text(1), Some("没有可以恢复的 pane"));
}

#[test]
fn disconnect_backs_off_and_caps_at_two_seconds() {
    let mut m = connected(&["p1"]);
    let after = |fx: Vec<Effect>| {
        fx.into_iter()
            .find_map(|e| match e {
                Effect::Reconnect { after } => Some(after.as_millis()),
                _ => None,
            })
            .unwrap()
    };
    assert_eq!(after(m.handle(Event::Disconnected)), 100);
    let got: Vec<u128> = (0..6)
        .map(|_| after(m.handle(Event::ReconnectFailed)))
        .collect();
    assert_eq!(got, [200, 400, 800, 1600, 2000, 2000]);
    // 连上之后退避从头开始
    m.handle(Event::Connected(snap(&[("p1", 0)])));
    assert_eq!(after(m.handle(Event::Disconnected)), 100);
    let _ = Duration::ZERO;
}

#[test]
fn reconnect_resubscribes_and_drops_stale_mirrors() {
    let mut m = connected(&["p1"]);
    open(&mut m, 1);
    m.handle(screen_snap("p1", 0));
    m.handle(screen_delta("p1", 1));
    m.handle(Event::Disconnected);
    let fx = m.handle(Event::Connected(snap(&[("p1", 0)])));
    assert_eq!(subs(&fx), ["p1"]);
    // 新流上的增量（旧镜像会把 seq 2 接上）→ 不接受；订阅已经在路上，不重复要
    let fx = m.handle(screen_delta("p1", 2));
    assert!(subs(&fx).is_empty());
    // 等快照期间仍显示上一幅画面，但标为过期
    assert!(m.grid(1).is_some());
    assert!(m.is_stale(1));
    m.handle(screen_snap("p1", 0));
    assert!(!m.is_stale(1));
}

#[test]
fn disconnect_keeps_the_last_picture() {
    let mut m = connected(&["p1"]);
    open(&mut m, 1);
    m.handle(screen_snap("p1", 0));
    m.handle(Event::Disconnected);
    assert!(m.grid(1).is_some());
    assert!(m.is_stale(1));
}

#[test]
fn screen_frames_while_disconnected_are_dropped() {
    let mut m = connected(&["p1"]);
    open(&mut m, 1);
    m.handle(Event::Disconnected);
    // 旧连接里还在排队的帧：不能落进镜像
    let fx = m.handle(screen_snap("p1", 7));
    assert!(m.grid(1).is_none());
    assert!(sent(&fx).is_empty());
}

#[test]
fn a_burst_of_bad_deltas_resubscribes_once() {
    let mut m = connected(&["p1"]);
    open(&mut m, 1);
    m.handle(screen_snap("p1", 0));
    let mut n = 0;
    for seq in 5..15 {
        n += subs(&m.handle(screen_delta("p1", seq))).len();
    }
    assert_eq!(n, 1);
}

// ---- 计划 4：多窗口的尺寸归属、0 尺寸 ----

#[test]
fn closing_a_window_hands_size_to_the_remaining_viewer() {
    let mut m = connected(&["p1"]);
    m.handle(Event::WindowOpened {
        window: 1,
        cols: 100,
        rows: 30,
    });
    m.handle(Event::WindowOpened {
        window: 2,
        cols: 120,
        rows: 40,
    }); // 窗口 2 有焦点，两个都显示 p1
    let fx = m.handle(Event::WindowClosed(2));
    assert_eq!(resizes(&fx), [("p1".to_string(), 100, 30)]);
}

#[test]
fn zero_canvas_size_is_never_sent() {
    let mut m = connected(&["p1"]);
    let fx = m.handle(Event::WindowOpened {
        window: 1,
        cols: 0,
        rows: 0,
    });
    assert!(resizes(&fx).is_empty());
    let fx = m.handle(Event::NewPane {
        worktree: String::new(),
        window: 1,
        argv: vec!["zsh".into()],
        cwd: "/tmp".into(),
    });
    let np = sent(&fx)
        .into_iter()
        .find_map(|f| match f {
            Frame::Command(c) => match c.command? {
                command_envelope::Command::NewPane(np) => Some(np),
                _ => None,
            },
            _ => None,
        })
        .unwrap();
    assert_eq!((np.cols, np.rows), (80, 24));
}

// ---- S4a：鼠标、焦点、单元格大小 ----

fn mouse_snap(pane: &str, level: u32) -> Event {
    Event::Screen(ScreenFrameIn::Snapshot(ScreenSnapshot {
        pane: pane.into(),
        seq: 0,
        size: Some(GridSize { cols: 80, rows: 24 }),
        mouse: level,
        ..Default::default()
    }))
}

fn mouse(kind: u32, button: u32) -> Event {
    Event::Mouse {
        window: 1,
        mouse: term_proto::msg::MouseInput {
            kind,
            button,
            x: 3,
            y: 4,
            ..Default::default()
        },
    }
}

#[test]
fn mouse_is_sent_only_at_the_level_the_program_asked_for() {
    let mut m = connected(&["p1"]);
    open(&mut m, 1);
    // (级别, [按下, 按着键移动, 不按键移动] 各发不发)
    for (level, want) in [
        (0, [false, false, false]),
        (1, [true, false, false]),
        (2, [true, true, false]),
        (3, [true, true, true]),
    ] {
        m.handle(mouse_snap("p1", level));
        let got =
            [mouse(0, 1), mouse(2, 1), mouse(2, 0)].map(|ev| inputs(&m.handle(ev)).len() == 1);
        assert_eq!(got, want, "level {level}");
    }
}

#[test]
fn focus_follows_the_window_and_the_selection() {
    let focus = |fx: &[Effect]| -> Vec<(String, bool)> {
        inputs(fx)
            .into_iter()
            .filter_map(|(pane, ev)| match ev {
                pane_input::Event::Focus(f) => Some((pane, f)),
                _ => None,
            })
            .collect()
    };
    let mut m = connected(&["p1", "p2"]);
    // 新开的窗口就是正在看的窗口：它选中的 pane 得焦。
    assert_eq!(focus(&open(&mut m, 1)), [("p1".into(), true)]);
    // 已经有焦点的窗口再报一次：不重复发。
    assert!(focus(&m.handle(Event::WindowFocused(1))).is_empty());
    // 有焦点的窗口换 pane：旧的失焦、新的得焦。
    let fx = m.handle(Event::Select {
        window: 1,
        pane: "p2".into(),
    });
    assert_eq!(focus(&fx), [("p1".into(), false), ("p2".into(), true)]);
    // 失焦、再得焦。
    assert_eq!(
        focus(&m.handle(Event::WindowBlurred(1))),
        [("p2".into(), false)]
    );
    assert!(focus(&m.handle(Event::WindowBlurred(1))).is_empty());
    assert_eq!(
        focus(&m.handle(Event::WindowFocused(1))),
        [("p2".into(), true)]
    );
    // pane 没了：不给它发失焦，接手的 pane 得焦。
    let fx = m.handle(Event::Patch(remove("p2")));
    assert_eq!(focus(&fx), [("p1".into(), true)]);
}

#[test]
fn cell_size_travels_with_the_resize() {
    let cells = |fx: &[Effect]| -> Vec<(u32, u32)> {
        sent(fx)
            .into_iter()
            .filter_map(|f| match f {
                Frame::PaneResize(r) => Some((r.cell_width, r.cell_height)),
                _ => None,
            })
            .collect()
    };
    let mut m = connected(&["p1"]);
    open(&mut m, 1);
    let size = |width, height| Event::CellSize {
        window: 1,
        width,
        height,
    };
    assert_eq!(cells(&m.handle(size(9, 18))), [(9, 18)]);
    // 没变：不重发。
    assert!(cells(&m.handle(size(9, 18))).is_empty());
    // 之后的尺寸变化带着它。
    let fx = m.handle(Event::CanvasResized {
        window: 1,
        cols: 100,
        rows: 30,
    });
    assert_eq!(cells(&fx), [(9, 18)]);
}

// ---- 终审的修正 ----

#[test]
fn key_release_is_sent_only_when_the_program_asked() {
    // 旧的 daemon 不认识事件类型，会把松开当成又按了一次；它也不会在屏幕帧里设 key_release。
    let mut m = connected(&["p1"]);
    open(&mut m, 1);
    let key = |kind| Event::Key {
        window: 1,
        key: KeyInput {
            ch: 'a' as u32,
            kind,
            ..Default::default()
        },
    };
    let snap = |key_release| {
        Event::Screen(ScreenFrameIn::Snapshot(ScreenSnapshot {
            pane: "p1".into(),
            seq: 0,
            size: Some(GridSize { cols: 80, rows: 24 }),
            key_release,
            ..Default::default()
        }))
    };
    // 还没有屏幕帧、或帧里没说要：按下与重复照发，松开不发。
    assert_eq!(inputs(&m.handle(key(0))).len(), 1);
    assert_eq!(inputs(&m.handle(key(2))).len(), 0);
    m.handle(snap(false));
    assert_eq!(inputs(&m.handle(key(1))).len(), 1);
    assert_eq!(inputs(&m.handle(key(2))).len(), 0);
    m.handle(snap(true));
    assert_eq!(inputs(&m.handle(key(2))).len(), 1);
}

#[test]
fn subscriptions_carry_the_theme() {
    let themes = |fx: &[Effect]| -> Vec<Option<(u32, u32, u32)>> {
        sent(fx)
            .into_iter()
            .filter_map(|f| match f {
                Frame::Subscribe(s) if !s.unsubscribe => {
                    Some(s.theme.map(|t| (t.fg, t.bg, t.cursor)))
                }
                _ => None,
            })
            .collect()
    };
    let mut m = connected(&["p1", "p2"]);
    assert_eq!(themes(&open(&mut m, 1)), [None]);
    m.set_theme(1, 2, 3);
    let fx = m.handle(Event::Select {
        window: 1,
        pane: "p2".into(),
    });
    assert_eq!(themes(&fx), [Some((1, 2, 3))]);
}

#[test]
fn reconnecting_does_not_repeat_focus_in() {
    let focus = |fx: &[Effect]| -> Vec<(String, bool)> {
        inputs(fx)
            .into_iter()
            .filter_map(|(pane, ev)| match ev {
                pane_input::Event::Focus(f) => Some((pane, f)),
                _ => None,
            })
            .collect()
    };
    let mut m = connected(&["p1", "p2"]);
    assert_eq!(focus(&open(&mut m, 1)), [("p1".into(), true)]);
    // 断线、同一个 daemon 重连：程序眼里焦点没变过，不再发一次得焦。
    m.handle(Event::Disconnected);
    let fx = m.handle(Event::Connected(snap(&[("p1", 0), ("p2", 0)])));
    assert!(focus(&fx).is_empty(), "{:?}", focus(&fx));
    // 断线期间换了 pane：重连后补上旧的失焦与新的得焦。
    m.handle(Event::Disconnected);
    m.handle(Event::Select {
        window: 1,
        pane: "p2".into(),
    });
    let fx = m.handle(Event::Connected(snap(&[("p1", 0), ("p2", 0)])));
    assert_eq!(focus(&fx), [("p1".into(), false), ("p2".into(), true)]);
}

/// 点选休眠的 pane 就唤醒它；别的选中方式（启动时、别的 pane 关掉之后顶上来）不会。
#[test]
fn choosing_a_sleeping_pane_wakes_it() {
    use term_proto::msg::command_envelope::Command;
    let pane = |id: &str, asleep: bool| PaneState {
        id: id.into(),
        argv: vec!["claude".into()],
        alive: !asleep,
        asleep,
        ..Default::default()
    };
    let mut m = AppModel::new();
    m.handle(Event::WindowOpened {
        window: 1,
        cols: 80,
        rows: 24,
    });
    let wakes = |fx: Vec<Effect>| -> Vec<String> {
        let wake = |e| match e {
            Effect::Send(Frame::Command(c)) => match c.command {
                Some(Command::WakePane(w)) => Some(w.pane),
                _ => None,
            },
            _ => None,
        };
        fx.into_iter().filter_map(wake).collect()
    };
    let fx = m.handle(Event::Connected(Snapshot {
        instance: "i".into(),
        panes: vec![pane("p1", true), pane("p2", false)],
        ..Default::default()
    }));
    assert!(wakes(fx).is_empty());
    let select = |m: &mut AppModel, id: &str| {
        m.handle(Event::Select {
            window: 1,
            pane: id.into(),
        })
    };
    assert!(wakes(select(&mut m, "p2")).is_empty());
    assert_eq!(wakes(select(&mut m, "p1")), ["p1"]);
}

fn ws(id: &str, path: &str, tabs: Vec<(&str, &str)>) -> term_proto::msg::Workspace {
    use term_proto::msg::{LayoutNode, Tab, WindowLayout, tab::Kind};
    term_proto::msg::Workspace {
        level: 0,
        id: id.into(),
        path: path.into(),
        tabs: tabs
            .into_iter()
            .map(|(t, pane)| Tab {
                id: t.into(),
                kind: Some(Kind::Terminal(WindowLayout {
                    root: Some(LayoutNode {
                        pane: pane.into(),
                        ..Default::default()
                    }),
                    focused: pane.into(),
                })),
                ..Default::default()
            })
            .collect(),
        active: String::new(),
        worktree: String::new(),
    }
}

fn ws_patch(w: term_proto::msg::Workspace) -> Event {
    Event::Patch(StatePatch {
        epoch: 2,
        ops: vec![StateOp {
            op: Some(state_op::Op::UpsertWorkspace(w)),
        }],
    })
}

#[test]
fn upsert_workspace_replaces_it() {
    let mut m = connected(&["p1", "p2"]);
    m.handle(ws_patch(ws("dir:1", "/a", vec![("t1", "p1")])));
    m.handle(ws_patch(ws(
        "dir:1",
        "/a",
        vec![("t1", "p1"), ("t2", "p2")],
    )));
    assert_eq!(m.workspaces().len(), 1);
    assert_eq!(m.workspace("dir:1").unwrap().tabs.len(), 2);
}

#[test]
fn tab_of_pane_finds_it() {
    let mut m = connected(&["p1", "p2"]);
    m.handle(ws_patch(ws(
        "dir:1",
        "/a",
        vec![("t1", "p1"), ("t2", "p2")],
    )));
    let (w, t) = m.tab_of_pane("p2").unwrap();
    assert_eq!((w.id.as_str(), t.id.as_str()), ("dir:1", "t2"));
    assert!(m.tab_of_pane("p9").is_none());
}

/// Compose 的 `@选中` / `@输出`（ADE F1）：没有选区、没有命令标记时直接交回原因，不挂着。
#[test]
fn compose_contexts_without_a_source_say_why() {
    let mut m = connected(&["a"]);
    open(&mut m, 1);
    for selection in [true, false] {
        let fx = m.handle(Event::ComposeContext {
            window: 1,
            selection,
            token: "[t]".into(),
        });
        let got = fx.iter().find_map(|f| match f {
            Effect::ComposeContext { token, result, .. } if token == "[t]" => Some(result.clone()),
            _ => None,
        });
        assert!(matches!(got, Some(Err(_))), "{selection}: {fx:?}");
    }
}

/// 断线时等着的 `@选中` / `@输出` 都交回失败（不然占位一直「正在取」，草稿发不出去）。
#[test]
fn pending_compose_contexts_fail_on_disconnect() {
    let mut m = connected(&["a"]);
    open(&mut m, 1);
    // 没有选区也没有历史：马上交回；这里只验断线时队列清得干净、不残留。
    let _ = m.handle(Event::ComposeContext {
        window: 1,
        selection: false,
        token: "[t1]".into(),
    });
    let fx = m.handle(Event::Disconnected);
    let _ = fx;
    m.handle(Event::Connected(snap(&[("a", 0)])));
    let fx = m.handle(Event::ComposeContext {
        window: 1,
        selection: false,
        token: "[t2]".into(),
    });
    let tokens: Vec<_> = fx
        .iter()
        .filter_map(|f| match f {
            Effect::ComposeContext { token, .. } => Some(token.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(tokens, ["[t2]"]);
}
