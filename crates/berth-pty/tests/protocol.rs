use berth_pty::protocol::{
    Frame, MAX_FRAME, MIN_PROTOCOL_VERSION, PROTOCOL_VERSION, ProtocolError, RESUME_LIVE,
    negotiate, read_frame, write_frame,
};
use std::io::Cursor;

fn roundtrip(f: Frame) {
    let mut buf = Vec::new();
    write_frame(&mut buf, &f).unwrap();
    let got = read_frame(&mut Cursor::new(buf)).unwrap();
    assert_eq!(got, f);
}

fn all_frames() -> Vec<Frame> {
    vec![
        Frame::Input(b"ls\r".to_vec()),
        Frame::Input(Vec::new()),
        Frame::Resize {
            cols: 120,
            rows: 40,
        },
        Frame::Kill { grace_ms: 2000 },
        Frame::Bye,
        Frame::ClientHello {
            min_version: 0,
            max_version: 3,
            resume_from: RESUME_LIVE,
        },
        Frame::Hello {
            version: 0,
            root_pid: 4242,
            cols: 80,
            rows: 24,
            output_start: 10,
            output_end: 99,
            exited: None,
        },
        Frame::Hello {
            version: 0,
            root_pid: 1,
            cols: 1,
            rows: 1,
            output_start: 0,
            output_end: 0,
            exited: Some(-1),
        },
        Frame::Output {
            offset: 1 << 40,
            bytes: vec![0x1b, b'[', b'm'],
        },
        Frame::Output {
            offset: 0,
            bytes: Vec::new(),
        },
        Frame::Exited { code: -1 },
        Frame::Refused {
            min_version: 1,
            max_version: 2,
        },
        Frame::Error {
            code: 4,
            message: "输入队列已满".into(),
        },
        Frame::Detached,
    ]
}

#[test]
fn all_frames_roundtrip() {
    for f in all_frames() {
        roundtrip(f);
    }
}

#[test]
fn kind_byte_tells_the_direction() {
    for f in all_frames() {
        let from_client = matches!(
            f,
            Frame::Input(_)
                | Frame::Resize { .. }
                | Frame::Kill { .. }
                | Frame::Bye
                | Frame::ClientHello { .. }
        );
        assert_eq!(f.kind() < 0x80, from_client, "{f:?}");
    }
}

#[test]
fn wire_layout_is_little_endian_and_stable() {
    assert_eq!(
        Frame::Resize { cols: 1, rows: 2 }.encode(),
        vec![5, 0, 0, 0, 0x02, 1, 0, 2, 0]
    );
    assert_eq!(
        Frame::ClientHello {
            min_version: 0,
            max_version: 1,
            resume_from: 0x0102
        }
        .encode(),
        vec![13, 0, 0, 0, 0x05, 0, 0, 1, 0, 2, 1, 0, 0, 0, 0, 0, 0]
    );
    let hello = Frame::Hello {
        version: 0,
        root_pid: 7,
        cols: 80,
        rows: 24,
        output_start: 1,
        output_end: 2,
        exited: Some(3),
    };
    let mut expected = vec![32, 0, 0, 0, 0x81, 0, 0, 7, 0, 0, 0, 80, 0, 24, 0];
    expected.extend_from_slice(&[
        1, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 1, 3, 0, 0, 0,
    ]);
    assert_eq!(hello.encode(), expected);
    assert_eq!(
        Frame::Output {
            offset: 5,
            bytes: b"hi".to_vec()
        }
        .encode(),
        vec![11, 0, 0, 0, 0x82, 5, 0, 0, 0, 0, 0, 0, 0, b'h', b'i']
    );
    assert_eq!(
        Frame::Error {
            code: 4,
            message: "x".into()
        }
        .encode(),
        vec![4, 0, 0, 0, 0x85, 4, 0, b'x']
    );
    assert_eq!(Frame::Detached.encode(), vec![1, 0, 0, 0, 0x86]);
}

#[test]
fn frame_size_limit_is_the_same_for_reading_and_writing() {
    // 正好 MAX_FRAME（kind 1 字节 + payload）：能写也能读。
    let biggest = Frame::Input(vec![b'x'; MAX_FRAME as usize - 1]);
    let mut buf = Vec::new();
    write_frame(&mut buf, &biggest).unwrap();
    assert_eq!(read_frame(&mut Cursor::new(buf)).unwrap(), biggest);

    // 多一个字节：写不出去，并且一个字节都没写。
    let mut buf = Vec::new();
    let err = write_frame(&mut buf, &Frame::Input(vec![b'x'; MAX_FRAME as usize])).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    assert!(buf.is_empty());

    // 对端硬发过来也读不进来。
    let mut buf = (MAX_FRAME + 1).to_le_bytes().to_vec();
    buf.push(0x01);
    assert!(
        matches!(read_frame(&mut Cursor::new(buf)), Err(ProtocolError::TooLarge(n)) if n == MAX_FRAME + 1)
    );
}

#[test]
fn unknown_kinds_are_skipped_and_the_stream_stays_in_sync() {
    let mut buf = vec![4, 0, 0, 0, 0x7f, 1, 2, 3];
    buf.extend_from_slice(&[3, 0, 0, 0, 0xf0, 9, 9]);
    write_frame(&mut buf, &Frame::Bye).unwrap();
    let mut r = Cursor::new(buf);
    assert_eq!(read_frame(&mut r).unwrap(), Frame::Unknown(0x7f));
    assert_eq!(read_frame(&mut r).unwrap(), Frame::Unknown(0xf0));
    assert_eq!(read_frame(&mut r).unwrap(), Frame::Bye);
}

#[test]
fn malformed_payload_is_rejected() {
    // Resize 少一个字节。
    let buf = vec![4, 0, 0, 0, 0x02, 9, 0, 9];
    assert!(matches!(
        read_frame(&mut Cursor::new(buf)),
        Err(ProtocolError::Malformed(0x02))
    ));
    // Bye 多一个字节。
    let buf = vec![2, 0, 0, 0, 0x04, 0];
    assert!(matches!(
        read_frame(&mut Cursor::new(buf)),
        Err(ProtocolError::Malformed(0x04))
    ));
    // Hello 的 exited 标志只能是 0 或 1。
    let mut hello = Frame::Hello {
        version: 0,
        root_pid: 1,
        cols: 1,
        rows: 1,
        output_start: 0,
        output_end: 0,
        exited: None,
    }
    .encode();
    hello[5 + 26] = 2;
    assert!(matches!(
        read_frame(&mut Cursor::new(hello)),
        Err(ProtocolError::Malformed(0x81))
    ));
    // 长度为 0 的帧连 kind 都没有。
    let buf = vec![0, 0, 0, 0];
    assert!(matches!(
        read_frame(&mut Cursor::new(buf)),
        Err(ProtocolError::Malformed(0))
    ));
}

#[test]
fn truncated_stream_is_io_error() {
    let buf = vec![9, 0, 0, 0, 0x82, 1];
    assert!(matches!(
        read_frame(&mut Cursor::new(buf)),
        Err(ProtocolError::Io(_))
    ));
}

#[test]
fn negotiate_picks_the_highest_common_version() {
    assert_eq!(
        negotiate(PROTOCOL_VERSION, PROTOCOL_VERSION),
        Some(PROTOCOL_VERSION)
    );
    assert_eq!(
        negotiate(MIN_PROTOCOL_VERSION, u16::MAX),
        Some(PROTOCOL_VERSION)
    );
    assert_eq!(negotiate(PROTOCOL_VERSION + 1, PROTOCOL_VERSION + 5), None);
    assert_eq!(negotiate(3, 2), None);
}
