//! `berth diff` 与 `berth turns`（S3a 规格 5.5）。

use berth_i18n::tr;
use std::io::IsTerminal;
use std::time::Duration;

use berth_client::paths::Paths;
use term_proto::msg::{
    DiffFile, DiffFileStatus, DiffReply, DiffRequest, TurnInfo, TurnsRequest, diff_request,
    request, response,
};

use crate::commands::{Fail, connect, exit};

/// diff 可能要现拍一张快照：给够时间（大仓库的第一次快照是全量的）。
const TIMEOUT: Duration = Duration::from_secs(120);

pub struct DiffArgs {
    pub pane: Option<String>,
    pub dir: Option<String>,
    pub turn: Option<u64>,
    pub since_turn: Option<u64>,
    pub uncommitted: bool,
    pub base: Option<String>,
    pub stat: bool,
    pub json: bool,
}

pub fn pane_or_env(pane: Option<String>) -> Option<String> {
    pane.or_else(|| std::env::var("BERTH_PANE_ID").ok())
        .filter(|p| !p.is_empty())
}

fn here() -> Result<String, Fail> {
    std::env::current_dir()
        .map(|d| d.display().to_string())
        .map_err(|e| Fail::new(tr!("当前目录：{e}", e = e)))
}

/// `--dir` 按命令行的当前目录变成绝对路径（daemon 的当前目录是另一回事）。
fn absolute(dir: &str) -> Result<String, Fail> {
    std::path::absolute(dir)
        .map(|d| d.display().to_string())
        .map_err(|e| Fail::usage(format!("--dir {dir}: {e}")))
}

fn status_name(f: &DiffFile) -> &'static str {
    match DiffFileStatus::try_from(f.status).unwrap_or(DiffFileStatus::Unspecified) {
        DiffFileStatus::Added => "added",
        DiffFileStatus::Deleted => "deleted",
        DiffFileStatus::Renamed => "renamed",
        DiffFileStatus::TypeChanged => "type_changed",
        DiffFileStatus::Modified | DiffFileStatus::Unspecified => "modified",
    }
}

fn reply_json(r: &DiffReply) -> serde_json::Value {
    let files: Vec<serde_json::Value> = r
        .files
        .iter()
        .map(|f| {
            serde_json::json!({
                "path": f.path, "old_path": f.old_path, "status": status_name(f),
                "insertions": f.insertions, "deletions": f.deletions, "binary": f.binary,
            })
        })
        .collect();
    let uncaptured: Vec<serde_json::Value> = r
        .uncaptured
        .iter()
        .map(|u| serde_json::json!({ "path": u.path, "reason": u.reason, "size": u.size }))
        .collect();
    serde_json::json!({
        "base_label": r.base_label, "head_label": r.head_label, "turn": r.turn,
        "files": files, "patch": r.patch, "truncated": r.truncated, "uncaptured": uncaptured,
        "low_precision": r.low_precision, "overlaps": r.overlaps, "stale": r.stale,
        "interrupted": r.interrupted,
    })
}

/// 第一行：比较的是什么，加上要如实说的标注。
fn header(r: &DiffReply, what: &str) -> String {
    let mut line = what.to_string();
    let mut note = |on: bool, text: &str| {
        if on {
            line.push_str(" · ");
            line.push_str(text);
        }
    };
    note(r.low_precision, tr!("精度低"));
    note(r.overlaps, tr!("与另一轮重叠，结果包含其他 agent 的修改"));
    note(r.interrupted, tr!("被打断"));
    note(
        !r.uncaptured.is_empty(),
        &tr!(
            "未捕获 {uncaptured_len} 个文件",
            uncaptured_len = r.uncaptured.len()
        ),
    );
    note(r.truncated, tr!("已截断"));
    line
}

fn stat_line(f: &DiffFile) -> String {
    let name = if f.old_path.is_empty() {
        f.path.clone()
    } else {
        format!("{} → {}", f.old_path, f.path)
    };
    if f.binary {
        format!("bin {name}")
    } else {
        format!("+{} -{} {name}", f.insertions, f.deletions)
    }
}

fn print_patch(patch: &str) {
    if !std::io::stdout().is_terminal() {
        print!("{patch}");
        return;
    }
    for l in patch.lines() {
        let color = if l.starts_with("@@") {
            "36"
        } else if l.starts_with('+') && !l.starts_with("+++") {
            "32"
        } else if l.starts_with('-') && !l.starts_with("---") {
            "31"
        } else {
            ""
        };
        if color.is_empty() {
            println!("{l}");
        } else {
            println!("\x1b[{color}m{l}\x1b[0m");
        }
    }
}

