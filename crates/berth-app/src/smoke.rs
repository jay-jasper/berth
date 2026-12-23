//! `--smoke` 看门狗：所有 slot 都至少上屏过一帧就以 0 退出，超时以 1 退出。

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use berth_shell::nsh::post_ui;
use berth_shell::types::SlotId;

/// 不是真的 slot：画出过一张终端图片（Windows 上 daemon 不开图片，不等它）。
pub const IMAGE: SlotId = SlotId(31);
/// 分出来的一栏（它的 slot 号超出位图）画出来过。
pub const SPLIT: SlotId = SlotId(30);
/// 不是真的 slot：那一栏收起之后，第一栏变宽了。
pub const COLLAPSED: SlotId = SlotId(29);

static PRESENTED: AtomicU32 = AtomicU32::new(0);
/// 冒烟的 pane 已经关掉、daemon 已经要求退出。
static CLEANED: AtomicBool = AtomicBool::new(false);

/// 冒烟用自己的 daemon：在临时目录下（路径要短：macOS 的 socket 路径上限 104 字节），
/// 绝不碰用户正在用的 daemon 与 pane。只在启动任何线程之前调用。
pub fn isolate() {
    let dir = std::env::temp_dir().join(format!("bs{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    // SAFETY: main 里、启动任何线程之前调用，没有并发读环境变量的线程。
    unsafe {
        std::env::set_var("BERTH_RUN_DIR", dir.join("r"));
        std::env::set_var("BERTH_DATA_DIR", dir.join("d"));
        // 不读用户的配置。
        std::env::set_var("BERTH_CONFIG", dir.join("config.toml"));
        std::env::remove_var("BERTH_NO_AUTOSTART");
        // CI 的 Windows 运行机不允许脱离作业对象；冒烟的 daemon 本来就随冒烟结束。
        std::env::set_var("BERTH_ALLOW_NO_BREAKAWAY", "1");
    }
    // 冒烟也走隐藏系统标题栏、浮起的造型、窗口半透明（不支持的平台照 1.0）：三个平台都要能开出窗口（界面改版 spec §5.3、§5.9）。
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(
        dir.join("config.toml"),
        "[appearance]\ntheme = \"晚霞\"\nform = \"floating\"\ntitle_bar = \"unified\"\nwindow_opacity = 0.9\n",
    );
}

fn isolated_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("BERTH_RUN_DIR")
        .map(std::path::PathBuf::from)
        .and_then(|r| r.parent().map(|p| p.to_path_buf()))
}

/// UI 线程上的清理做完了（`app::smoke_cleanup` 调用）。
pub fn cleaned() {
    CLEANED.store(true, Ordering::Relaxed);
}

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
    let bit = if slot.0 < 32 { slot.0 } else { SPLIT.0 };
    PRESENTED.fetch_or(1 << bit, Ordering::Relaxed);
}

pub fn seen(slot: SlotId) -> bool {
    all_presented(PRESENTED.load(Ordering::Relaxed), &[slot])
}

/// 冒烟只报告结果：刷新输出后立即结束进程，不跑退出处理函数。
/// 在 Linux 上，从看门狗线程调用 `std::process::exit` 会在主线程仍在用 GTK / Mesa 时执行它们的析构，
/// CI 上观察到偶发的段错误（输出 `smoke ok` 之后退出码 139）。
fn finish(code: i32) -> ! {
    use std::io::Write;
    if let Some(dir) = isolated_dir() {
        let _ = std::fs::remove_dir_all(dir);
    }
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
    post_ui(Box::new(crate::app::smoke_cleanup));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !CLEANED.load(Ordering::Relaxed) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    // 给 daemon 时间退出。
    std::thread::sleep(Duration::from_millis(500));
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
