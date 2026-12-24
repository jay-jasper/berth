//! 配置文件与仓库的 berth.toml（用户、仓库写的）：任意文字解析不 panic。
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = berth_client::config::parse(text);
        let _ = berthd::repoconf::parse(text);
    }
});
