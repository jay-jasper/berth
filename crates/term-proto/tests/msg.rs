use prost::Message;
use term_proto::frame::{FrameKind, FrameReader, RawFrame};
use term_proto::frame_msg::Frame;
use term_proto::msg::*;

fn round_trip(f: Frame) -> Frame {
    let bytes = f.encode().unwrap();
    let mut r = FrameReader::new();
    r.push(&bytes);
    Frame::decode(&r.next_frame().unwrap().unwrap())
        .unwrap()
        .unwrap()
}

#[test]
fn new_pane_round_trip() {
    let cmd = CommandEnvelope {
        cmd_id: 7,
        base_epoch: 41,
        command: Some(command_envelope::Command::NewPane(NewPane {
            tab: String::new(),
            near: String::new(),
            title: String::new(),
            worktree: String::new(),
            argv: vec!["zsh".into(), "-l".into()],
            cwd: "/tmp".into(),
            cols: 120,
            rows: 40,
            env: vec![EnvVar {
                key: b"LANG".to_vec(),
                value: b"zh_CN.UTF-8".to_vec(),
            }],
        })),
    };
    assert_eq!(round_trip(Frame::Command(cmd.clone())), Frame::Command(cmd));
}

#[test]
fn arbitrary_bytes_survive_round_trip() {
    let raw: Vec<u8> = vec![0x1b, b'[', 0xff, 0xfe, 0x00, 0xe4, 0xb8]; // 截断的 UTF-8
    let out = Frame::AttachOutput(AttachOutput { bytes: raw.clone() });
    assert_eq!(round_trip(out.clone()), out);
    let input = Frame::PaneInput(PaneInput {
        pane: "p1".into(),
        event: Some(pane_input::Event::Raw(raw)),
    });
    assert_eq!(round_trip(input.clone()), input);
}

#[test]
fn unknown_command_variant_decodes_to_none() {
    // 手工编码：CommandEnvelope{cmd_id=1} 加一个未来的 oneof 字段 tag 99（长度分隔，空消息）
    let mut payload = CommandEnvelope {
        cmd_id: 1,
        base_epoch: 0,
        command: None,
    }
    .encode_to_vec();
    payload.extend([0x9a, 0x06, 0x00]); // key = 99 << 3 | 2 的 varint，长度 0
    let raw = RawFrame {
        kind: FrameKind::Command as u8,
        flags: 0,
        payload,
    };
    match Frame::decode(&raw).unwrap().unwrap() {
        Frame::Command(c) => assert_eq!((c.cmd_id, c.command), (1, None)),
        other => panic!("{other:?}"),
    }
}

#[test]
fn reserved_kinds_decode_to_none() {
    let raw = RawFrame {
        kind: FrameKind::FetchRows as u8,
        flags: 0,
        payload: vec![],
    };
    assert!(Frame::decode(&raw).unwrap().is_none());
}

#[test]
fn garbage_payload_is_a_decode_error() {
    let raw = RawFrame {
        kind: FrameKind::Hello as u8,
        flags: 0,
        payload: vec![0xff, 0xff, 0xff],
    };
    assert!(Frame::decode(&raw).is_err());
}

#[test]
fn major_version_mismatch_is_rejected() {
    let ok = Hello {
        proto_major: PROTO_MAJOR,
        ..Default::default()
    };
    assert!(check_version(&ok).is_ok());
    let old = Hello {
        proto_major: PROTO_MAJOR + 1,
        ..Default::default()
    };
    let msg = check_version(&old).unwrap_err();
    assert!(msg.contains(&(PROTO_MAJOR + 1).to_string()) && msg.contains(&PROTO_MAJOR.to_string()));
}

#[test]
fn every_frame_variant_maps_to_its_kind() {
    assert_eq!(Frame::Pong(Pong { nonce: 1 }).kind(), FrameKind::Pong);
    assert_eq!(
        Frame::Detached(Detached::default()).kind(),
        FrameKind::Detached
    );
    assert_eq!(
        Frame::Request(Request::default()).kind(),
        FrameKind::Request
    );
}

#[test]
fn screen_frames_are_data_stream() {
    use term_proto::frame::FrameKind;
    for k in [
        FrameKind::ScreenSnapshot,
        FrameKind::ScreenDelta,
        FrameKind::Subscribe,
        FrameKind::PaneActivity,
    ] {
        assert!(k.is_data_stream(), "{k:?}");
    }
    assert_eq!(FrameKind::from_u8(25), Some(FrameKind::PaneActivity));
}

#[test]
fn old_pane_state_decodes_with_zero_out_seq() {
    use prost::Message;
    // S1 的 PaneState 字节（没有 out_seq）：新代码读出 0。
    let old = term_proto::msg::PaneState {
        id: "p1".into(),
        ..Default::default()
    }
    .encode_to_vec();
    assert_eq!(
        term_proto::msg::PaneState::decode(&*old).unwrap().out_seq,
        0
    );
}

