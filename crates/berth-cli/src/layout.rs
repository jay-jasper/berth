//! `berth layout save/open/ls/rm`（规格 I）：把一个窗口的分栏与每一栏跑什么存成模板，到别的目录一键摆出来。
//! 模板是 `data_dir/layouts/<名字>.toml`，人能改。只存「是什么程序」：agent 存成 `claude`、`codex`，不存会话号；
//! shell 不写（用默认 shell）。目录在 `--dir` 底下时存成相对路径，同一个模板换个 worktree 也能用。

use berth_i18n::tr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use berth_client::paths::Paths;
use term_proto::msg::command_envelope::Command;
use term_proto::msg::{LayoutNode, NewPane, OpenLayout, PaneState, WindowLayout};

use crate::commands::{Fail, connect, reply};

/// 一个模板最多几栏、几层。
const MAX_PANES: usize = 32;
const MAX_DEPTH: usize = 8;
const SHELLS: [&str; 8] = ["sh", "bash", "zsh", "fish", "dash", "ksh", "nu", "pwsh"];

fn dir(paths: &Paths) -> PathBuf {
    paths.data_dir.join("layouts")
}

fn file(paths: &Paths, name: &str) -> Result<PathBuf, Fail> {
    let ok = !name.is_empty()
        && name.chars().count() <= 40
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_');
    match ok {
        true => Ok(dir(paths).join(format!("{name}.toml"))),
        false => Err(Fail::usage(tr!(
            "名字只能用字母、数字、- 和 _，最多 40 个字"
        ))),
    }
}

fn base(dir: Option<String>) -> Result<PathBuf, Fail> {
    let d = match dir {
        Some(d) => PathBuf::from(d),
        None => std::env::current_dir().map_err(|e| Fail::new(tr!("当前目录：{e}", e = e)))?,
    };
    std::path::absolute(&d).map_err(|e| Fail::usage(format!("{}: {e}", d.display())))
}

/// 一栏跑的是什么：agent 只记名字；shell 不记。
fn command(p: &PaneState) -> Option<Vec<String>> {
    if matches!(p.resume.as_str(), "claude" | "codex") {
        return Some(vec![p.resume.clone()]);
    }
    let first = p.argv.first()?;
    let name = first.rsplit(['/', '\\']).next().unwrap_or(first);
    let name = name.trim_start_matches('-').trim_end_matches(".exe");
    // 只带开关（`-l`、`-f`）的 shell 就是默认 shell；`sh -c …` 是在跑一条命令。
    let flags = p.argv[1..].iter().all(|a| a.starts_with('-') && a != "-c");
    let plain = SHELLS.contains(&name) && flags;
    (!plain).then(|| p.argv.clone())
}

/// 已经不在的 pane 略去（那一层只剩一个就收掉）；一个都不剩是 None。
fn save_node(n: &LayoutNode, panes: &[PaneState], base: &Path) -> Option<toml::Table> {
    let mut t = toml::Table::new();
    if n.size > 0 {
        t.insert("size".into(), i64::from(n.size).into());
    }
    if n.children.is_empty() {
        let p = panes.iter().find(|p| p.id == n.pane)?;
        if let Some(argv) = command(p) {
            t.insert("command".into(), argv.into());
        }
        let at = match p.now_in.is_empty() {
            true => &p.cwd,
            false => &p.now_in,
        };
        // 两边都规范化再比：macOS 上 /var 是 /private/var。
        let at_real = Path::new(at).canonicalize().unwrap_or_else(|_| at.into());
        let rel = at_real.strip_prefix(base).ok();
        let shown = rel.map_or(at.clone(), |r| match r.as_os_str().is_empty() {
            true => ".".into(),
            false => r.to_string_lossy().into_owned(),
        });
        t.insert("dir".into(), shown.into());
        return Some(t);
    }
    let mut kids: Vec<toml::Table> = n
        .children
        .iter()
        .filter_map(|c| save_node(c, panes, base))
        .collect();
    if kids.len() <= 1 {
        // 那一层只剩它：它占那一层原来的位置。
        let mut only = kids.pop()?;
        match n.size {
            0 => only.remove("size"),
            size => only.insert("size".into(), i64::from(size).into()),
        };
        return Some(only);
    }
    let split = if n.vertical { "down" } else { "right" };
    t.insert("split".into(), split.into());
    let kids: Vec<toml::Value> = kids.into_iter().map(toml::Value::Table).collect();
    t.insert("panes".into(), kids.into());
    Some(t)
}

/// 模板里的一栏或一层（读的时候先全部检查完，再开 pane）。
enum Node {
    Pane {
        argv: Vec<String>,
        dir: PathBuf,
        size: u32,
    },
    Split {
        down: bool,
        size: u32,
        kids: Vec<Node>,
    },
}

