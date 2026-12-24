//! agent 的 hook 载荷（pane 里的程序发来的 JSON）：任意事件名、任意载荷解析不 panic。
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let (event, payload) = text.split_once('\n').unwrap_or(("PreToolUse", &text));
    let _ = berthd::feed::parse(event, payload);
});
