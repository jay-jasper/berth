//! Claude agent teams 的 tmux shim（规格 2026-12-21）：`berth claude-teams` 启动 Claude，
//! PATH 上的假 `tmux` 调 `berth tmux …`，把 teammate 用到的那部分 tmux 命令翻成 Berth 的 pane 操作。

use berth_i18n::tr;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};

use berth_client::ids::{TMUX_SHIM, from_tmux_pane, tmux_pane};
use berth_client::paths::Paths;
use term_proto::msg::command_envelope::Command;
use term_proto::msg::{ClosePane, EnvVar, NewPane, PaneState, RespawnPane, SetTitle, pane_input};

use crate::commands::{Fail, connect, reply};

const SESSION: &str = "berth";

/// `berth claude-teams [args…]`：设好假的 tmux 环境，换成 `claude args…`。
pub fn claude_teams(args: Vec<OsString>, paths: &Paths) -> Result<(), Fail> {
    let leader = std::env::var("BERTH_PANE_ID")
        .ok()
        .filter(|id| tmux_pane(id).is_some())
        .ok_or_else(|| Fail::new(tr!("berth claude-teams 只能在 Berth 的 pane 里运行")))?;
    if cfg!(windows) {
        return Err(Fail::new(tr!(
            "Windows 上不支持：Claude 的 tmux 模式本身不支持 Windows"
        )));
    }
    let io = |what: &str, e: std::io::Error| Fail::new(tr!("{what}：{e}", what = what, e = e));
    // 假 tmux：每次覆盖，berth 换了位置也跟得上。
    let bin = paths.data_dir.join(TMUX_SHIM);
    std::fs::create_dir_all(&bin).map_err(|e| io(tr!("建 tmux shim 目录"), e))?;
    let exe = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|e| io(tr!("找 berth 自己"), e))?;
    let script = tr!(
        "#!/bin/sh\n# berth 的 tmux shim（berth claude-teams）\nexec {v} tmux \"$@\"\n",
        v = sh_quote(&exe.to_string_lossy())
    );
    write_executable(&bin.join("tmux"), &script).map_err(|e| io(tr!("写 tmux shim"), e))?;
    // 这个 leader 的「window」：开出来的 pane 一行一个。
    let state_dir = paths.run_dir.join(TMUX_SHIM);
    std::fs::create_dir_all(&state_dir).map_err(|e| io(tr!("建状态目录"), e))?;
    let state = state_dir.join(&leader);
    std::fs::write(&state, "").map_err(|e| io(tr!("写状态文件"), e))?;

    let mut path = vec![bin];
    path.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let path = std::env::join_paths(path).map_err(|e| Fail::new(tr!("PATH：{e}", e = e)))?;
    let mut cmd = std::process::Command::new("claude");
    cmd.args(args)
        .env("PATH", path)
        .env(
            "TMUX",
            format!("{},{},0", state.display(), std::process::id()),
        )
        .env("TMUX_PANE", tmux_pane(&leader).expect("checked"))
        .env("CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS", "1");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let e = cmd.exec();
        Err(Fail::new(tr!("启动 claude：{e}", e = e)))
    }
    #[cfg(not(unix))]
    {
        let _ = cmd;
        unreachable!("rejected above")
    }
}

fn write_executable(path: &Path, text: &str) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, text)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(tmp, path)
}

fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `berth tmux …`：假 tmux 的入口。每次调用记一行日志（不记参数值：里面有用户的提示词）。
pub fn run(args: Vec<String>, paths: &Paths) -> Result<(), Fail> {
    let result = dispatch(&args, paths);
    log(paths, &args, result.is_ok());
    result
}

/// 日志里的样子：命令名与选项字母（值、按键内容都不记）。
fn shape(args: &[String]) -> (String, String) {
    let Ok(global) = Opts::parse(args, "LSfc") else {
        return (String::new(), String::new());
    };
    let Some((cmd, rest)) = global.rest.split_first() else {
        return (String::new(), letters(&global));
    };
    // 各命令带值的选项不全一样：取不冲突的那些。只影响记下哪些字母，值不会被记。
    let opts = Opts::parse(rest, "tcFneNTbE").ok();
    (cmd.clone(), opts.map(|o| letters(&o)).unwrap_or_default())
}

