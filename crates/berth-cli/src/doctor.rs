//! `berth doctor`（商业计划 C3）：汇总版本、配置、daemon、skill、窗口的 GPU、崩溃记录与最近的错误。
//! `--save 文件` 另外带上几份日志的末尾，写成一个文本文件；主目录与用户名换掉，发不发由用户决定。
//! 只读：不拉起 daemon，不改任何文件（除了 `--save` 写的那个）。

use berth_i18n::tr;
use std::path::{Path, PathBuf};

use berth_client::client::Client;
use berth_client::paths::Paths;
use term_proto::msg::ClientKind;

use crate::commands::Fail;

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

fn yes_no(b: bool) -> &'static str {
    if b { tr!("是") } else { tr!("否") }
}

/// 文件的最后 `n` 行（读不了就空）。
fn tail(path: &Path, n: usize) -> Vec<String> {
    let text = std::fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..]
        .iter()
        .map(|l| l.to_string())
        .collect()
}

/// 崩溃记录：(文件名, 几次, 最近一次的 Unix 秒)。
fn crashes(logs: &Path) -> Vec<(String, usize, u64)> {
    let mut out = Vec::new();
    let Ok(dir) = std::fs::read_dir(logs) else {
        return out;
    };
    for e in dir.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.starts_with("crash-") {
            continue;
        }
        let text = std::fs::read_to_string(e.path()).unwrap_or_default();
        let stamps: Vec<u64> = text
            .lines()
            .filter_map(|l| l.strip_prefix("=== "))
            .filter_map(|l| l.split(' ').next()?.parse().ok())
            .collect();
        if let Some(last) = stamps.iter().max() {
            out.push((name, stamps.len(), *last));
        }
    }
    out.sort();
    out
}

/// 多久以前（给人看）。
fn ago(then: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let s = now.saturating_sub(then);
    match s {
        0..3600 => tr!("{n} 分钟前", n = s / 60),
        3600..86400 => tr!("{n} 小时前", n = s / 3600),
        _ => tr!("{n} 天前", n = s / 86400),
    }
}

/// 主目录换成 `~`，用户名换成 `<user>`（诊断包要给别人看）。
pub fn redact(text: &str, home: Option<&Path>, user: Option<&str>) -> String {
    let mut out = text.to_string();
    if let Some(h) = home
        .map(|h| h.display().to_string())
        .filter(|h| h.len() > 1)
    {
        out = out.replace(&h, "~");
    }
    if let Some(u) = user.filter(|u| u.len() >= 3) {
        out = out.replace(u, "<user>");
    }
    out
}