pub fn diff(a: DiffArgs, paths: &Paths) -> Result<(), Fail> {
    let pane = pane_or_env(a.pane);
    let base = match (a.turn, a.since_turn, a.uncommitted, &a.base) {
        (Some(n), None, false, None) => diff_request::Base::Turn(n),
        (None, Some(n), false, None) => diff_request::Base::SinceTurn(n),
        (None, None, true, None) => diff_request::Base::Uncommitted(true),
        (None, None, false, Some(r)) => diff_request::Base::Reference(r.clone()),
        (None, None, false, None) => diff_request::Base::LatestTurn(true),
        _ => {
            return Err(Fail::usage(tr!(
                "--turn、--since-turn、--uncommitted、--base 只能给一个"
            )));
        }
    };
    let turn_based = matches!(
        base,
        diff_request::Base::Turn(_)
            | diff_request::Base::SinceTurn(_)
            | diff_request::Base::LatestTurn(_)
    );
    if turn_based && pane.is_none() {
        return Err(Fail::usage(tr!(
            "要指定 --pane（或在 Berth 的 pane 里运行）；看未提交的改动用 --uncommitted"
        )));
    }
    // 未提交 / 相对分支：看的是当前目录（或 --dir）的仓库，哪怕是在一个 pane 里运行。
    // 回合类：没给 --dir 时由 daemon 按 pane 记住的工作区找。
    let dir = match &a.dir {
        Some(d) => absolute(d)?,
        None if turn_based => String::new(),
        None => here()?,
    };
    let what = match &base {
        diff_request::Base::Uncommitted(_) => tr!("未提交的改动").to_string(),
        diff_request::Base::Reference(r) => tr!("相对 {r} 的改动", r = r),
        diff_request::Base::SinceTurn(n) => tr!("从第 {n} 轮开始到现在工作区的变化", n = n),
        _ => String::new(),
    };
    let mut c = connect(paths)?;
    let resp = c.request(
        request::Req::Diff(DiffRequest {
            pane: pane.unwrap_or_default(),
            dir,
            base: Some(base),
            stat_only: a.stat,
        }),
        TIMEOUT,
    )?;
    let response::Resp::Diff(r) = resp else {
        return Err(Fail::new(tr!("意外的响应")));
    };
    if a.json {
        crate::json::emit(reply_json(&r));
        return Ok(());
    }
    if r.stale {
        return Err(Fail {
            code: exit::CONFLICT,
            msg: tr!("此轮的基准已失效").into(),
        });
    }
    let what = if what.is_empty() {
        tr!("本轮（第 {turn} 轮）期间工作区的变化", turn = r.turn)
    } else {
        what
    };
    println!("{}", header(&r, &what));
    if a.stat {
        for f in &r.files {
            println!("{}", stat_line(f));
        }
    } else {
        print_patch(&r.patch);
    }
    Ok(())
}

fn turn_json(t: &TurnInfo) -> serde_json::Value {
    serde_json::json!({
        "n": t.n, "agent": t.agent, "root": t.root, "started_ms": t.started_ms,
        "ended_ms": t.ended_ms, "open": t.open, "low_precision": t.low_precision,
        "interrupted": t.interrupted, "overlaps": t.overlaps, "files_changed": t.files_changed,
    })
}

pub fn turns(
    pane: Option<String>,
    dir: Option<String>,
    json: bool,
    paths: &Paths,
) -> Result<(), Fail> {
    let Some(pane) = pane_or_env(pane) else {
        return Err(Fail::usage(tr!(
            "要指定 --pane（或在 Berth 的 pane 里运行）"
        )));
    };
    let mut c = connect(paths)?;
    let resp = c.request(
        request::Req::Turns(TurnsRequest {
            pane,
            dir: match dir {
                Some(d) => absolute(&d)?,
                None => String::new(),
            },
        }),
        TIMEOUT,
    )?;
    let response::Resp::Turns(r) = resp else {
        return Err(Fail::new(tr!("意外的响应")));
    };
    if json {
        let list: Vec<serde_json::Value> = r.turns.iter().map(turn_json).collect();
        crate::json::emit(serde_json::json!({ "turns": list }));
        return Ok(());
    }
    for t in &r.turns {
        let mut line = tr!(
            "{n}  {agent}  {v}  {files_changed} 个文件",
            n = t.n,
            agent = t.agent,
            v = if t.open {
                tr!("进行中")
            } else {
                tr!("已结束")
            },
            files_changed = t.files_changed
        );
        for (on, text) in [
            (t.low_precision, tr!("精度低")),
            (t.interrupted, tr!("被打断")),
            (t.overlaps, tr!("与另一轮重叠")),
        ] {
            if on {
                line.push_str(" · ");
                line.push_str(text);
            }
        }
        println!("{line}");
    }
    Ok(())
}
