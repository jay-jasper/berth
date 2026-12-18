//! Berth 窗口（S1b）：连 daemon，侧栏 + 选中 pane 的画布。`--smoke`：画出一个 pane 后退出。

use std::process::ExitCode;
use std::time::Duration;

use berth_app::{app, smoke};
use berth_shell::types::{SlotId, WindowSpec};

/// 标题里的名字来自命令行：控制字符去掉，太长截断。
fn berth_app_clean(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(40).collect()
}

fn main() -> ExitCode {
    env_logger::init();
    if std::env::args().any(|a| a == "--smoke") {
        smoke::isolate();
        // 主窗口与冒烟开的第二个窗口（S1b 计划 4）。
        let mut slots = vec![SlotId(1), SlotId(2)];
        if cfg!(unix) {
            slots.push(smoke::IMAGE);
        }
        smoke::start_watchdog(&slots, Duration::from_secs(30));
    }
    berth_shell::nsh::run(
        WindowSpec {
            // 远端窗口（S6e）：标题写明是哪台机器。
            title: match app::remote_arg() {
                Some(name) => format!("Berth — {}", berth_app_clean(&name)),
                None => "Berth".into(),
            },
            size_pt: (1200, 800),
        },
        app::setup,
    )
}
