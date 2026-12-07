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

fn main() -> ExitCode {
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
