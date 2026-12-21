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

/// tmux shim（`berth claude-teams`）的状态目录名：在 run_dir 下，`TMUX` 的第一段指向这里面的文件。
pub const TMUX_SHIM: &str = "tmux-shim";

/// pane id 对应的 tmux 编号 `%<n>`：8 个 base32 字符就是一个 40 位的数，一一对应。
pub fn tmux_pane(id: &str) -> Option<String> {
    if id.len() != 8 {
        return None;
    }
    let mut n = 0u64;
    for b in id.bytes() {
        n = n * 32 + ALPHABET.iter().position(|&c| c == b)? as u64;
    }
    Some(format!("%{n}"))
}

/// `%<n>` 还原成 pane id。
pub fn from_tmux_pane(s: &str) -> Option<String> {
    let mut n: u64 = s.strip_prefix('%')?.parse().ok()?;
    if n >= 1 << 40 {
        return None;
    }
    let mut out = [0u8; 8];
    for slot in out.iter_mut().rev() {
        *slot = ALPHABET[(n & 31) as usize];
        n >>= 5;
    }
    String::from_utf8(out.to_vec()).ok()
}

/// 每次 daemon 启动随机生成（docs/03 第 2 节的 `DaemonInstanceId`）。
pub fn new_instance_id() -> String {
    format!("{:016x}", random_u64())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tmux_numbers_round_trip() {
        for _ in 0..100 {
            let id = new_pane_id();
            let t = tmux_pane(&id).unwrap();
            assert_eq!(from_tmux_pane(&t).as_deref(), Some(id.as_str()));
        }
        assert_eq!(tmux_pane("00000001").as_deref(), Some("%1"));
        assert_eq!(from_tmux_pane("%1").as_deref(), Some("00000001"));
        assert_eq!(tmux_pane("short"), None);
        assert_eq!(tmux_pane("0000000i"), None);
        assert_eq!(from_tmux_pane("%1099511627776"), None);
        assert_eq!(from_tmux_pane("1"), None);
    }
}
