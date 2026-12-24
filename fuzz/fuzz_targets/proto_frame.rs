//! 协议帧（窗口、命令行、远端发给 daemon 的）：任意字节、任意切分，解析不 panic、不卡住。
#![no_main]

use libfuzzer_sys::fuzz_target;
use term_proto::frame::FrameReader;
use term_proto::frame_msg::Frame;

fuzz_target!(|data: &[u8]| {
    let mut r = FrameReader::new();
    // 前一个字节决定怎么切块：解析不能因为切法不同而出事。
    let split = data.first().map_or(1, |b| usize::from(*b % 17) + 1);
    for chunk in data.chunks(split) {
        r.push(chunk);
        while let Ok(Some(raw)) = r.next_frame() {
            let _ = Frame::decode(&raw);
        }
    }
});
