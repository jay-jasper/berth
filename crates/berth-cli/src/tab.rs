//! `berth tab …`、`berth workspace ls`（工作区与标签页规格 5.4）。

use berth_i18n::tr;
use std::path::{Path, PathBuf};

use berth_client::paths::Paths;
use term_proto::msg::command_envelope::Command;
use term_proto::msg::{
    FileTab, NewPane, ReviewTab, Snapshot, Tab, TabClose, TabNew, TabRename, TabSelect, Workspace,
    tab::Kind,
};

use crate::cli::{TabCmd, WorkspaceCmd};
use crate::commands::{Fail, connect, reply};

fn from_pane() -> String {
    std::env::var("BERTH_PANE_ID").unwrap_or_default()
}

fn leaves(n: &term_proto::msg::LayoutNode) -> Vec<String> {
    if n.children.is_empty() {
        return if n.pane.is_empty() {
            vec![]
        } else {
            vec![n.pane.clone()]
        };
    }
    n.children.iter().flat_map(leaves).collect()
}

fn panes_of(t: &Tab) -> Vec<String> {
    match &t.kind {
        Some(Kind::Terminal(l)) => l.root.as_ref().map(leaves).unwrap_or_default(),
        _ => vec![],
    }
}

/// `p` 在 `dir` 里（或就是它）。
fn within(p: &Path, dir: &str) -> bool {
    p.starts_with(dir)
}

/// 缺省的工作区：在 pane 里是它的；否则当前目录落在哪个（最深的）；都没有报错。
fn resolve<'a>(snap: &'a Snapshot, given: Option<&str>) -> Result<&'a Workspace, Fail> {
    if let Some(g) = given {
        return snap
            .workspaces
            .iter()
            .find(|w| w.id == g || w.path == g)
            .ok_or_else(|| Fail::new(tr!("没有这个工作区：{g}", g = g)));
    }
    let pane = from_pane();
    if !pane.is_empty()
        && let Some(w) = snap
            .workspaces
            .iter()
            .find(|w| w.tabs.iter().any(|t| panes_of(t).contains(&pane)))
    {
        return Ok(w);
    }
    let cwd = std::env::current_dir().map_err(|e| Fail::new(tr!("当前目录：{e}", e = e)))?;
    snap.workspaces
        .iter()
        .filter(|w| within(&cwd, &w.path))
        .max_by_key(|w| w.path.len())
        .ok_or_else(|| Fail::new(tr!("当前目录不在任何工作区里（用 --workspace 指定）")))
}

fn kind_name(t: &Tab) -> &'static str {
    match t.kind {
        Some(Kind::Terminal(_)) => "terminal",
        Some(Kind::Review(_)) => "review",
        Some(Kind::File(_)) => "file",
        None => "unknown",
    }
}

fn tab_json(w: &Workspace, t: &Tab) -> serde_json::Value {
    let mut v = serde_json::json!({
        "workspace": w.id,
        "id": t.id,
        "kind": kind_name(t),
        "title": t.title,
        "active": w.active == t.id,
        "panes": panes_of(t),
    });
    match &t.kind {
        Some(Kind::Review(r)) => v["pane"] = r.pane.clone().into(),
        Some(Kind::File(f)) => {
            v["path"] = f.path.clone().into();
            v["line"] = f.line.into();
        }
        _ => {}
    }
    v
}

fn ws_of_tab(snap: &Snapshot, tab: &str) -> Result<String, Fail> {
    snap.workspaces
        .iter()
        .find(|w| w.tabs.iter().any(|t| t.id == tab))
        .map(|w| w.id.clone())
        .ok_or_else(|| Fail::new(tr!("没有这个标签：{tab}", tab = tab)))
}

/// `文件[:行]` → (绝对路径, 行)。
fn file_and_line(spec: &str) -> (PathBuf, u32) {
    let (path, line) = match spec.rsplit_once(':') {
        Some((p, l)) if !p.is_empty() && l.chars().all(|c| c.is_ascii_digit()) && !l.is_empty() => {
            (p, l.parse().unwrap_or(0))
        }
        _ => (spec, 0),
    };
    let path = PathBuf::from(path);
    let abs = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map(|d| d.join(&path))
            .unwrap_or(path)
    };
    (abs.canonicalize().unwrap_or(abs), line)
}

