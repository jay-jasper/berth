//! berth-pty 可执行文件：`berth-pty --socket S`，启动规格从标准输入读取（见 `spawn.rs`）。
//! 启动结果在标准输出上报告一行：`ready`，或 `error: <原因>`。

use std::io::{Read, Write};
use std::process::ExitCode;

const USAGE: &str =
    "usage: berth-pty --socket S [--ring-bytes N] [--stall-timeout-ms N] [--exit-linger-ms N]
       (the spawn spec is read from stdin)";

fn report(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{}", line.replace(['\r', '\n'], " "));
    let _ = out.flush();
}

/// panic 写进数据目录的 `logs/crash-berth-pty.log`：标准错误接的是空设备，不写就丢了。
/// 持有进程装在 `<数据目录>/holders/<哈希>/berth-pty`（berthd 的 holder_exe）；别处跑的（测试）不写。
fn crash_log() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        let Some(data) = std::env::current_exe().ok().and_then(|e| {
            let holders = e.parent()?.parent()?;
            (holders.file_name()? == "holders").then(|| holders.parent().map(|d| d.join("logs")))?
        }) else {
            return;
        };
        let _ = std::fs::create_dir_all(&data);
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(data.join("crash-berth-pty.log"))
        {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            // 一次写完：几个持有进程同时 panic 时记录不会交错。
            let entry = format!(
                "=== {now} berth-pty {}\n{info}\n{}\n",
                env!("CARGO_PKG_VERSION"),
                std::backtrace::Backtrace::force_capture()
            );
            let _ = f.write_all(entry.as_bytes());
        }
    }));
}

fn main() -> ExitCode {
    crash_log();
    let (socket, options) = match berth_pty::holder::parse_args(std::env::args_os().skip(1)) {
        Ok(parsed) => parsed,
        Err(msg) => {
            eprintln!("berth-pty: {msg}\n{USAGE}");
            report(&format!("error: {msg}"));
            return ExitCode::from(2);
        }
    };
    let mut bytes = Vec::new();
    let spec = std::io::stdin()
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read the spawn spec from stdin: {e}"))
        .and_then(|_| berth_pty::spawn::decode_spec(&bytes));
    let spec = match spec {
        Ok(spec) => spec,
        Err(msg) => {
            report(&format!("error: {msg}"));
            return ExitCode::from(2);
        }
    };
    match berth_pty::holder::start(&spec, &socket, options) {
        Ok(holder) => {
            report("ready");
            holder.serve()
        }
        Err(e) => {
            report(&format!("error: {e}"));
            ExitCode::FAILURE
        }
    }
}
