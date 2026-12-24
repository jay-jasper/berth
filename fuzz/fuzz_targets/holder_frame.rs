//! 持有进程协议（daemon 与 berth-pty 之间）：任意字节读帧不 panic。
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut r = std::io::Cursor::new(data);
    while berth_pty::protocol::read_frame(&mut r).is_ok() {}
});