fn report(paths: &Paths) -> String {
    let mut r = Vec::new();
    // 按显示宽度对齐（中文一个字占两格）。
    let mut line = |k: &str, v: String| {
        let width: usize = k
            .chars()
            .map(|c| usize::from(term_core::unicode::width::char_width(c)))
            .sum();
        r.push(format!(
            "{k}{} {v}",
            " ".repeat(14usize.saturating_sub(width))
        ));
    };
    line(
        "berth",
        format!(
            "{} ({}-{})",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH
        ),
    );
    let config_path = berth_client::config::default_path();
    let (config, warnings) = match &config_path {
        Some(p) if p.exists() => berth_client::config::load(p),
        _ => (Some(berth_client::config::Config::default()), Vec::new()),
    };
    line(
        tr!("配置文件"),
        match &config_path {
            Some(p) if p.exists() => p.display().to_string(),
            Some(p) => tr!("{p}（还没有，用默认值）", p = p.display()),
            None => tr!("找不到主目录").into(),
        },
    );
    for w in &warnings {
        line("", format!("! {w}"));
    }
    line(tr!("数据目录"), paths.data_dir.display().to_string());
    match Client::connect(paths, ClientKind::Cli) {
        Ok(c) => line(
            "daemon",
            tr!(
                "在运行，{n} 个 pane（instance {i}）",
                n = c.snapshot().panes.len(),
                i = c.snapshot().instance
            ),
        ),
        Err(_) => line("daemon", tr!("没在运行").into()),
    }
    if let Some(c) = &config {
        line(tr!("界面语言"), c.language.clone());
        line(tr!("shell 集成"), yes_no(c.shell_integration).into());
        line(tr!("通知命令"), yes_no(!c.notify_command.is_empty()).into());
        line(tr!("查新版本"), yes_no(c.update_check).into());
        line(tr!("改过的快捷键"), c.keys.len().to_string());
    }
    let skill = home().map(|h| h.join(".claude/skills/berth/SKILL.md"));
    line(
        "skill",
        yes_no(skill.as_ref().is_some_and(|p| p.exists())).into(),
    );
    let logs = berth_client::crash::logs_dir(&paths.data_dir);
    let gpu = tail(&logs.join("berth-app.log"), 2000)
        .into_iter()
        .rev()
        .find_map(|l| l.split_once("gpu ").map(|(_, g)| g.to_string()));
    line(
        tr!("窗口的 GPU"),
        gpu.unwrap_or_else(|| tr!("（窗口还没记过）").into()),
    );
    let crashed = crashes(&logs);
    if crashed.is_empty() {
        line(tr!("崩溃记录"), tr!("没有").into());
    }
    for (name, n, last) in &crashed {
        line(
            tr!("崩溃记录"),
            tr!(
                "{name}：{n} 次，最近一次 {ago}",
                name = name,
                n = n,
                ago = ago(*last)
            ),
        );
    }
    let errors: Vec<String> = tail(&logs.join("berthd.log"), 2000)
        .into_iter()
        .filter(|l| l.contains(" ERROR ") || l.contains(" WARN "))
        .collect();
    let recent = &errors[errors.len().saturating_sub(5)..];
    line(
        tr!("最近的错误"),
        if recent.is_empty() {
            tr!("没有").into()
        } else {
            String::new()
        },
    );
    for e in recent {
        line("", e.clone());
    }
    r.join("\n")
}

/// 诊断包：报告，加上几份日志的末尾。
fn bundle(paths: &Paths) -> String {
    let logs = berth_client::crash::logs_dir(&paths.data_dir);
    let mut out = report(paths);
    for (name, n) in [
        ("berthd.log", 300),
        ("berth-app.log", 300),
        ("crash-berth-app.log", 200),
        ("crash-berthd.log", 200),
        ("crash-berth-pty.log", 200),
    ] {
        let lines = tail(&logs.join(name), n);
        if !lines.is_empty() {
            out.push_str(&format!("\n\n----- {name} -----\n{}", lines.join("\n")));
        }
    }
    out.push('\n');
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .ok();
    redact(&out, home().as_deref(), user.as_deref())
}

pub fn run(paths: &Paths, save: Option<PathBuf>) -> Result<(), Fail> {
    match save {
        None => println!("{}", report(paths)),
        Some(file) => {
            std::fs::write(&file, bundle(paths))
                .map_err(|e| Fail::new(format!("{}: {e}", file.display())))?;
            println!(
                "{}",
                tr!(
                    "诊断包写到了 {file}。主目录和用户名已经换掉；发给别人之前打开看一眼，里面有日志里的命令和路径。",
                    file = file.display()
                )
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_and_user_are_redacted() {
        let text = "open /home/alice/x failed; alice did it";
        let out = redact(text, Some(Path::new("/home/alice")), Some("alice"));
        assert_eq!(out, "open ~/x failed; <user> did it");
    }

    #[test]
    fn crashes_are_counted() {
        let dir = std::env::temp_dir().join(format!("berth-doctor-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("crash-berthd.log"),
            "=== 100 berthd 0.1\nboom\n=== 200 berthd 0.1\nboom\n",
        )
        .unwrap();
        std::fs::write(dir.join("berthd.log"), "x\n").unwrap();
        assert_eq!(crashes(&dir), vec![("crash-berthd.log".into(), 2, 200)]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
