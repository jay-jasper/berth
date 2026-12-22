// Windows 的发布版是窗口程序：双击打开时不先弹一个控制台窗口（调试版留着，看得到日志）。
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Berth 窗口（S1b）：连 daemon，侧栏 + 选中 pane 的画布。`--smoke`：画出一个 pane 后退出。

use std::process::ExitCode;
use std::time::Duration;

use berth_app::{app, smoke};
use berth_shell::types::{SlotId, WindowSpec};

fn main() -> ExitCode {
    env_logger::init();
    if std::env::args().any(|a| a == "--smoke") {
        smoke::isolate();
        // 主窗口与冒烟开的第二个窗口（S1b 计划 4）；分出来的一栏、收起之后（分屏）。
        let mut slots = vec![SlotId(1), SlotId(2), smoke::SPLIT, smoke::COLLAPSED];
        if cfg!(unix) {
            slots.push(smoke::IMAGE);
        }
        smoke::start_watchdog(&slots, Duration::from_secs(30));
    }
    berth_shell::nsh::run(
        WindowSpec {
            // 远端窗口（S6e）：标题写明是哪台机器。
            title: match app::remote_arg() {
                Some(_) => app::window_title(),
                None => "Berth".into(),
            },
            size_pt: (1200, 800),
        },
        app::setup,
    )
}
