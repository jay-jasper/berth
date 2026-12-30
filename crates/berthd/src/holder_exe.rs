//! 持有进程程序：按内容哈希复制到版本目录再启动（S1 规格 5.3）。老 pane 继续用老版本
//!（ADR-0009）；Windows 上运行中的程序不能覆盖，重新构建或安装不会因此失败。

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use berth_client::paths::fnv1a;

fn exe_name() -> &'static str {
    if cfg!(windows) {
        "berth-pty.exe"
    } else {
        "berth-pty"
    }
}

/// `BERTH_PTY_EXE` 优先，否则与当前可执行文件同目录的 `berth-pty`。
pub fn source() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("BERTH_PTY_EXE").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let path = exe.parent().unwrap_or(Path::new(".")).join(exe_name());
    if path.is_file() {
        Ok(path)
    } else {
        Err(format!(
            "{} not found next to {}",
            exe_name(),
            exe.display()
        ))
    }
}

pub fn install(src: &Path, data_dir: &Path) -> io::Result<PathBuf> {
    let bytes = std::fs::read(src)?;
    let dir = data_dir
        .join("holders")
        .join(format!("{:016x}", fnv1a(&bytes)));
    let dest = dir.join(exe_name());
    if std::fs::metadata(&dest).is_ok_and(|m| m.len() == bytes.len() as u64) {
        return Ok(dest);
    }
    std::fs::create_dir_all(&dir)?;
    // 同一进程里可能并发安装（两个 NewPane）：临时文件名带计数器，各写各的。
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{}.{}.{seq}.tmp", exe_name(), std::process::id()));
    std::fs::write(&tmp, &bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    match std::fs::rename(&tmp, &dest) {
        Ok(()) => Ok(dest),
        // 别人已经装好了同样的内容（Windows 上目标正在运行时不能覆盖）。
        Err(_) if std::fs::metadata(&dest).is_ok_and(|m| m.len() == bytes.len() as u64) => {
            let _ = std::fs::remove_file(&tmp);
            Ok(dest)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// 删掉 `holders/` 下别的版本（不是 `current` 所在的目录）。Unix 上删掉在跑的程序文件不影响那个进程；
/// Windows 上正在用的删不掉，留到下次。每次升级、开发构建都会多一份，不清会越攒越多。
pub fn prune(data_dir: &Path, current: &Path) {
    let keep = current.parent();
    let Ok(entries) = std::fs::read_dir(data_dir.join("holders")) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        if Some(path.as_path()) != keep && path.is_dir() {
            match std::fs::remove_dir_all(&path) {
                Ok(()) => log::info!("removed old holder {}", path.display()),
                Err(e) => log::debug!("{}: {e}", path.display()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 启动时清掉旧版本的持有进程程序：只留现在这一版（正在用的删不掉就算了）。
    #[test]
    fn old_versions_are_pruned() {
        let data = std::env::temp_dir().join(format!("berth-holders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let src = data.join("src-pty");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(&src, b"new version").unwrap();
        let old = data.join("holders").join("00000000000000aa");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join(exe_name()), b"old").unwrap();
        let current = install(&src, &data).unwrap();
        prune(&data, &current);
        assert!(current.exists());
        assert!(!old.exists());
        let _ = std::fs::remove_dir_all(&data);
    }
}
