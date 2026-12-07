//! 找 `berth-pty` 可执行文件与默认 shell。

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

fn exe_name() -> &'static str {
    if cfg!(windows) {
        "berth-pty.exe"
    } else {
        "berth-pty"
    }
}

/// 环境变量 `BERTH_PTY_EXE`；否则从当前可执行文件所在目录起逐级向上找。
pub fn holder_exe() -> Result<PathBuf, String> {
    let current = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    holder_exe_in(&current, std::env::var_os("BERTH_PTY_EXE").as_deref())
}

pub fn holder_exe_in(current_exe: &Path, env: Option<&OsStr>) -> Result<PathBuf, String> {
    if let Some(path) = env {
        return Ok(PathBuf::from(path));
    }
    // cargo 1.100 把测试二进制放在 target/<profile>/build/<pkg>/<hash>/out/ 下，
    // 所以沿着祖先目录逐级向上找（最多 6 级），而不只看同目录与上一级。
    let mut tried = Vec::new();
    for candidate in current_exe.ancestors().skip(1).take(6) {
        let path = candidate.join(exe_name());
        if path.is_file() {
            return Ok(path);
        }
        tried.push(path.display().to_string());
    }
    Err(format!(
        "{} not found (looked in {}); run `cargo build -p berth-pty` or set BERTH_PTY_EXE",
        exe_name(),
        tried.join(", ")
    ))
}

/// Unix：$SHELL，没有时 /bin/sh。Windows：%COMSPEC%，没有时 cmd.exe。
pub fn default_shell() -> Vec<OsString> {
    let var = if cfg!(windows) { "COMSPEC" } else { "SHELL" };
    let fallback = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
    vec![std::env::var_os(var).unwrap_or_else(|| fallback.into())]
}
