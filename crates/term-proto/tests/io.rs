use std::io::Cursor;
use term_proto::frame::{FrameError, encode_raw};
use term_proto::frame_msg::Frame;
use term_proto::io::{FrameStream, write_frame};
use term_proto::msg::{Ping, Pong};

#[test]
fn write_then_read_skips_unknown_kinds() {
    let mut buf = Vec::new();
    write_frame(&mut buf, &Frame::Ping(Ping { nonce: 1 })).unwrap();
    buf.extend(encode_raw(250, 0, b"future").unwrap());
    write_frame(&mut buf, &Frame::Pong(Pong { nonce: 2 })).unwrap();
    let mut s = FrameStream::new(Cursor::new(buf));
    assert_eq!(s.read().unwrap(), Some(Frame::Ping(Ping { nonce: 1 })));
    assert_eq!(s.read().unwrap(), Some(Frame::Pong(Pong { nonce: 2 })));
    assert_eq!(s.read().unwrap(), None);
}

#[test]
fn eof_inside_a_frame_is_an_error() {
    let mut buf = Vec::new();
    write_frame(&mut buf, &Frame::Ping(Ping { nonce: 1 })).unwrap();
    buf.truncate(buf.len() - 1);
    let mut s = FrameStream::new(Cursor::new(buf));
    assert!(matches!(s.read(), Err(FrameError::Decode(_))));
}
