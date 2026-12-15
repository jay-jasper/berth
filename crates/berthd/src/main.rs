//! `berthd [--foreground]`：Berth 的 daemon。脱离调用方的拉起方式由 `berth` 命令负责（S1 计划 4）。

use std::process::ExitCode;

use berthd::paths::Paths;
use berthd::server::{DaemonError, ServeOptions, serve};

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") || args.iter().any(|a| a != "--foreground") {
        eprintln!("usage: berthd [--foreground]");
        return ExitCode::from(2);
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("berthd: {e}");
            return ExitCode::from(1);
        }
    };
    let options = ServeOptions {
        config: berth_client::config::default_path(),
        ..ServeOptions::default()
    };
    match runtime.block_on(serve(Paths::from_env(), options)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(DaemonError::AlreadyRunning) => {
            eprintln!("berthd 已在运行");
            ExitCode::from(3)
        }
        Err(e @ DaemonError::Crashed(_)) => {
            eprintln!("berthd: {e}");
            ExitCode::from(4)
        }
        Err(e) => {
            eprintln!("berthd: {e}");
            ExitCode::from(1)
        }
    }
}
