// Windows 的发布版是窗口程序：双击打开时不先弹一个控制台窗口（调试版留着，看得到日志）。
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Berth 窗口（S1b）：连 daemon，侧栏 + 选中 pane 的画布。`--smoke`：画出一个 pane 后退出。

use std::process::ExitCode;
use std::time::Duration;

use berth_app::{app, smoke};
use berth_shell::types::{SlotId, WindowSpec};

fn main() -> ExitCode {
    let smoke = std::env::args().any(|a| a == "--smoke");
    if smoke {
        smoke::isolate();
    }
    log_to_file(smoke);
    if smoke {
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
            title_bar: title_bar(),
        },
        app::setup,
    )
}

/// 日志写进数据目录的 `logs/berth-app.log`（从程序坞、开始菜单打开时没有终端），panic 写 `crash-berth-app.log`。
/// 设了 RUST_LOG 时照它，并且照旧打到终端（开发时看）；冒烟也打到终端（CI 的输出里看得到）。
fn log_to_file(smoke: bool) {
    let data_dir = berth_client::paths::Paths::from_env().data_dir;
    berth_client::crash::install("berth-app", &data_dir);
    let mut b = env_logger::Builder::from_env(
        // wgpu 的警告可能每帧一条：只记错误。
        env_logger::Env::default()
            .default_filter_or("warn,berth_app=info,wgpu_core=error,wgpu_hal=error,naga=error"),
    );
    if !smoke
        && std::env::var_os("RUST_LOG").is_none()
        && let Some(file) = berth_client::crash::open_log(&data_dir, "berth-app.log")
    {
        b.target(env_logger::Target::Pipe(Box::new(file)));
    }
    b.init();
}

/// 主窗口的标题栏样式：照配置的 `[appearance]`（改了要重开 Berth）。
fn title_bar() -> berth_theme::form::TitleBar {
    let config = berth_client::config::default_path()
        .and_then(|p| berth_client::config::load(&p).0)
        .unwrap_or_default();
    let themes = berth_client::config::themes_dir();
    berth_theme::resolve(
        &config.appearance,
        themes.as_deref(),
        berth_theme::Os::current(),
    )
    .0
    .form
    .title_bar
}
