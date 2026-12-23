//! 崩溃记录（商业计划 C3）：panic 写进数据目录的 `logs/crash-<进程>.log`，从程序坞、开始菜单打开的窗口没有
//! 终端，不写就丢了。`berth doctor` 列出这些文件。只记 panic 的位置、消息与调用栈，不记屏幕内容。

use std::io::Write;
use std::path::{Path, PathBuf};

/// 超过这个大小先挪成 `.1` 再写（只留一份旧的）。
const ROTATE_BYTES: u64 = 1024 * 1024;

pub fn logs_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("logs")
}

/// `logs/<name>`，追加打开；大了先挪成 `.1`。
pub fn open_log(data_dir: &Path, name: &str) -> Option<std::fs::File> {
    let dir = logs_dir(data_dir);
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(name);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > ROTATE_BYTES) {
        let _ = std::fs::rename(&path, path.with_extension("log.1"));
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()
}

/// 装 panic 钩子：先照旧打印（有终端时看得到），再追加到 `logs/crash-<process>.log`。
pub fn install(process: &'static str, data_dir: &Path) {
    let data_dir = data_dir.to_path_buf();
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        let Some(mut file) = open_log(&data_dir, &format!("crash-{process}.log")) else {
            return;
        };
        // 一次写完：几个线程同时 panic 时记录不会交错。
        let _ = file.write_all(entry(process, &info.to_string()).as_bytes());
    }));
}

/// 一条记录：时间（Unix 秒）、进程、版本、系统、panic 的话、调用栈。
fn entry(process: &str, what: &str) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let thread = std::thread::current();
    format!(
        "=== {now} {process} {} {}-{} thread={}\n{what}\n{}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        thread.name().unwrap_or("?"),
        std::backtrace::Backtrace::force_capture(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_is_written_down() {
        let dir = std::env::temp_dir().join(format!("berth-crash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut f = open_log(&dir, "crash-test.log").unwrap();
        write!(f, "{}", entry("test", "boom at x.rs:1")).unwrap();
        let text = std::fs::read_to_string(logs_dir(&dir).join("crash-test.log")).unwrap();
        assert!(text.starts_with("=== ") && text.contains(" test ") && text.contains("boom"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
