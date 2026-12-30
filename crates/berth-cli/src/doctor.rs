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

/// 文件的最后 `n` 行（读不了就空）。只读最后 256 KiB：daemon 的日志只在启动时轮换，可能很大。
fn tail(path: &Path, n: usize) -> Vec<String> {
    use std::io::{Read, Seek, SeekFrom};
    const MAX: u64 = 256 * 1024;
    let mut bytes = Vec::new();
    if let Ok(mut f) = std::fs::File::open(path) {
        let len = f.metadata().map_or(0, |m| m.len());
        let _ = f.seek(SeekFrom::Start(len.saturating_sub(MAX)));
        let _ = f.take(MAX).read_to_end(&mut bytes);
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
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
        // 只看现在的那份（`.log.1` 是轮换下来的旧记录）。
        if !name.starts_with("crash-") || !name.ends_with(".log") {
            continue;
        }
        let stamps: Vec<u64> = tail(&e.path(), usize::MAX)
            .iter()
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

/// 把 `needle` 换成 `with`，只换整段的：后面（用户名还有前面）不是字母、数字或 `also` 里的字符。
/// `/Users/al` 不吃掉 `/Users/alex`，用户名 `bob` 不改 `bobsled`。`ascii_case`：不分大小写（Windows）。
fn replace_whole(text: &str, needle: &str, with: &str, also: &str, ascii_case: bool) -> String {
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || also.contains(c));
    let (hay, pat) = match ascii_case {
        true => (text.to_ascii_lowercase(), needle.to_ascii_lowercase()),
        false => (text.to_string(), needle.to_string()),
    };
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (i, _) in hay.match_indices(&pat) {
        if i < last {
            continue;
        }
        let end = i + pat.len();
        // 路径以分隔符开头：前面是什么都行。
        let starts_clean = needle.starts_with(['/', '\\']) || !word(text[..i].chars().next_back());
        if starts_clean && !word(text[end..].chars().next()) {
            out.push_str(&text[last..i]);
            out.push_str(with);
            last = end;
        }
    }
    out.push_str(&text[last..]);
    out
}

/// 主目录换成 `~`，用户名换成 `<user>`（诊断包要给别人看）。主目录也试 `/` 与 `\` 两种写法。
pub fn redact(text: &str, home: Option<&Path>, user: Option<&str>) -> String {
    let windows = cfg!(windows);
    let mut out = text.to_string();
    if let Some(h) = home
        .map(|h| h.display().to_string())
        .filter(|h| h.len() > 1)
    {
        let h = h.trim_start_matches(r"\\?\");
        for form in [h.to_string(), h.replace('\\', "/"), h.replace('/', "\\")] {
            out = replace_whole(&out, &form, "~", "_-.", windows);
        }
    }
    if let Some(u) = user.filter(|u| u.chars().count() >= 2) {
        // 用户名连着 `-` 的（如 bob-laptop）也换。
        out = replace_whole(&out, u, "<user>", "_", windows);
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
    // daemon 卡住时不能跟着卡住。
    match Client::connect_within(paths, ClientKind::Cli, std::time::Duration::from_secs(2)) {
        Ok(mut c) => {
            line(
                "daemon",
                tr!(
                    "在运行，{n} 个 pane（instance {i}）",
                    n = c.snapshot().panes.len(),
                    i = c.snapshot().instance
                ),
            );
            if let Ok(term_proto::msg::response::Resp::Stats(s)) = c.request(
                term_proto::msg::request::Req::Stats(term_proto::msg::StatsRequest {}),
                std::time::Duration::from_secs(2),
            ) {
                for l in stats_text(&s).lines().skip(1) {
                    line("", l.trim().to_string());
                }
            }
        }
        Err(berth_client::client::ClientError::Connect(e))
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            line("daemon", tr!("没在运行").into())
        }
        Err(e) => line("daemon", tr!("连不上：{e}", e = e)),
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
        .find_map(|l| l.split_once("] gpu ").map(|(_, g)| g.to_string()));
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

/// 运行状况的文字（`berth daemon stats`、`doctor` 共用）。
pub fn stats_text(s: &term_proto::msg::StatsReply) -> String {
    let mib = |b: u64| b as f64 / (1024.0 * 1024.0);
    let history: u64 = s.pane_stats.iter().map(|p| p.history_bytes).sum();
    let mut out = format!(
        "berthd {} · {}\n",
        s.version,
        tr!("已运行 {n} 秒", n = s.uptime_s)
    );
    out += &format!(
        "  {}\n",
        tr!(
            "{p} 个 pane，{c} 个连接（{l} 个落后）",
            p = s.panes,
            c = s.conns,
            l = s.lagging_conns
        )
    );
    out += &format!(
        "  {}\n",
        tr!(
            "处理过 {h} 条消息，排着 {q} 条；最慢 {ms} ms（{k}）",
            h = s.handled,
            q = s.inbound_queue,
            ms = s.slowest_ms,
            k = if s.slowest_kind.is_empty() {
                "-"
            } else {
                s.slowest_kind.as_str()
            }
        )
    );
    out += &format!(
        "  {}\n",
        tr!(
            "上次存检查点 {ms} ms；历史共 {mb} MiB",
            ms = s.checkpoint_ms,
            mb = format!("{:.1}", mib(history))
        )
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_and_user_are_redacted() {
        let text = "open /home/alice/x failed; alice did it";
        let out = redact(text, Some(Path::new("/home/alice")), Some("alice"));
        assert_eq!(out, "open ~/x failed; <user> did it");
        // 只换整段的。
        let out = redact(
            "/home/al/x /home/alex/y bobsled bob-x bob",
            Some(Path::new("/home/al")),
            Some("bob"),
        );
        assert_eq!(out, "~/x /home/alex/y bobsled <user>-x <user>");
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
