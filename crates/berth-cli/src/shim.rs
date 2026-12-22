//! `berth shim <agent> -- <args>`：Berth 的 pane 里 `claude` / `codex` 的包装脚本调用它（S2 规格 5.2）。
//! 找到真正的命令、决定是否注入 hook、合并用户的 `--settings`，然后执行它。

use berth_i18n::tr;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use serde_json::Value;

/// 非会话的子命令：不注入。
const CLAUDE_PASSTHROUGH: [&str; 8] = [
    "mcp",
    "update",
    "config",
    "doctor",
    "install",
    "migrate-installer",
    "setup-token",
    "plugin",
];
const CODEX_PASSTHROUGH: [&str; 7] = [
    "login",
    "logout",
    "mcp",
    "completion",
    "debug",
    "apply",
    "app-server",
];

/// shim 运行时的环境。
pub struct Env {
    pub no_hooks: bool,
    pub hooked: bool,
    pub shim_dir: Option<PathBuf>,
    pub berth: PathBuf,
    /// Codex 的配置文件（`$CODEX_HOME/config.toml` 或 `~/.codex/config.toml`）。
    pub codex_config: Option<PathBuf>,
}

impl Env {
    pub fn from_process() -> Env {
        let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
        Env {
            no_hooks: set("BERTH_NO_HOOKS"),
            hooked: set("BERTH_AGENT_HOOKED"),
            shim_dir: std::env::var_os("BERTH_SHIM_DIR")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from),
            berth: std::env::var_os("BERTH_CLI")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| std::env::current_exe().ok())
                .unwrap_or_else(|| PathBuf::from("berth")),
            codex_config: std::env::var_os("CODEX_HOME")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME")
                        .or_else(|| std::env::var_os("USERPROFILE"))
                        .filter(|v| !v.is_empty())
                        .map(|h| PathBuf::from(h).join(".codex"))
                })
                .map(|d| d.join("config.toml")),
        }
    }

    fn data_dir(&self) -> Option<&Path> {
        self.shim_dir.as_deref().and_then(Path::parent)
    }
}

#[derive(Debug, PartialEq)]
pub enum Plan {
    /// 原样执行。
    Passthrough,
    /// 用 `args` 执行并设 `BERTH_AGENT_HOOKED=1`；`write` 是要先写出的合并后的 settings。
    Inject {
        args: Vec<OsString>,
        write: Option<(PathBuf, Value)>,
    },
}

/// 用户的 `--settings X`（或 `--settings=X`）在 args 里的位置与值。
fn user_settings(args: &[OsString]) -> Option<(usize, usize, OsString)> {
    for (i, a) in args.iter().enumerate() {
        let s = a.to_string_lossy();
        if s == "--settings" {
            return args.get(i + 1).map(|v| (i, 2, v.clone()));
        }
        if let Some(v) = s.strip_prefix("--settings=") {
            return Some((i, 1, OsString::from(v)));
        }
    }
    None
}

/// 用户的 settings（文件路径或 JSON 文本）与 Berth 的合并：同名事件里用户的 hook 在前。
fn merge(user: &OsStr, berth: &Value) -> Option<Value> {
    let text = match std::fs::read_to_string(user) {
        Ok(t) => t,
        Err(_) => user.to_string_lossy().into_owned(),
    };
    let mut merged: Value = serde_json::from_str(&text).ok()?;
    let obj = merged.as_object_mut()?;
    let hooks = obj
        .entry("hooks")
        .or_insert_with(|| Value::Object(serde_json::Map::new()))
        .as_object_mut()?;
    for (event, list) in berth.get("hooks")?.as_object()? {
        let slot = hooks
            .entry(event.clone())
            .or_insert_with(|| Value::Array(Vec::new()));
        if let (Some(dst), Some(src)) = (slot.as_array_mut(), list.as_array()) {
            dst.extend(src.iter().cloned());
        }
    }
    Some(merged)
}

/// 用户已经给 Codex 设了 `notify`（配置文件顶层，或命令行 `-c notify=…`）：不覆盖它。
fn codex_has_notify(args: &[OsString], config: Option<&Path>) -> bool {
    let is_notify = |s: &str| {
        s.trim_start()
            .strip_prefix("notify")
            .is_some_and(|r| r.trim_start().starts_with('='))
    };
    let mut it = args.iter().map(|a| a.to_string_lossy());
    while let Some(a) = it.next() {
        if a == "-c" || a == "--config" {
            if it.next().is_some_and(|v| is_notify(&v)) {
                return true;
            }
        } else if let Some(v) = a.strip_prefix("--config=").or_else(|| a.strip_prefix("-c"))
            && is_notify(v)
        {
            return true;
        }
    }
    let Some(text) = config.and_then(|c| std::fs::read_to_string(c).ok()) else {
        return false;
    };
    // 只看第一个 [段落] 之前的顶层键。
    text.lines()
        .take_while(|l| !l.trim_start().starts_with('['))
        .any(is_notify)
}

