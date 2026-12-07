//! Berth 的 spike 客户端：侧栏占位 + 两栏纯色画布（计划 2）。`--smoke`：两栏都上屏后退出。

use std::process::ExitCode;
use std::time::Duration;

use berth_app::{smoke, spike};
use berth_shell::types::{SlotId, WindowSpec};

fn main() -> ExitCode {
    env_logger::init();
    if std::env::args().any(|a| a == "--smoke") {
        smoke::start_watchdog(&[SlotId(1), SlotId(2)], Duration::from_secs(30));
    }
    berth_shell::nsh::run(
        WindowSpec {
            title: "Berth spike".into(),
            size_pt: (1200, 800),
        },
        spike::setup,
    )
}
