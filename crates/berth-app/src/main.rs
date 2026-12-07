//! Berth 的 spike 客户端（计划 2 Task 1：nsh 空窗口）。

use std::process::ExitCode;

use nsh_core::element::desktop::window;
use nsh_core::prelude::*;

#[cfg(target_os = "linux")]
use nsh_platform_linux as platform;
#[cfg(target_os = "macos")]
use nsh_platform_macos as platform;
#[cfg(target_os = "windows")]
use nsh_platform_windows as platform;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
compile_error!("berth-app runs on macOS, Windows and Linux");

/// 根组件：nsh 的宿主窗口不会自己显示，必须声明主窗口（docs/06 核对表「主窗口显示」）。
#[component]
pub fn App() -> impl IntoElement {
    window().id("main").title("Berth spike").content(|| {
        view()
            .flex_1()
            .flex_row()
            .child(view().w(px(200.0)).bg(rgb(0xeeeeee)).child(text("Berth")))
            .child(view().flex_1())
    })
}

fn main() -> ExitCode {
    let code = platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<App>()),
        platform::AppOptions {
            title: "Berth spike".into(),
            app_id: "dev.berth.spike".into(),
            size: (1200, 800),
            ..Default::default()
        },
    );
    exit_code(code)
}

#[cfg(not(target_os = "linux"))]
fn exit_code(code: ExitCode) -> ExitCode {
    code
}

#[cfg(target_os = "linux")]
fn exit_code(code: platform::gtk4::glib::ExitCode) -> ExitCode {
    if code == platform::gtk4::glib::ExitCode::SUCCESS {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