fn letters(o: &Opts) -> String {
    let l: String = o
        .flags
        .iter()
        .map(|(c, _)| *c)
        .filter(char::is_ascii_alphabetic)
        .collect();
    if l.is_empty() { l } else { format!("-{l}") }
}

fn log(paths: &Paths, args: &[String], ok: bool) {
    let (cmd, shape) = shape(args);
    let when = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let line = format!(
        "{when} {cmd} {shape} {}\n",
        if ok { "ok" } else { "FAILED" }
    );
    let dir = paths.data_dir.join("logs");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("tmux-shim.log"))
    {
        let _ = f.write_all(line.as_bytes());
    }
}

/// 解析出来的选项：`-x` 开关与带值的选项按出现顺序排。
struct Opts {
    flags: Vec<(char, Option<String>)>,
    rest: Vec<String>,
}

impl Opts {
    /// `with_value`：带值的选项字母。遇到第一个不是选项的参数（或 `--`）停。
    fn parse(args: &[String], with_value: &str) -> Result<Opts, Fail> {
        let mut flags = Vec::new();
        let mut i = 0;
        while i < args.len() {
            let a = &args[i];
            if a == "--" {
                i += 1;
                break;
            }
            if !a.starts_with('-') || a.len() < 2 {
                break;
            }
            let chars: Vec<char> = a[1..].chars().collect();
            for (k, &c) in chars.iter().enumerate() {
                if with_value.contains(c) {
                    let inline: String = chars[k + 1..].iter().collect();
                    let value = if !inline.is_empty() {
                        inline
                    } else {
                        i += 1;
                        args.get(i)
                            .cloned()
                            .ok_or_else(|| Fail::usage(tr!("-{c} 需要一个值", c = c)))?
                    };
                    flags.push((c, Some(value)));
                    break;
                }
                flags.push((c, None));
            }
            i += 1;
        }
        Ok(Opts {
            flags,
            rest: args[i..].to_vec(),
        })
    }

    fn has(&self, c: char) -> bool {
        self.flags.iter().any(|(f, _)| *f == c)
    }

    fn value(&self, c: char) -> Option<&str> {
        self.flags
            .iter()
            .rev()
            .find(|(f, _)| *f == c)
            .and_then(|(_, v)| v.as_deref())
    }

    fn values(&self, c: char) -> impl Iterator<Item = &str> {
        self.flags
            .iter()
            .filter(move |(f, _)| *f == c)
            .filter_map(|(_, v)| v.as_deref())
    }
}

/// 调用者所在的 teams：状态文件、leader、调用者自己的 pane。
struct Ctx {
    state: PathBuf,
    leader: String,
    me: String,
}

/// 是不是在 `berth claude-teams` 里。
pub fn in_teams() -> bool {
    Ctx::from_env().is_ok()
}

impl Ctx {
    fn from_env() -> Result<Ctx, Fail> {
        let tmux = std::env::var("TMUX").unwrap_or_default();
        let state = PathBuf::from(tmux.split(',').next().unwrap_or_default());
        let marked = state
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n == TMUX_SHIM);
        let leader = state
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|_| marked)
            .ok_or_else(|| Fail::new(tr!("不在 berth claude-teams 里：TMUX 不是 Berth 设的")))?;
        let me = std::env::var("TMUX_PANE")
            .ok()
            .and_then(|t| from_tmux_pane(&t))
            .or_else(|| std::env::var("BERTH_PANE_ID").ok())
            .unwrap_or_else(|| leader.clone());
        Ok(Ctx { state, leader, me })
    }

    /// leader 的「window」：leader 在前，然后是开出来的，滤掉已经没了的。
    fn window<'a>(&self, panes: &'a [PaneState]) -> Vec<&'a PaneState> {
        let listed = std::fs::read_to_string(&self.state).unwrap_or_default();
        let mut ids = vec![self.leader.as_str()];
        ids.extend(listed.lines().filter(|l| !l.is_empty()));
        let mut out: Vec<&PaneState> = Vec::new();
        for id in ids {
            if let Some(p) = panes.iter().find(|p| p.id == id)
                && !out.iter().any(|q| q.id == p.id)
            {
                out.push(p);
            }
        }
        out
    }

    fn remember(&self, id: &str) -> Result<(), Fail> {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.state)
            .map_err(|e| Fail::new(tr!("状态文件：{e}", e = e)))?;
        f.write_all(format!("{id}\n").as_bytes())
            .map_err(|e| Fail::new(tr!("状态文件：{e}", e = e)))
    }

    /// `-t` 的目标：`%n`、`会话:@1.%n`、`会话:窗口.序号`、只写会话或窗口（= leader）、不写（= 自己）。
    fn target(&self, t: Option<&str>, panes: &[PaneState]) -> Result<String, Fail> {
        let t = t.unwrap_or("").trim_start_matches('=');
        let not_found = || Fail::new(format!("can't find pane: {t}"));
        if t.is_empty() {
            return Ok(self.me.clone());
        }
        if let Some(at) = t.find('%') {
            return from_tmux_pane(&t[at..])
                .filter(|id| panes.iter().any(|p| &p.id == id))
                .ok_or_else(not_found);
        }
        match t.rsplit_once('.') {
            Some((_, idx)) => {
                let i: usize = idx.parse().map_err(|_| not_found())?;
                let window = self.window(panes);
                window.get(i).map(|p| p.id.clone()).ok_or_else(not_found)
            }
            None => Ok(self.leader.clone()),
        }
    }
}