pub fn run(paths: &Paths, action: TabCmd) -> Result<(), Fail> {
    let mut c = connect(paths)?;
    let snap = c.snapshot().clone();
    match action {
        TabCmd::Ls { workspace, json } => {
            let w = resolve(&snap, workspace.as_deref())?;
            if json {
                let all: Vec<serde_json::Value> = w.tabs.iter().map(|t| tab_json(w, t)).collect();
                crate::json::emit(serde_json::Value::Array(all));
            } else {
                for t in &w.tabs {
                    let mark = if w.active == t.id { '*' } else { ' ' };
                    let what = match &t.kind {
                        Some(Kind::File(f)) => f.path.clone(),
                        Some(Kind::Review(r)) => r.pane.clone(),
                        _ => panes_of(t).join(" "),
                    };
                    println!("{mark} {}  {}  {}  {what}", t.id, kind_name(t), t.title);
                }
            }
        }
        TabCmd::New {
            workspace,
            review,
            cmd,
        } => {
            let w = resolve(&snap, workspace.as_deref())?.clone();
            if let Some(pane) = review {
                let tab = Tab {
                    kind: Some(Kind::Review(ReviewTab { pane })),
                    ..Default::default()
                };
                let id = reply(c.command(Command::TabNew(TabNew {
                    workspace: w.id,
                    tab: Some(tab),
                    after: String::new(),
                    from_pane: from_pane(),
                }))?)?;
                println!("{id}");
                return Ok(());
            }
            let argv = cmd;
            let (cols, rows) = crate::tty::size().unwrap_or((80, 24));
            let pane = reply(c.command(Command::NewPane(NewPane {
                argv,
                cwd: w.path.clone(),
                worktree: w.worktree.clone(),
                cols: u32::from(cols),
                rows: u32::from(rows),
                ..Default::default()
            }))?)?;
            // 新标签的 id：重新连一次看快照。
            let snap = connect(paths)?.snapshot().clone();
            let tab = snap
                .workspaces
                .iter()
                .flat_map(|w| &w.tabs)
                .find(|t| panes_of(t).contains(&pane))
                .map(|t| t.id.clone())
                .unwrap_or_default();
            println!("{tab} {pane}");
        }
        TabCmd::Open { file, workspace } => {
            let w = resolve(&snap, workspace.as_deref())?.clone();
            let (path, line) = file_and_line(&file);
            if !path.is_file() {
                return Err(Fail::new(tr!("没有这个文件：{p}", p = path.display())));
            }
            let tab = Tab {
                kind: Some(Kind::File(FileTab {
                    path: path.display().to_string(),
                    line,
                })),
                ..Default::default()
            };
            let id = reply(c.command(Command::TabNew(TabNew {
                workspace: w.id,
                tab: Some(tab),
                after: String::new(),
                from_pane: from_pane(),
            }))?)?;
            println!("{id}");
        }
        TabCmd::Select { tab } => {
            let workspace = ws_of_tab(&snap, &tab)?;
            reply(c.command(Command::TabSelect(TabSelect {
                workspace,
                tab,
                from_pane: from_pane(),
            }))?)?;
        }
        TabCmd::Close { tab } => {
            ws_of_tab(&snap, &tab)?;
            reply(c.command(Command::TabClose(TabClose {
                tab,
                from_pane: from_pane(),
            }))?)?;
        }
        TabCmd::Rename { tab, title } => {
            ws_of_tab(&snap, &tab)?;
            reply(c.command(Command::TabRename(TabRename {
                tab,
                title,
                from_pane: from_pane(),
            }))?)?;
        }
    }
    Ok(())
}

/// 放手程度的名字（命令行认中英两种写法）。
fn level_name(level: u32) -> &'static str {
    match level {
        1 => "normal",
        2 => "free",
        _ => "careful",
    }
}

fn parse_level(s: &str) -> Option<u32> {
    match s {
        "careful" | "谨慎" | "0" => Some(0),
        "normal" | "常规" | "1" => Some(1),
        "free" | "放手" | "2" => Some(2),
        _ => None,
    }
}

pub fn workspaces(paths: &Paths, action: WorkspaceCmd) -> Result<(), Fail> {
    let mut c = connect(paths)?;
    let json = match action {
        WorkspaceCmd::Ls { json } => json,
        WorkspaceCmd::Level { workspace, level } => {
            let level = parse_level(&level)
                .ok_or_else(|| Fail::usage(tr!("放手程度只能是 careful、normal、free")))?;
            reply(c.command(Command::SetWorkspaceLevel(
                term_proto::msg::SetWorkspaceLevel { workspace, level },
            ))?)?;
            return Ok(());
        }
    };
    let all = &c.snapshot().workspaces;
    if json {
        let v: Vec<serde_json::Value> = all
            .iter()
            .map(|w| serde_json::json!({ "id": w.id, "worktree": w.worktree, "path": w.path, "tabs": w.tabs.len(), "active": w.active, "level": level_name(w.level) }))
            .collect();
        crate::json::emit(serde_json::Value::Array(v));
    } else {
        for w in all {
            let kind = if w.worktree.is_empty() {
                tr!("目录")
            } else {
                "worktree"
            };
            println!(
                "{}  {kind}  {}  {}  {}",
                w.id,
                w.path,
                tr!("{n} 个标签", n = w.tabs.len()),
                level_name(w.level)
            );
        }
    }
    Ok(())
}
