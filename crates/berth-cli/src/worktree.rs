//! `berth worktree` 与 `berth repo`（S3c 规格 5.9）。

use std::time::{Duration, Instant};

use berth_client::paths::Paths;
use term_proto::msg::{
    RepoAdd, RepoForget, WorktreeApprove, WorktreeList, WorktreeNew, WorktreeRemove, WorktreeReply,
    WorktreeRequest, WorktreeRetry, WorktreeSet, WorktreeState, request, response,
    worktree_request::Op,
};

use crate::cli::{RepoCmd, WorktreeCmd};
use crate::commands::{Fail, connect, exit};

/// 删除可能要等 archive（最多 5 分钟）与 pane 退出。
const TIMEOUT: Duration = Duration::from_secs(330);
/// `--wait` 最多等这么久。
const WAIT: Duration = Duration::from_secs(600);

fn call(paths: &Paths, op: Op) -> Result<WorktreeReply, Fail> {
    let mut c = connect(paths)?;
    match c.request(
        request::Req::Worktree(WorktreeRequest { op: Some(op) }),
        TIMEOUT,
    )? {
        response::Resp::Worktree(r) => Ok(r),
        _ => Err(Fail::new("意外的响应")),
    }
}

fn absolute(p: &str) -> Result<String, Fail> {
    std::path::absolute(p)
        .map(|d| d.display().to_string())
        .map_err(|e| Fail::usage(format!("{p}: {e}")))
}

/// `--repo`：缺省取当前目录。
fn repo_dir(repo: Option<String>) -> Result<String, Fail> {
    match repo {
        Some(r) => absolute(&r),
        None => std::env::current_dir()
            .map(|d| d.display().to_string())
            .map_err(|e| Fail::new(format!("当前目录：{e}"))),
    }
}

/// worktree 的写法：存在的路径按绝对路径给，否则原样（id 或分支名）。
fn key(w: &str) -> String {
    if std::path::Path::new(w).exists() {
        absolute(w).unwrap_or_else(|_| w.to_string())
    } else {
        w.to_string()
    }
}

/// 所有已知的 worktree。
pub fn list(paths: &Paths, repo: Option<String>) -> Result<Vec<WorktreeState>, Fail> {
    let repo = match repo {
        Some(r) => absolute(&r)?,
        None => String::new(),
    };
    Ok(call(paths, Op::List(WorktreeList { repo }))?.worktrees)
}

/// `--worktree W` → 这个 worktree（`berth diff` / `berth ls` 用）。
pub fn find(paths: &Paths, w: &str) -> Result<WorktreeState, Fail> {
    let all = list(paths, None)?;
    let k = key(w);
    if let Some(x) = all.iter().find(|x| x.id == k || x.path == k) {
        return Ok(x.clone());
    }
    let by_branch: Vec<&WorktreeState> = all.iter().filter(|x| x.branch == k).collect();
    match by_branch.as_slice() {
        [x] => Ok((*x).clone()),
        [] => Err(Fail {
            code: exit::NOT_FOUND,
            msg: format!("没有这个 worktree：{w}"),
        }),
        _ => Err(Fail::usage(format!(
            "有多个仓库的 worktree 叫 {w}：用路径或 id"
        ))),
    }
}

fn status_text(s: &str) -> &'static str {
    match s {
        "in-progress" => "进行中",
        "in-review" => "待审查",
        "completed" => "已完成",
        _ => "待办",
    }
}

fn to_json(w: &WorktreeState) -> serde_json::Value {
    serde_json::json!({
        "id": w.id, "repo": w.repo, "path": w.path, "branch": w.branch, "head": w.head,
        "main": w.main, "status": w.status, "comment": w.comment, "by_berth": w.by_berth,
        "progress": w.progress.as_ref().map(|p| serde_json::json!({
            "step": p.step, "done": p.done, "total": p.total, "error": p.error,
        })),
        "pending": w.pending.iter().map(|c| serde_json::json!({
            "kind": c.kind, "text": c.text,
        })).collect::<Vec<_>>(),
    })
}

/// 一行给人看的：`分支  状态  路径  [说明]`。
fn line(w: &WorktreeState) -> String {
    let branch = if w.branch.is_empty() {
        "(分离头指针)"
    } else {
        &w.branch
    };
    let mut s = format!(
        "{}{}  {}  {}",
        branch,
        if w.main { " [主]" } else { "" },
        status_text(&w.status),
        w.path
    );
    if !w.comment.is_empty() {
        s.push_str(&format!("  — {}", w.comment));
    }
    match &w.progress {
        Some(p) if !p.error.is_empty() => s.push_str(&format!("  ✗ {}：{}", p.step, p.error)),
        Some(p) => s.push_str(&format!("  … {}", p.step)),
        None => {}
    }
    s
}

fn print_commands(r: &WorktreeReply) {
    for c in &r.commands {
        println!("  [{}] {}", c.kind, c.text);
    }
}

