//! 链接判定（程序输出里的地址）：任意字符串不 panic；判成「直接开」的一定是 http(s)、没有控制字符。
#![no_main]

use berth_ui_model::links::{Verdict, judge};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let uri = String::from_utf8_lossy(data);
    if let Verdict::Open = judge(&uri) {
        let lower = uri.to_ascii_lowercase();
        assert!(
            lower.starts_with("http://") || lower.starts_with("https://"),
            "{uri:?}"
        );
        assert!(!uri.chars().any(char::is_control), "{uri:?}");
    }
});
