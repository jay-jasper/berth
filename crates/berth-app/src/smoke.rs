//! `--smoke` 看门狗：所有 slot 都至少上屏过一帧就以 0 退出，超时以 1 退出。

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use berth_shell::nsh::post_ui;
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

/// 冒烟只报告结果：刷新输出后立即结束进程，不跑退出处理函数。
/// 在 Linux 上，从看门狗线程调用 `std::process::exit` 会在主线程仍在用 GTK / Mesa 时执行它们的析构，
/// CI 上观察到偶发的段错误（输出 `smoke ok` 之后退出码 139）。
fn finish(code: i32) -> ! {
    use std::io::Write;
    let _ = std::io::stdout().flush();
    #[cfg(unix)]
    // SAFETY: _exit 立即终止进程，不访问任何 Rust 状态。
    unsafe {
        libc::_exit(code)
    }
    #[cfg(not(unix))]
    std::process::exit(code)
}

/// 冒烟开的 shell 不留下：在 UI 线程上结束它们再退出；UI 线程卡住时 5 秒后直接退出。
fn end(code: i32) -> ! {
    post_ui(Box::new(move || {
        crate::spike::shutdown_sessions();
        // 连接还开着时持有进程才能把 Exited 送出去，送出后它立即结束（否则会等 10 分钟）。
        std::thread::sleep(Duration::from_millis(300));
        finish(code);
    }));
    std::thread::sleep(Duration::from_secs(5));
    finish(code)
}

pub fn start_watchdog(slots: &[SlotId], timeout: Duration) {
    let slots = slots.to_vec();
    std::thread::spawn(move || {
        let start = Instant::now();
        loop {
            let bits = PRESENTED.load(Ordering::Relaxed);
            if all_presented(bits, &slots) {
                println!("berth: smoke ok");
                end(0);
            }
            if start.elapsed() > timeout {
                println!("berth: smoke timeout; presented={bits:#b}");
                end(1);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
}