fn toml_string(p: &Path) -> String {
    let s = p.to_string_lossy();
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

pub fn plan(agent: &str, args: &[OsString], env: &Env) -> Plan {
    if env.no_hooks || env.hooked {
        return Plan::Passthrough;
    }
    let Some(data_dir) = env.data_dir() else {
        return Plan::Passthrough;
    };
    let first = args.first().map(|a| a.to_string_lossy().into_owned());
    let skip: &[&str] = match agent {
        "claude" => &CLAUDE_PASSTHROUGH,
        "codex" => &CODEX_PASSTHROUGH,
        _ => return Plan::Passthrough,
    };
    if first.as_deref().is_some_and(|f| skip.contains(&f)) {
        return Plan::Passthrough;
    }
    match agent {
        "claude" => {
            let settings = data_dir.join("hooks").join("claude-settings.json");
            let berth_settings: Option<Value> = std::fs::read_to_string(&settings)
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok());
            if let Some((at, len, user)) = user_settings(args)
                && let Some(merged) = berth_settings.as_ref().and_then(|b| merge(&user, b))
            {
                let file = data_dir
                    .join("hooks")
                    .join(format!("merged-{}.json", std::process::id()));
                let mut rest = args.to_vec();
                rest.drain(at..at + len);
                let mut out = vec![OsString::from("--settings"), file.clone().into_os_string()];
                out.extend(rest);
                return Plan::Inject {
                    args: out,
                    write: Some((file, merged)),
                };
            }
            let mut out = vec![OsString::from("--settings"), settings.into_os_string()];
            out.extend(args.iter().cloned());
            Plan::Inject {
                args: out,
                write: None,
            }
        }
        _ if codex_has_notify(args, env.codex_config.as_deref()) => {
            // 用户自己的 notify 照常工作；这时 Codex 的状态靠 OSC 9 兜底（规格 5.1）。
            Plan::Passthrough
        }
        _ => {
            // Codex：只用 notify（不加 --enable hooks / --dangerously-bypass-hook-trust，规格 5.2）。
            let notify = format!(
                "notify=[{},\"hook\",\"notify\",\"--agent\",\"codex\"]",
                toml_string(&env.berth)
            );
            let mut out = vec![OsString::from("-c"), OsString::from(notify)];
            out.extend(args.iter().cloned());
            Plan::Inject {
                args: out,
                write: None,
            }
        }
    }
}

fn same_dir(a: &Path, b: &Path) -> bool {
    a == b
        || match (a.canonicalize(), b.canonicalize()) {
            (Ok(x), Ok(y)) => x == y,
            _ => false,
        }
}

#[cfg(unix)]
fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// 是 Berth 生成的包装脚本（含标记行，与 berthd::shims::SHIM_MARKER 一致）。
fn is_berth_shim(p: &Path) -> bool {
    use std::io::Read;
    let mut head = [0u8; 512];
    let Ok(n) = std::fs::File::open(p).and_then(|mut f| f.read(&mut head)) else {
        return false;
    };
    String::from_utf8_lossy(&head[..n])
        .lines()
        .any(|l| matches!(l.trim(), "# berth-shim" | "rem berth-shim"))
}

/// 在 `path`（PATH 的值）里找 `name`，跳过 shim 目录与任何 Berth 的包装脚本（防止自己调用自己）。
pub fn find_real(name: &str, path: &OsStr, shim_dir: Option<&Path>) -> Option<PathBuf> {
    for dir in std::env::split_paths(path) {
        if shim_dir.is_some_and(|s| same_dir(&dir, s)) {
            continue;
        }
        #[cfg(unix)]
        {
            let p = dir.join(name);
            if is_executable(&p) && !is_berth_shim(&p) {
                return Some(p);
            }
        }
        #[cfg(windows)]
        {
            let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
            for ext in exts.split(';').filter(|e| !e.is_empty()) {
                let p = dir.join(format!("{name}{}", ext.to_ascii_lowercase()));
                if p.is_file() && !is_berth_shim(&p) {
                    return Some(p);
                }
            }
        }
    }
    None
}

/// 执行。返回退出码（Unix 上成功时不返回：进程被替换）。
pub fn run(agent: &str, args: Vec<OsString>) -> i32 {
    let env = Env::from_process();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let Some(real) = find_real(agent, &path, env.shim_dir.as_deref()) else {
        eprintln!(
            "{}",
            tr!(
                "berth: 找不到 {agent}（PATH 里除了 Berth 的包装脚本没有它）",
                agent = agent
            )
        );
        return 127;
    };
    let mut cmd = std::process::Command::new(&real);
    match plan(agent, &args, &env) {
        Plan::Passthrough => {
            cmd.args(&args);
        }
        Plan::Inject { args, write } => {
            if let Some((file, value)) = write
                && let Ok(bytes) = serde_json::to_vec_pretty(&value)
                && std::fs::write(&file, bytes).is_err()
            {
                eprintln!("{}", tr!("berth: 写不了 {file}", file = file.display()));
            }
            cmd.args(&args).env("BERTH_AGENT_HOOKED", "1");
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = cmd.exec();
        eprintln!("berth: {}: {err}", real.display());
        126
    }
    #[cfg(windows)]
    match cmd.status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("berth: {}: {e}", real.display());
            126
        }
    }
}
