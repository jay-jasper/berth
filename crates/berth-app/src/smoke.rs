//! `--smoke` 看门狗：所有 slot 都至少上屏过一帧就以 0 退出，超时以 1 退出。

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use berth_shell::types::SlotId;

static PRESENTED: AtomicU32 = AtomicU32::new(0);

/// slot 的位图（slot 号即位号，必须小于 32）。
pub fn mask(slots: &[SlotId]) -> u32 {
    slots.iter().fold(0, |m, s| m | (1 << s.0))
}

pub fn all_presented(bits: u32, slots: &[SlotId]) -> bool {
    let want = mask(slots);
    bits & want == want
}

/// 记录该 slot 至少成功上屏过一帧。
pub fn presented(slot: SlotId) {
    PRESENTED.fetch_or(1 << slot.0, Ordering::Relaxed);
}

pub fn start_watchdog(slots: &[SlotId], timeout: Duration) {
    let slots = slots.to_vec();
    std::thread::spawn(move || {
        let start = Instant::now();
        loop {
            let bits = PRESENTED.load(Ordering::Relaxed);
            if all_presented(bits, &slots) {
                println!("berth: smoke ok");
                std::process::exit(0);
            }
            if start.elapsed() > timeout {
                println!("berth: smoke timeout; presented={bits:#b}");
                std::process::exit(1);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
}