#[test]
fn old_pane_state_has_no_status() {
    use prost::Message;
    let old = term_proto::msg::PaneState {
        id: "p".into(),
        ..Default::default()
    }
    .encode_to_vec();
    assert!(
        term_proto::msg::PaneState::decode(&*old)
            .unwrap()
            .status
            .is_none()
    );
}

fn item(id: u64, read: bool) -> AttentionItem {
    AttentionItem {
        id,
        pane: "p1".into(),
        kind: AttentionKind::TurnDone as i32,
        title: "claude-code：完成".into(),
        body: "ok".into(),
        origin: AttentionOrigin::Hook as i32,
        created_unix_ms: 5,
        read,
        turn: 2,
    }
}

#[test]
fn attention_roundtrip() {
    let snap = Snapshot {
        windows: Vec::new(),
        workspaces: Vec::new(),
        layouts: Vec::new(),
        repos: Vec::new(),
        worktrees: Vec::new(),
        instance: "i".into(),
        epoch: 3,
        panes: vec![],
        attention: vec![item(1, false), item(2, true)],
        feed: vec![],
    };
    assert_eq!(
        round_trip(Frame::Snapshot(snap.clone())),
        Frame::Snapshot(snap)
    );
    let patch = StatePatch {
        epoch: 4,
        ops: vec![
            StateOp {
                op: Some(state_op::Op::UpsertAttention(item(3, false))),
            },
            StateOp {
                op: Some(state_op::Op::RemoveAttention(RemoveAttention { id: 1 })),
            },
        ],
    };
    assert_eq!(
        round_trip(Frame::StatePatch(patch.clone())),
        Frame::StatePatch(patch)
    );
    for command in [
        command_envelope::Command::MarkRead(MarkRead {
            ids: vec![3, 4],
            unread: true,
        }),
        command_envelope::Command::Notify(Notify {
            pane: "p1".into(),
            title: "部署".into(),
            body: "完成".into(),
        }),
    ] {
        let env = CommandEnvelope {
            cmd_id: 1,
            base_epoch: 0,
            command: Some(command),
        };
        assert_eq!(round_trip(Frame::Command(env.clone())), Frame::Command(env));
    }
}

fn feed_request() -> FeedRequest {
    FeedRequest {
        id: 7,
        pane: "p1".into(),
        agent: "claude".into(),
        kind: FeedKind::Question as i32,
        tool: "AskUserQuestion".into(),
        summary: "Which?".into(),
        questions: vec![FeedQuestion {
            question: "Which?".into(),
            header: "H".into(),
            options: vec![FeedOption {
                label: "A".into(),
                description: "a".into(),
            }],
            multi: true,
        }],
        can_always: true,
        deadline_unix_ms: 9,
    }
}

#[test]
fn feed_roundtrip() {
    let snap = Snapshot {
        layouts: Vec::new(),
        instance: "i".into(),
        epoch: 3,
        feed: vec![feed_request()],
        ..Default::default()
    };
    assert_eq!(
        round_trip(Frame::Snapshot(snap.clone())),
        Frame::Snapshot(snap)
    );
    let patch = StatePatch {
        epoch: 4,
        ops: vec![
            StateOp {
                op: Some(state_op::Op::UpsertFeed(feed_request())),
            },
            StateOp {
                op: Some(state_op::Op::RemoveFeed(RemoveFeed { id: 7 })),
            },
        ],
    };
    assert_eq!(
        round_trip(Frame::StatePatch(patch.clone())),
        Frame::StatePatch(patch)
    );
    for command in [
        command_envelope::Command::AnswerFeed(AnswerFeed {
            id: 7,
            decision: FeedDecision::AllowAlways as i32,
            answers: vec![FeedAnswer {
                question: "Which?".into(),
                labels: vec!["A".into(), "B".into()],
            }],
            message: "m".into(),
        }),
        command_envelope::Command::SetFocus(SetFocus { pane: "p1".into() }),
        command_envelope::Command::Hook(Hook {
            teams: false,
            agent: "claude".into(),
            event: "PermissionRequest".into(),
            payload: "{}".into(),
            wait: true,
        }),
    ] {
        let env = CommandEnvelope {
            cmd_id: 1,
            base_epoch: 0,
            command: Some(command),
        };
        assert_eq!(round_trip(Frame::Command(env.clone())), Frame::Command(env));
    }
}

