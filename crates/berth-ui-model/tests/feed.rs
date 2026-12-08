//! S2b 计划 2 Task 4：Feed 镜像、焦点上报、回答。
use berth_ui_model::model::{AppModel, Effect, Event};
use term_proto::frame_msg::Frame;
use term_proto::msg::command_envelope::Command;
use term_proto::msg::{
    FeedDecision, FeedRequest, PaneState, RemoveFeed, Snapshot, StateOp, StatePatch, state_op,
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

fn req(id: u64, pane: &str) -> FeedRequest {
    FeedRequest {
        id,
        pane: pane.into(),
        ..Default::default()
    }
}

fn snapshot(feed: Vec<FeedRequest>) -> Event {
    Event::Connected(Snapshot {
        instance: "i".into(),
        epoch: 1,
        panes: vec![pane("p1", 1), pane("p2", 2)],
        feed,
        ..Default::default()
    })
}

fn focus_sent(fx: &[Effect]) -> Vec<String> {
    fx.iter()
        .filter_map(|e| match e {
            Effect::Send(Frame::Command(c)) => match &c.command {
                Some(Command::SetFocus(f)) => Some(f.pane.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[test]
fn feed_follows_snapshot_and_patches() {
    let mut m = AppModel::new();
    m.handle(snapshot(vec![req(2, "p1")]));
    m.handle(Event::Patch(StatePatch {
        epoch: 2,
        ops: vec![
            StateOp {
                op: Some(state_op::Op::UpsertFeed(req(1, "p2"))),
            },
            StateOp {
                op: Some(state_op::Op::UpsertFeed(req(3, "p2"))),
            },
            StateOp {
                op: Some(state_op::Op::RemoveFeed(RemoveFeed { id: 2 })),
            },
        ],
    }));
    assert_eq!(m.feeds().iter().map(|r| r.id).collect::<Vec<_>>(), [1, 3]);
    assert_eq!(m.feeds_for("p2").len(), 2);
    assert!(m.feeds_for("p1").is_empty());
}

#[test]
fn answer_sends_command() {
    let mut m = AppModel::new();
    m.handle(snapshot(vec![req(4, "p1")]));
    let fx = m.handle(Event::AnswerFeed {
        id: 4,
        decision: FeedDecision::Allow,
        answers: vec![("Which?".into(), vec!["B".into()])],
    });
    let sent: Vec<_> = fx
        .iter()
        .filter_map(|e| match e {
            Effect::Send(Frame::Command(c)) => match &c.command {
                Some(Command::AnswerFeed(a)) => Some(a.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        (sent[0].id, sent[0].decision),
        (4, FeedDecision::Allow as i32)
    );
    assert_eq!(sent[0].answers[0].question, "Which?");
    assert_eq!(sent[0].answers[0].labels, ["B"]);
}

#[test]
fn set_focus_follows_watched_pane() {
    let mut m = AppModel::new();
    m.handle(snapshot(vec![]));
    let fx = m.handle(Event::WindowOpened {
        window: 1,
        cols: 80,
        rows: 24,
    });
    assert_eq!(focus_sent(&fx), ["p1"]);
    let fx = m.handle(Event::Select {
        window: 1,
        pane: "p2".into(),
    });
    assert_eq!(focus_sent(&fx), ["p2"]);
    assert!(focus_sent(&m.handle(Event::WindowFocused(1))).is_empty());
    assert_eq!(focus_sent(&m.handle(Event::WindowBlurred(1))), [""]);
    assert!(focus_sent(&m.handle(Event::WindowBlurred(1))).is_empty());
    assert_eq!(focus_sent(&m.handle(Event::WindowFocused(1))), ["p2"]);
    m.handle(Event::Disconnected);
    assert_eq!(focus_sent(&m.handle(snapshot(vec![]))), ["p2"]);
}