fn parse(t: &toml::Table, base: &Path, depth: usize, count: &mut usize) -> Result<Node, String> {
    if depth > MAX_DEPTH {
        return Err(tr!("最多嵌套 {MAX_DEPTH} 层", MAX_DEPTH = MAX_DEPTH));
    }
    // 写错了的键（`cmd = …`）不能悄悄当成默认 shell。
    let known = ["split", "size", "panes", "command", "dir"];
    if let Some(k) = t.keys().find(|k| !known.contains(&k.as_str())) {
        return Err(tr!(
            "不认识 {k}（只有 {v}）",
            k = k,
            v = known.join(tr!("、"))
        ));
    }
    if t.contains_key("panes") && (t.contains_key("command") || t.contains_key("dir")) {
        return Err(tr!("一项要么是一栏（command、dir），要么是一层（split、panes）").into());
    }
    let size = match t.get("size") {
        None => 0,
        Some(v) => v
            .as_integer()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)
            .ok_or(tr!("size 要是正整数"))?,
    };
    if let Some(kids) = t.get("panes") {
        let down = match t.get("split").and_then(|s| s.as_str()) {
            Some("right") | None => false,
            Some("down") => true,
            Some(_) => return Err(tr!("split 只能是 \"right\" 或 \"down\"").into()),
        };
        let kids = kids.as_array().filter(|k| !k.is_empty());
        let kids = kids.ok_or(tr!("panes 要写成一串 [[panes]]"))?;
        let kids = kids
            .iter()
            .map(|k| {
                let k = k.as_table().ok_or(tr!("panes 的每一项要是一个表"))?;
                parse(k, base, depth + 1, count)
            })
            .collect::<Result<_, String>>()?;
        return Ok(Node::Split { down, size, kids });
    }
    *count += 1;
    if *count > MAX_PANES {
        return Err(tr!("最多 {MAX_PANES} 栏", MAX_PANES = MAX_PANES));
    }
    let argv = match t.get("command") {
        None => Vec::new(),
        Some(v) => {
            let list: Option<Vec<String>> = v
                .as_array()
                .and_then(|a| a.iter().map(|x| Some(x.as_str()?.to_string())).collect());
            list.filter(|a| a.first().is_some_and(|p| !p.is_empty()))
                .ok_or(tr!("command 要写成一串字符串，第一个是程序"))?
        }
    };
    let dir = t.get("dir").and_then(|d| d.as_str()).unwrap_or(".");
    Ok(Node::Pane {
        argv,
        dir: match dir {
            "." | "" => base.to_path_buf(),
            d => base.join(d),
        },
        size,
    })
}

/// 每一栏的目录都在：开之前先看，免得开了一半停下。
fn check_dirs(n: &Node) -> Result<(), String> {
    match n {
        Node::Pane { dir, .. } if !dir.is_dir() => Err(tr!("目录不在：{dir}", dir = dir.display())),
        Node::Pane { .. } => Ok(()),
        Node::Split { kids, .. } => kids.iter().try_for_each(check_dirs),
    }
}

/// 开到一半失败、或者没有窗口能摆：把这次开的都关掉。
fn close_all(c: &mut berth_client::client::Client, ids: &[String]) {
    for id in ids {
        let close = term_proto::msg::ClosePane {
            pane: id.clone(),
            grace_ms: 500,
            undo: false,
        };
        let _ = c.command(Command::ClosePane(close));
    }
}

/// 开出这一栏或这一层；开好的 pane 记进 `ids`（失败时调用方据此关掉）。
fn open_node(
    n: &Node,
    c: &mut berth_client::client::Client,
    ids: &mut Vec<String>,
) -> Result<LayoutNode, Fail> {
    match n {
        Node::Pane { argv, dir, size } => {
            let np = NewPane {
                argv: argv.clone(),
                cwd: dir.to_string_lossy().into_owned(),
                ..Default::default()
            };
            let id = reply(c.command(Command::NewPane(np))?)?;
            ids.push(id.clone());
            Ok(LayoutNode {
                pane: id,
                size: *size,
                ..Default::default()
            })
        }
        Node::Split { down, size, kids } => {
            let children = kids
                .iter()
                .map(|k| open_node(k, c, ids))
                .collect::<Result<_, _>>()?;
            Ok(LayoutNode {
                vertical: *down,
                size: *size,
                children,
                ..Default::default()
            })
        }
    }
}