#[test]
fn diff_request_roundtrip() {
    use diff_request::Base;
    let bases = [
        Base::Turn(3),
        Base::SinceTurn(2),
        Base::LatestTurn(true),
        Base::Uncommitted(true),
        Base::Reference("main".into()),
    ];
    for base in bases {
        let f = Frame::Request(Request {
            req_id: 9,
            req: Some(request::Req::Diff(DiffRequest {
                pane: "p1".into(),
                dir: "/r".into(),
                base: Some(base),
                stat_only: true,
            })),
        });
        assert_eq!(round_trip(f.clone()), f);
    }
    let f = Frame::Request(Request {
        req_id: 10,
        req: Some(request::Req::Turns(TurnsRequest {
            pane: "p1".into(),
            dir: "/r".into(),
        })),
    });
    assert_eq!(round_trip(f.clone()), f);
    let reply = DiffReply {
        base_label: "b".into(),
        head_label: "h".into(),
        files: vec![DiffFile {
            path: "new.txt".into(),
            old_path: "old.txt".into(),
            status: DiffFileStatus::Renamed as i32,
            insertions: 2,
            deletions: 1,
            binary: true,
        }],
        patch: "diff".into(),
        truncated: true,
        uncaptured: vec![UncapturedFile {
            path: ".env".into(),
            reason: "secret".into(),
            size: 9,
        }],
        low_precision: true,
        overlaps: true,
        stale: true,
        interrupted: true,
        turn: 4,
        head: String::new(),
    };
    for resp in [
        response::Resp::Diff(reply),
        response::Resp::Turns(TurnsReply {
            turns: vec![TurnInfo {
                n: 1,
                agent: "claude".into(),
                root: "/r".into(),
                started_ms: 1,
                ended_ms: 2,
                open: true,
                low_precision: true,
                interrupted: true,
                overlaps: true,
                files_changed: 3,
            }],
        }),
    ] {
        let f = Frame::Response(Response {
            req_id: 9,
            resp: Some(resp),
        });
        assert_eq!(round_trip(f.clone()), f);
    }
}

#[test]
fn review_roundtrip() {
    use review_request::Op;
    use review_scope::Kind;
    let base = DiffRequest {
        base: Some(diff_request::Base::Turn(2)),
        ..Default::default()
    };
    let hunk = HunkRef {
        old_start: 1,
        old_lines: 2,
        new_start: 3,
        new_lines: 4,
    };
    let ops = [
        Op::List(ReviewList {}),
        Op::Annotate(ReviewAnnotate {
            path: "a.rs".into(),
            scope: Some(ReviewScope {
                kind: Some(Kind::Lines(LineRange { start: 2, end: 5 })),
            }),
            text: "t".into(),
            base: Some(base.clone()),
        }),
        Op::Edit(ReviewEdit {
            id: 3,
            text: "x".into(),
        }),
        Op::Remove(ReviewRemove { id: 3 }),
        Op::Resolve(ReviewResolve {
            id: 3,
            resolved: true,
        }),
        Op::Send(ReviewSend { no_submit: true }),
        Op::CancelSend(ReviewCancelSend {}),
        Op::Revert(ReviewRevert {
            base: Some(base),
            path: "a.rs".into(),
            hunk: Some(hunk),
            check_only: true,
            hunk_index: 1,
        }),
        Op::Undo(ReviewUndo {}),
    ];
    for op in ops {
        let f = Frame::Request(Request {
            req_id: 1,
            req: Some(request::Req::Review(ReviewRequest {
                pane: "p1".into(),
                dir: "/r".into(),
                op: Some(op),
            })),
        });
        assert_eq!(round_trip(f.clone()), f);
    }
    let reply = ReviewReply {
        annotations: vec![
            ReviewAnnotation {
                id: 1,
                path: "a.rs".into(),
                scope: Some(ReviewScope {
                    kind: Some(Kind::Line(4)),
                }),
                text: "t".into(),
                snippet: "s".into(),
                base_label: "b".into(),
                state: AnnotationState::Sent as i32,
                sent_ms: 9,
                created_ms: 8,
                pane: "p1".into(),
            },
            ReviewAnnotation {
                scope: Some(ReviewScope {
                    kind: Some(Kind::File(true)),
                }),
                state: AnnotationState::Resolved as i32,
                ..Default::default()
            },
        ],
        reverts: vec![ReviewRevertRecord {
            id: 2,
            path: "b.rs".into(),
            hunk: Some(hunk),
            at_ms: 5,
            reported: true,
            undone: true,
        }],
        pending_send: true,
        message: "m".into(),
        root: "/r".into(),
        default_branch: "main".into(),
    };
    let f = Frame::Response(Response {
        req_id: 1,
        resp: Some(response::Resp::Review(reply)),
    });
    assert_eq!(round_trip(f.clone()), f);
    let p = Frame::StatePatch(StatePatch {
        epoch: 3,
        ops: vec![StateOp {
            op: Some(state_op::Op::ReviewChanged(ReviewChanged {
                root: "/r".into(),
            })),
        }],
    });
    assert_eq!(round_trip(p.clone()), p);
}
