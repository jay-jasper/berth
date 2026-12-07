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
        kind: FrameKind::ScreenDelta as u8,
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
