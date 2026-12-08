//! pane 与 daemon 实例的 id。

use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Crockford base32 小写（去掉 i、l、o、u）。
const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

fn random_u64() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = std::hash::RandomState::new().build_hasher();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    h.write_u64(now);
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    h.write_u32(std::process::id());
    h.finish()
}

/// 8 个字符：短、可读、支持前缀匹配。
pub fn new_pane_id() -> String {
    let mut v = random_u64();
    (0..8)
        .map(|_| {
            let c = ALPHABET[(v & 31) as usize] as char;
            v >>= 5;
            c
        })
        .collect()
}

/// 每次 daemon 启动随机生成（docs/03 第 2 节的 `DaemonInstanceId`）。
pub fn new_instance_id() -> String {
    format!("{:016x}", random_u64())
}