fn pane<'a>(panes: &'a [PaneState], id: &str) -> Result<&'a PaneState, Fail> {
    panes
        .iter()
        .find(|p| p.id == id)
        .ok_or_else(|| Fail::new(format!("can't find pane: {id}")))
}

/// 展开 tmux 的格式：`#{变量}` 与几个单字母简写；不认识的变量展开成空。
fn expand(fmt: &str, p: &PaneState, index: usize, count: usize, active: bool) -> String {
    let var = |name: &str| -> String {
        match name {
            "pane_id" => tmux_pane(&p.id).unwrap_or_default(),
            "pane_title" => {
                if p.name.is_empty() {
                    p.title.clone()
                } else {
                    p.name.clone()
                }
            }
            "pane_current_path" | "pane_start_path" => p.cwd.clone(),
            "pane_width" => p.cols.to_string(),
            "pane_height" => p.rows.to_string(),
            "pane_left" | "pane_top" => "0".into(),
            "pane_index" => index.to_string(),
            "pane_dead" => if p.alive { "0" } else { "1" }.into(),
            "pane_active" => if active { "1" } else { "0" }.into(),
            "window_id" => "@1".into(),
            "window_index" => "1".into(),
            "window_name" | "session_name" => SESSION.into(),
            "window_panes" => count.to_string(),
            "allow-passthrough" | "focus-events" => "off".into(),
            _ => String::new(),
        }
    };
    let mut out = String::new();
    let mut rest = fmt;
    while let Some(at) = rest.find('#') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        if let Some(body) = after.strip_prefix('{')
            && let Some(end) = body.find('}')
        {
            out.push_str(&var(&body[..end]));
            rest = &body[end + 1..];
            continue;
        }
        let short = match after.chars().next() {
            Some('D') => Some("pane_id"),
            Some('P') => Some("pane_index"),
            Some('S') => Some("session_name"),
            Some('T') => Some("pane_title"),
            Some('I') => Some("window_index"),
            Some('W') => Some("window_name"),
            Some('#') => {
                out.push('#');
                rest = &after[1..];
                continue;
            }
            _ => None,
        };
        match short {
            Some(name) => {
                out.push_str(&var(name));
                rest = &after[1..];
            }
            None => {
                out.push('#');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// tmux 按 pane 打印一行：带上它在 window 里的序号。
fn line_for(ctx: &Ctx, panes: &[PaneState], id: &str, fmt: &str) -> Result<String, Fail> {
    let window = ctx.window(panes);
    let index = window.iter().position(|p| p.id == id).unwrap_or(0);
    Ok(expand(
        fmt,
        pane(panes, id)?,
        index,
        window.len(),
        id == ctx.me,
    ))
}

/// tmux 的键名翻成字节；不认识的原样当文字。
fn key_bytes(key: &str) -> Vec<u8> {
    let named: Option<&[u8]> = match key {
        "Enter" | "C-m" | "KPEnter" => Some(b"\r"),
        "Escape" | "C-[" => Some(b"\x1b"),
        "Tab" | "C-i" => Some(b"\t"),
        "BSpace" => Some(b"\x7f"),
        "Space" => Some(b" "),
        "Up" => Some(b"\x1b[A"),
        "Down" => Some(b"\x1b[B"),
        "Right" => Some(b"\x1b[C"),
        "Left" => Some(b"\x1b[D"),
        "Home" => Some(b"\x1b[H"),
        "End" => Some(b"\x1b[F"),
        "C-Space" | "C-@" => Some(b"\0"),
        _ => None,
    };
    if let Some(b) = named {
        return b.to_vec();
    }
    if let Some(c) = key.strip_prefix("C-").filter(|c| c.len() == 1)
        && let Some(ch) = c.chars().next().filter(char::is_ascii_alphabetic)
    {
        return vec![(ch.to_ascii_lowercase() as u8) & 0x1f];
    }
    if let Some(rest) = key.strip_prefix("M-").filter(|r| !r.is_empty()) {
        let mut b = vec![0x1b];
        b.extend(key_bytes(rest));
        return b;
    }
    key.as_bytes().to_vec()
}

/// 命令：同 tmux，只有一个参数时交给 shell 解释，几个参数时原样当 argv。空 = 默认 shell。
fn shell_argv(rest: &[String]) -> Vec<String> {
    if rest.len() != 1 {
        return rest.to_vec();
    }
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/sh".into());
    vec![shell, "-c".into(), rest[0].clone()]
}

fn env_with(extra: impl Iterator<Item = String>) -> Vec<EnvVar> {
    let mut env: Vec<(String, String)> = std::env::vars().collect();
    for kv in extra {
        if let Some((k, v)) = kv.split_once('=') {
            env.retain(|(ek, _)| ek != k);
            env.push((k.into(), v.into()));
        }
    }
    env.into_iter()
        .map(|(k, v)| EnvVar {
            key: k.into_bytes(),
            value: v.into_bytes(),
        })
        .collect()
}

fn dispatch(args: &[String], paths: &Paths) -> Result<(), Fail> {
    // 全局选项：-L / -S / -f 带值，其余开关忽略。
    let global = Opts::parse(args, "LSfc")?;
    if global.has('V') {
        println!("tmux 3.4");
        return Ok(());
    }
    let Some((name, args)) = global.rest.split_first() else {
        return Err(Fail::new(tr!("berth 的 tmux shim 不支持没有命令的调用")));
    };
    let ctx = Ctx::from_env()?;
    match name.as_str() {
        "display-message" | "display" => {
            let o = Opts::parse(args, "tcFd")?;
            if !o.has('p') {
                return Ok(());
            }
            let fmt = o
                .value('F')
                .map_or_else(|| o.rest.join(" "), str::to_string);
            let c = connect(paths)?;
            let panes = &c.snapshot().panes;
            let id = ctx.target(o.value('t'), panes)?;
            println!("{}", line_for(&ctx, panes, &id, &fmt)?);
            Ok(())
        }
        "split-window" | "splitw" | "new-window" | "neww" => {
            let o = Opts::parse(args, "tclFnep")?;
            let mut c = connect(paths)?;
            let panes = c.snapshot().panes.clone();
            let near = ctx.target(o.value('t'), &panes)?;
            let base = pane(&panes, &near)?;
            let cwd = match o.value('c') {
                Some(d) => d.to_string(),
                None => base.cwd.clone(),
            };
            let id = reply(c.command(Command::NewPane(NewPane {
                argv: shell_argv(&o.rest),
                cwd,
                cols: base.cols,
                rows: base.rows,
                env: env_with(o.values('e').map(str::to_string)),
                // `near` = 用那个 pane 的当前目录，会盖掉 `cwd`：给了 -c 就不能带。
                near: match o.has('c') {
                    true => String::new(),
                    false => near,
                },
                ..Default::default()
            }))?)?;
            ctx.remember(&id)?;
            if let Some(n) = o.value('n') {
                reply(c.command(Command::SetTitle(SetTitle {
                    pane: id.clone(),
                    title: n.to_string(),
                }))?)?;
            }
            if o.has('P') {
                let fmt = o
                    .value('F')
                    .unwrap_or("#{session_name}:#{window_index}.#{pane_index}");
                let c = connect(paths)?;
                println!("{}", line_for(&ctx, &c.snapshot().panes, &id, fmt)?);
            }
            Ok(())
        }
        "send-keys" | "send" => {
            let o = Opts::parse(args, "tNc")?;
            let mut c = connect(paths)?;
            let id = ctx.target(o.value('t'), &c.snapshot().panes.clone())?;
            let mut once = Vec::new();
            for k in &o.rest {
                match o.has('l') {
                    true => once.extend_from_slice(k.as_bytes()),
                    false => once.extend(key_bytes(k)),
                }
            }
            let times: usize = o.value('N').map_or(Ok(1), str::parse).unwrap_or(1);
            let bytes = once.repeat(times.min(1000));
            c.input(&id, pane_input::Event::Raw(bytes))?;
            // 等 daemon 处理完再退出：一次往返。
            c.capture(&id, 1)?;
            Ok(())
        }
        "capture-pane" | "capturep" => {
            let o = Opts::parse(args, "tSEb")?;
            let mut c = connect(paths)?;
            let panes = c.snapshot().panes.clone();
            let id = ctx.target(o.value('t'), &panes)?;
            let rows = panes.iter().find(|p| p.id == id).map_or(0, |p| p.rows);
            let text = c.capture_with(&id, history_lines(o.value('S'), rows), true)?;
            let text = end_at(text, o.value('E'), o.value('S'), rows);
            if o.has('p') {
                println!("{text}");
            }
            Ok(())
        }
        "kill-pane" | "killp" => {
            let o = Opts::parse(args, "t")?;
            if o.has('a') {
                return Err(Fail::new(tr!("berth 的 tmux shim 不支持 kill-pane -a")));
            }
            let mut c = connect(paths)?;
            let id = ctx.target(o.value('t'), &c.snapshot().panes.clone())?;
            reply(c.command(Command::ClosePane(ClosePane {
                pane: id,
                ..Default::default()
            }))?)?;
            Ok(())
        }
        "select-pane" | "selectp" => {
            let o = Opts::parse(args, "tTP")?;
            let Some(title) = o.value('T') else {
                return Ok(());
            };
            let mut c = connect(paths)?;
            let id = ctx.target(o.value('t'), &c.snapshot().panes.clone())?;
            reply(c.command(Command::SetTitle(SetTitle {
                pane: id,
                title: title.chars().filter(|c| !c.is_control()).take(80).collect(),
            }))?)?;
            Ok(())
        }
        "list-panes" | "lsp" => {
            let o = Opts::parse(args, "tFf")?;
            let fmt = o
                .value('F')
                .unwrap_or("#{pane_index}: [#{pane_width}x#{pane_height}] #{pane_id}");
            let c = connect(paths)?;
            let panes = &c.snapshot().panes;
            let window = ctx.window(panes);
            for (i, p) in window.iter().enumerate() {
                println!("{}", expand(fmt, p, i, window.len(), p.id == ctx.me));
            }
            Ok(())
        }
        "list-windows" | "lsw" => {
            let o = Opts::parse(args, "tFf")?;
            let fmt = o.value('F').unwrap_or("#{window_index}: #{window_name}");
            let c = connect(paths)?;
            let panes = &c.snapshot().panes;
            println!("{}", line_for(&ctx, panes, &ctx.leader, fmt)?);
            Ok(())
        }
        "has-session" | "has" => {
            let o = Opts::parse(args, "t")?;
            let t = o.value('t').unwrap_or("").trim_start_matches('=');
            let session = t.split([':', '.']).next().unwrap_or("");
            match session.is_empty() || session == SESSION {
                true => Ok(()),
                false => Err(Fail::new(format!("can't find session: {t}"))),
            }
        }
        "respawn-pane" | "respawnp" => {
            let o = Opts::parse(args, "tce")?;
            let mut c = connect(paths)?;
            let id = ctx.target(o.value('t'), &c.snapshot().panes.clone())?;
            reply(c.command(Command::RespawnPane(RespawnPane {
                pane: id,
                argv: shell_argv(&o.rest),
                cwd: o.value('c').unwrap_or("").to_string(),
                env: env_with(o.values('e').map(str::to_string)),
                kill: o.has('k'),
            }))?)?;
            Ok(())
        }
        "show-options" | "show" | "show-window-options" | "showw" => {
            let o = Opts::parse(args, "t")?;
            if o.rest.first().map(String::as_str) == Some("default-shell") {
                let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
                match o.has('v') {
                    true => println!("{shell}"),
                    false => println!("default-shell {shell}"),
                }
            }
            Ok(())
        }
        // Berth 的窗口一次显示一个 pane：布局、大小、样式都没有对应的东西。
        "set-option" | "set" | "set-window-option" | "setw" | "select-layout" | "selectl"
        | "resize-pane" | "resizep" | "set-hook" | "rename-window" | "renamew"
        | "select-window" | "selectw" | "refresh-client" | "refresh" => Ok(()),
        other => Err(Fail::new(tr!(
            "berth 的 tmux shim 不支持 {other}",
            other = other
        ))),
    }
}

/// `capture-pane -S`：负数 = 往历史里多取这么多行，`-` = 历史的开头；不给或非负 = 只要屏幕（0）。
/// 返回给 daemon 的「最后多少行」（0 = 当前屏幕）。
fn history_lines(start: Option<&str>, rows: u32) -> u32 {
    match start {
        Some("-") => u32::MAX,
        Some(s) => match s.parse::<i64>() {
            Ok(n) if n < 0 => rows.saturating_add(u32::try_from(-n).unwrap_or(u32::MAX)),
            _ => 0,
        },
        None => 0,
    }
}

/// `-S` 非负（从屏幕第几行开始）与 `-E`（到屏幕第几行，负数在历史里）：按行号裁。行号以屏幕第一行为 0。
/// 抓的时候要了屏幕末尾的空行（`keep_blank`），最后 `rows` 行就是屏幕；旧 daemon 会去掉它们，那时屏幕没满的行号会偏。
fn end_at(text: String, end: Option<&str>, start: Option<&str>, rows: u32) -> String {
    // 不用 lines()：它会吞掉最后一个空行。
    let lines: Vec<&str> = text.split('\n').collect();
    // 第一行在 tmux 行号里是几：只要屏幕时是 0，带历史时是 -(历史行数)。
    let history = lines.len() as i64 - i64::from(rows).min(lines.len() as i64);
    let first = if history_lines(start, rows) == 0 {
        0
    } else {
        -history
    };
    let from = match start.and_then(|s| s.parse::<i64>().ok()) {
        Some(n) => n,
        None => first,
    };
    let to = match end {
        Some("-") | None => i64::MAX,
        Some(e) => e.parse::<i64>().unwrap_or(i64::MAX),
    };
    lines
        .iter()
        .enumerate()
        .filter(|(i, _)| {
            let n = first + *i as i64;
            n >= from && n <= to
        })
        .map(|(_, l)| *l)
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    #[test]
    fn capture_ranges_follow_tmux_line_numbers() {
        use super::{end_at, history_lines};
        assert_eq!(history_lines(None, 30), 0);
        assert_eq!(history_lines(Some("0"), 30), 0);
        assert_eq!(history_lines(Some("-100"), 30), 130);
        assert_eq!(history_lines(Some("-"), 30), u32::MAX);
        // 屏幕 3 行（c d e），历史 2 行（a b）。
        let t = || "a\nb\nc\nd\ne".to_string();
        assert_eq!(end_at(t(), None, Some("-2"), 3), "a\nb\nc\nd\ne");
        assert_eq!(end_at(t(), Some("-1"), Some("-2"), 3), "a\nb");
        assert_eq!(end_at(t(), Some("0"), Some("-1"), 3), "b\nc");
        assert_eq!(end_at("c\nd\ne".into(), Some("1"), Some("1"), 3), "d");
        assert_eq!(end_at("c\nd\ne".into(), None, None, 3), "c\nd\ne");
        // 屏幕末尾两行空（daemon 带上了）：历史 2 行的行号照样对。
        let blank = || "a\nb\nc\n\n".to_string();
        assert_eq!(end_at(blank(), Some("0"), Some("-1"), 3), "b\nc");
        assert_eq!(end_at(blank(), Some("-1"), Some("-2"), 3), "a\nb");
    }

    use super::*;

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn options_parse_like_getopt() {
        let o = Opts::parse(
            &strings(&[
                "-hdP",
                "-F#{pane_id}",
                "-t",
                "%1",
                "-e",
                "A=1",
                "-eB=2",
                "echo",
                "-x",
            ]),
            "tFe",
        )
        .unwrap();
        assert!(o.has('h') && o.has('d') && o.has('P') && !o.has('v'));
        assert_eq!(o.value('F'), Some("#{pane_id}"));
        assert_eq!(o.value('t'), Some("%1"));
        assert_eq!(o.values('e').collect::<Vec<_>>(), ["A=1", "B=2"]);
        assert_eq!(o.rest, ["echo", "-x"]);
        let o = Opts::parse(&strings(&["-l", "--", "-not-a-flag"]), "t").unwrap();
        assert!(o.has('l'));
        assert_eq!(o.rest, ["-not-a-flag"]);
        assert!(Opts::parse(&strings(&["-t"]), "t").is_err());
    }

    fn state(id: &str) -> PaneState {
        PaneState {
            id: id.into(),
            cwd: "/w".into(),
            cols: 100,
            rows: 30,
            title: "prog".into(),
            alive: true,
            ..Default::default()
        }
    }

    #[test]
    fn formats_expand_known_variables() {
        let p = state("00000001");
        assert_eq!(
            expand("#{session_name}:#{window_id}.#{pane_id}", &p, 0, 1, true),
            "berth:@1.%1"
        );
        assert_eq!(
            expand(
                "#{pane_index} #{pane_width}x#{pane_height} #T #{nope}|##",
                &p,
                2,
                3,
                false
            ),
            "2 100x30 prog |#"
        );
        let mut named = p.clone();
        named.name = "researcher".into();
        assert_eq!(expand("#{pane_title}", &named, 0, 1, false), "researcher");
        assert_eq!(expand("#{unterminated", &p, 0, 1, false), "#{unterminated");
    }

    #[test]
    fn key_names_become_bytes() {
        assert_eq!(key_bytes("Enter"), b"\r");
        assert_eq!(key_bytes("C-c"), [3]);
        assert_eq!(key_bytes("C-C"), [3]);
        assert_eq!(key_bytes("Escape"), [0x1b]);
        assert_eq!(key_bytes("hello world"), b"hello world");
        assert_eq!(key_bytes("C-"), b"C-");
        assert_eq!(key_bytes("M-x"), b"\x1bx");
        assert_eq!(key_bytes("C-Space"), [0]);
    }

    #[test]
    fn targets_resolve_within_the_window() {
        let dir = std::env::temp_dir().join(format!("berth-tmux-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(TMUX_SHIM)).unwrap();
        let ctx = Ctx {
            state: dir.join(TMUX_SHIM).join("00000001"),
            leader: "00000001".into(),
            me: "00000002".into(),
        };
        std::fs::write(&ctx.state, "00000002\n00000009\n00000003\n").unwrap();
        let panes = vec![state("00000001"), state("00000002"), state("00000003")];
        let t = |s: Option<&str>| ctx.target(s, &panes).ok();
        assert_eq!(t(None).as_deref(), Some("00000002"));
        assert_eq!(t(Some("%3")).as_deref(), Some("00000003"));
        assert_eq!(t(Some("berth:@1.%1")).as_deref(), Some("00000001"));
        assert_eq!(t(Some("berth:1.2")).as_deref(), Some("00000003"));
        assert_eq!(t(Some("berth")).as_deref(), Some("00000001"));
        assert_eq!(t(Some("%9")), None);
        assert_eq!(t(Some("berth:1.5")), None);
        // 没了的（00000009）不算在 window 里。
        assert_eq!(ctx.window(&panes).len(), 3);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn commands_get_a_shell() {
        assert!(shell_argv(&[]).is_empty());
        let argv = shell_argv(&strings(&["cd /w && claude"]));
        assert_eq!(argv[1..], ["-c", "cd /w && claude"]);
        assert_eq!(
            shell_argv(&strings(&["claude", "--x", "a b"])),
            ["claude", "--x", "a b"]
        );
    }

    #[test]
    fn the_log_shape_has_no_values() {
        let s = |v: &[&str]| shape(&strings(v));
        assert_eq!(
            s(&[
                "-L",
                "claude-swarm-1",
                "split-window",
                "-h",
                "-P",
                "-F",
                "#{pane_id}",
                "cmd"
            ]),
            ("split-window".to_string(), "-hPF".to_string())
        );
        assert_eq!(
            s(&["send-keys", "-t", "%1", "-l", "--", "-y"]),
            ("send-keys".to_string(), "-tl".to_string())
        );
        assert_eq!(s(&["-V"]), (String::new(), "-V".to_string()));
    }
}