pub fn save(paths: &Paths, name: &str, at: Option<String>) -> Result<(), Fail> {
    let path = file(paths, name)?;
    let base = base(at)?;
    let base = base.canonicalize().unwrap_or(base);
    let c = connect(paths)?;
    let snap = c.snapshot();
    // 在 Berth 的 pane 里运行：存它所在的那个窗口；否则存第一个窗口。
    let me = std::env::var("BERTH_PANE_ID").unwrap_or_default();
    let me = Some(me).filter(|m| !m.is_empty());
    let has = |n: &LayoutNode, id: &str| -> bool {
        fn walk(n: &LayoutNode, id: &str) -> bool {
            n.pane == id || n.children.iter().any(|c| walk(c, id))
        }
        walk(n, id)
    };
    // 终端标签的分屏：窗口正看着的标签在前，其余的标签在后。
    let tab_layout = |ws: &str, tab: &str| {
        let w = snap.workspaces.iter().find(|w| w.id == ws)?;
        match &w.tabs.iter().find(|t| t.id == tab)?.kind {
            Some(term_proto::msg::tab::Kind::Terminal(l)) => Some(l.clone()),
            _ => None,
        }
    };
    let shown = snap
        .windows
        .iter()
        .filter_map(|v| tab_layout(&v.workspace, &v.tab));
    let all = snap
        .workspaces
        .iter()
        .flat_map(|w| &w.tabs)
        .filter_map(|t| match &t.kind {
            Some(term_proto::msg::tab::Kind::Terminal(l)) => Some(l.clone()),
            _ => None,
        });
    let windows: Vec<WindowLayout> = shown.chain(all).collect();
    let window = windows
        .iter()
        .find(|w| {
            let mine = |r: &LayoutNode| me.as_deref().is_some_and(|m| has(r, m));
            w.root.as_ref().is_some_and(mine)
        })
        .or(windows.first());
    let root = window.and_then(|w| w.root.as_ref());
    let root = root.ok_or_else(|| Fail::new(tr!("还没有终端标签：先开一个")))?;
    let tree = save_node(root, &snap.panes, &base)
        .ok_or_else(|| Fail::new(tr!("这个窗口里的 pane 都已经不在了")))?;
    let mut text = format!("# berth layout open {name}\n");
    text.push_str(&toml::to_string(&tree).map_err(|e| Fail::new(e.to_string()))?);
    std::fs::create_dir_all(dir(paths)).map_err(|e| Fail::new(e.to_string()))?;
    std::fs::write(&path, text).map_err(|e| Fail::new(e.to_string()))?;
    println!("{}", path.display());
    Ok(())
}

pub fn open(paths: &Paths, name: &str, at: Option<String>) -> Result<(), Fail> {
    let path = file(paths, name)?;
    let base = base(at)?;
    let text = std::fs::read_to_string(&path)
        .map_err(|e| Fail::new(tr!("{path}：{e}", path = path.display(), e = e)))?;
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| {
        Fail::new(tr!("{path}：{e}", path = path.display(), e = e))
    })?;
    let tree = parse(&table, &base, 1, &mut 0)
        .map_err(|why| Fail::new(tr!("{path}：{why}", path = path.display(), why = why)))?;
    check_dirs(&tree).map_err(Fail::new)?;
    let mut c = connect(paths)?;
    let mut ids = Vec::new();
    let root = match open_node(&tree, &mut c, &mut ids) {
        Ok(root) => root,
        Err(f) => {
            close_all(&mut c, &ids);
            return Err(f);
        }
    };
    // 都起来了再叫窗口摆：窗口只摆它认识的 pane。
    let ready =
        |s: &term_proto::msg::Snapshot| ids.iter().all(|id| s.panes.iter().any(|p| &p.id == id));
    let _ = c.wait(Duration::from_secs(10), ready);
    let focused = ids.first().cloned().unwrap_or_default();
    let window = WindowLayout {
        root: Some(root),
        focused,
    };
    let shown = c.command(Command::OpenLayout(OpenLayout {
        window: Some(window),
    }));
    // 没有窗口能摆（或者 daemon 太旧）：开了也没处看，关掉。
    if let Err(f) = shown.map_err(Fail::from).and_then(reply) {
        close_all(&mut c, &ids);
        return Err(Fail::new(tr!("{msg}，没有开", msg = f.msg)));
    }
    for id in ids {
        println!("{id}");
    }
    Ok(())
}

pub fn ls(paths: &Paths) -> Result<(), Fail> {
    let mut names: Vec<String> = std::fs::read_dir(dir(paths))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.strip_suffix(".toml").map(String::from)
        })
        .collect();
    names.sort();
    names.iter().for_each(|n| println!("{n}"));
    Ok(())
}

pub fn rm(paths: &Paths, name: &str) -> Result<(), Fail> {
    std::fs::remove_file(file(paths, name)?).map_err(|e| Fail::new(e.to_string()))
}
