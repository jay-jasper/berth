use term_proto::frame::{FrameError, FrameKind, FrameReader, MAX_FRAME, encode_raw};

#[test]
fn header_layout_is_len_kind_flags() {
    let bytes = encode_raw(FrameKind::Ping as u8, 0, &[0xAA, 0xBB]).unwrap();
    assert_eq!(bytes, vec![4, 0, 0, 0, 12, 0, 0xAA, 0xBB]);
}

#[test]
fn split_and_coalesced_frames() {
    let a = encode_raw(FrameKind::Ping as u8, 0, b"one").unwrap();
    let b = encode_raw(FrameKind::Bye as u8, 0, b"").unwrap();
    let c = encode_raw(FrameKind::Pong as u8, 0, b"three").unwrap();
    let all: Vec<u8> = [a, b, c].concat();
    let mut r = FrameReader::new();
    let mut got = Vec::new();
    for chunk in all.chunks(3) {
        r.push(chunk);
        while let Some(f) = r.next_frame().unwrap() {
            got.push((f.kind, f.payload));
        }
    }
    assert_eq!(
        got,
        vec![(12, b"one".to_vec()), (13, vec![]), (24, b"three".to_vec())]
    );
}

#[test]
fn oversized_length_is_rejected_before_allocating() {
    let mut r = FrameReader::new();
    r.push(&[0xFF, 0xFF, 0xFF, 0xFF]);
    assert!(matches!(
        r.next_frame(),
        Err(FrameError::TooLarge(0xFFFF_FFFF))
    ));
    assert!(matches!(
        encode_raw(0, 0, &vec![0; MAX_FRAME as usize]),
        Err(FrameError::TooLarge(_))
    ));
}

#[test]
fn length_too_short_for_header() {
    let mut r = FrameReader::new();
    r.push(&[1, 0, 0, 0, 12]);
    assert!(matches!(r.next_frame(), Err(FrameError::TooShort(1))));
}

#[test]
fn compressed_frames_are_rejected_in_s1() {
    let bytes = encode_raw(FrameKind::Ping as u8, 0x01, b"x").unwrap();
    let mut r = FrameReader::new();
    r.push(&bytes);
    assert!(matches!(r.next_frame(), Err(FrameError::Compressed)));
}

#[test]
fn unknown_kind_is_reported_not_fatal() {
    let mut bytes = encode_raw(200, 0, b"future").unwrap();
    bytes.extend(encode_raw(FrameKind::Ping as u8, 0, b"").unwrap());
    let mut r = FrameReader::new();
    r.push(&bytes);
    let f = r.next_frame().unwrap().unwrap();
    assert_eq!((f.kind, FrameKind::from_u8(f.kind)), (200, None));
    assert_eq!(r.next_frame().unwrap().unwrap().kind, 12);
}

#[test]
fn data_stream_kinds_are_marked() {
    assert!(FrameKind::PaneInput.is_data_stream());
    assert!(FrameKind::AttachOutput.is_data_stream());
    assert!(!FrameKind::Command.is_data_stream());
    assert!(!FrameKind::StatePatch.is_data_stream());
}
