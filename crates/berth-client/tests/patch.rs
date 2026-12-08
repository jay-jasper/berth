//! `apply_patch` 对收件箱条目（S2b 计划 1 Task 1）。
use berth_client::client::apply_patch;
use term_proto::msg::{AttentionItem, RemoveAttention, Snapshot, StateOp, StatePatch, state_op};

fn item(id: u64, read: bool) -> AttentionItem {
    AttentionItem {
        id,
        read,
        ..Default::default()
    }
}

fn op(o: state_op::Op) -> StateOp {
    StateOp { op: Some(o) }
}

#[test]
fn apply_patch_tracks_attention() {
    let mut s = Snapshot::default();
    apply_patch(
        &mut s,
        StatePatch {
            epoch: 1,
            ops: vec![
                op(state_op::Op::UpsertAttention(item(1, false))),
                op(state_op::Op::UpsertAttention(item(2, false))),
            ],
        },
    );
    apply_patch(
        &mut s,
        StatePatch {
            epoch: 2,
            ops: vec![
                op(state_op::Op::UpsertAttention(item(1, true))),
                op(state_op::Op::RemoveAttention(RemoveAttention { id: 2 })),
            ],
        },
    );
    assert_eq!(s.attention, vec![item(1, true)]);
}

#[test]
fn apply_patch_tracks_feed() {
    use term_proto::msg::{FeedRequest, RemoveFeed};
    let req = |id: u64, summary: &str| FeedRequest {
        id,
        summary: summary.into(),
        ..Default::default()
    };
    let mut s = Snapshot::default();
    apply_patch(
        &mut s,
        StatePatch {
            epoch: 1,
            ops: vec![
                op(state_op::Op::UpsertFeed(req(1, "a"))),
                op(state_op::Op::UpsertFeed(req(2, "b"))),
            ],
        },
    );
    apply_patch(
        &mut s,
        StatePatch {
            epoch: 2,
            ops: vec![
                op(state_op::Op::UpsertFeed(req(1, "c"))),
                op(state_op::Op::RemoveFeed(RemoveFeed { id: 2 })),
            ],
        },
    );
    assert_eq!(s.feed, vec![req(1, "c")]);
}