/// 等新建走完：成功 Ok；失败或要审批是错误（退出码 1 / 3）。
fn wait_ready(paths: &Paths, id: &str, repo: &str) -> Result<WorktreeState, Fail> {
    let deadline = Instant::now() + WAIT;
    loop {
        let all = call(
            paths,
            Op::List(WorktreeList {
                repo: repo.to_string(),
            }),
        )?
        .worktrees;
        let Some(w) = all.into_iter().find(|w| w.id == id) else {
            return Err(Fail {
                code: exit::NOT_FOUND,
                msg: "worktree 不见了".into(),
            });
        };
        match &w.progress {
            None => return Ok(w),
            Some(p) if !p.error.is_empty() => {
                return Err(Fail::new(format!("{}：{}", p.step, p.error)));
            }
            Some(_) if !w.pending.is_empty() => {
                let mut msg = String::from(
                    "worktree 已建好，但仓库的命令要先批准（berth worktree approve，然后 berth worktree retry）：",
                );
                for c in &w.pending {
                    msg.push_str(&format!("\n  [{}] {}", c.kind, c.text));
                }
                return Err(Fail {
                    code: exit::CONFLICT,
                    msg,
                });
            }
            Some(_) => {}
        }
        if Instant::now() >= deadline {
            return Err(Fail::new("等了 10 分钟还没建完"));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

pub fn run(cmd: WorktreeCmd, paths: &Paths) -> Result<(), Fail> {
    match cmd {
        WorktreeCmd::New {
            branch,
            repo,
            base,
            no_setup,
            wait,
        } => {
            let repo = repo_dir(repo)?;
            let r = call(
                paths,
                Op::New(WorktreeNew {
                    repo,
                    branch,
                    base: base.unwrap_or_default(),
                    no_setup,
                }),
            )?;
            let w = r.worktree.ok_or_else(|| Fail::new("意外的响应"))?;
            println!("{}", w.path);
            if wait {
                wait_ready(paths, &w.id, &w.repo)?;
            }
        }
        WorktreeCmd::Retry { worktree, wait } => {
            let r = call(paths, Op::Retry(WorktreeRetry { id: key(&worktree) }))?;
            let w = r.worktree.ok_or_else(|| Fail::new("意外的响应"))?;
            if wait {
                wait_ready(paths, &w.id, &w.repo)?;
            }
            println!("{}", r.message);
        }
        WorktreeCmd::Ls { repo, json } => {
            let all = list(paths, repo)?;
            if json {
                let v: Vec<serde_json::Value> = all.iter().map(to_json).collect();
                println!("{}", serde_json::json!({ "worktrees": v }));
            } else {
                let mut repo = "";
                for w in &all {
                    if w.repo != repo {
                        repo = &w.repo;
                        println!("{repo}");
                    }
                    println!("  {}", line(w));
                }
            }
        }
        WorktreeCmd::Set {
            worktree,
            status,
            comment,
        } => {
            if status.is_none() && comment.is_none() {
                return Err(Fail::usage("要给 --status 或 --comment"));
            }
            let r = call(
                paths,
                Op::Set(WorktreeSet {
                    id: key(&worktree),
                    status,
                    comment,
                }),
            )?;
            if let Some(w) = r.worktree {
                println!("{}", line(&w));
            }
        }
        WorktreeCmd::Rm {
            worktree,
            force,
            delete_branch,
            force_delete_branch,
        } => {
            let r = call(
                paths,
                Op::Remove(WorktreeRemove {
                    id: key(&worktree),
                    force,
                    delete_branch,
                    force_delete_branch,
                }),
            )?;
            if !r.output.trim().is_empty() {
                println!("{}", r.output.trim_end());
            }
            println!("{}", r.message);
        }
        WorktreeCmd::Approve { repo, list, revoke } => {
            let r = call(
                paths,
                Op::Approve(WorktreeApprove {
                    repo: repo_dir(repo)?,
                    list,
                    revoke,
                }),
            )?;
            println!("{}", r.message);
            print_commands(&r);
        }
    }
    Ok(())
}

pub fn repo(cmd: RepoCmd, paths: &Paths) -> Result<(), Fail> {
    match cmd {
        RepoCmd::Add { path } => {
            let r = call(
                paths,
                Op::RepoAdd(RepoAdd {
                    path: absolute(&path)?,
                }),
            )?;
            println!("{}", r.message);
        }
        RepoCmd::Rm { path } => {
            let r = call(
                paths,
                Op::RepoForget(RepoForget {
                    root: absolute(&path)?,
                }),
            )?;
            println!("{}", r.message);
        }
        RepoCmd::Ls { json } => {
            let c = connect(paths)?;
            let repos = &c.snapshot().repos;
            if json {
                let v: Vec<serde_json::Value> = repos
                    .iter()
                    .map(|r| serde_json::json!({ "root": r.root, "id": r.id, "warnings": r.warnings }))
                    .collect();
                println!("{}", serde_json::json!({ "repos": v }));
            } else {
                for r in repos {
                    println!("{}", r.root);
                    for w in &r.warnings {
                        println!("  ! {w}");
                    }
                }
            }
        }
    }
    Ok(())
}
