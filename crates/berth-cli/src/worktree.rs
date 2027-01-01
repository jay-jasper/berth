//! `berth worktree` 与 `berth repo`（S3c 规格 5.9）。

use berth_i18n::tr;
use std::time::{Duration, Instant};

use berth_client::paths::Paths;
use term_proto::msg::{
    RepoAdd, RepoForget, WorktreeApprove, WorktreeList, WorktreeNew, WorktreeRemove,
    WorktreeRemoveCheck, WorktreeReply, WorktreeRequest, WorktreeRetry, WorktreeSet, WorktreeSkip,
    WorktreeState, request, response, worktree_request::Op,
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
        request::Req::Worktree(WorktreeRequest {
            op: Some(op),
            // 如实上报自己是不是在 Berth 的 pane 里（pane 里不能批准仓库命令、只能动自己的 worktree）。
            from_pane: std::env::var("BERTH_PANE_ID").unwrap_or_default(),
        }),
        TIMEOUT,
    )? {
        response::Resp::Worktree(r) => Ok(r),
        _ => Err(Fail::new(tr!("意外的响应"))),
    }
}

fn absolute(p: &str) -> Result<String, Fail> {
    std::path::absolute(p)
        .map(|d| d.display().to_string())
        .map_err(|e| Fail::usage(format!("{p}: {e}")))
}

/// `--repo`：缺省取当前目录。
pub fn repo_dir(repo: Option<String>) -> Result<String, Fail> {
    match repo {
        Some(r) => absolute(&r),
        None => std::env::current_dir()
            .map(|d| d.display().to_string())
            .map_err(|e| Fail::new(tr!("当前目录：{e}", e = e))),
    }
}

/// 看起来像路径（`.`、`..`、带分隔符、`~`）才当路径；`docs` 这样的光名字是 id 或分支名，
/// 哪怕当前目录里恰好有个同名的文件或目录（审查 I2：否则会删错 worktree）。
fn looks_like_path(w: &str) -> bool {
    w == "."
        || w == ".."
        || w.starts_with("./")
        || w.starts_with("../")
        || w.starts_with('~')
        || std::path::Path::new(w).is_absolute()
        || (cfg!(windows) && (w.starts_with(".\\") || w.starts_with("..\\")))
}

/// worktree 的写法：路径按绝对路径给，否则原样（id 或分支名）。
pub fn key(w: &str) -> String {
    if looks_like_path(w) {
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
    if let Some(x) = all.iter().find(|x| x.id == k) {
        return Ok(x.clone());
    }
    // 路径：它落在哪个 worktree 里（最长的那个）
    if looks_like_path(w) {
        let dir = std::path::Path::new(&k);
        let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
        return all
            .iter()
            .filter(|x| dir.starts_with(&x.path))
            .max_by_key(|x| x.path.len())
            .cloned()
            .ok_or_else(|| Fail {
                code: exit::NOT_FOUND,
                msg: tr!("这个目录不在已知的 worktree 里：{w}", w = w),
            });
    }
    let by_branch: Vec<&WorktreeState> = all.iter().filter(|x| x.branch == k).collect();
    match by_branch.as_slice() {
        [x] => Ok((*x).clone()),
        [] => Err(Fail {
            code: exit::NOT_FOUND,
            msg: tr!("没有这个 worktree：{w}", w = w),
        }),
        _ => Err(Fail::usage(tr!(
            "有多个仓库的 worktree 叫 {w}：用路径或 id",
            w = w
        ))),
    }
}

fn status_text(s: &str) -> &'static str {
    match s {
        "in-progress" => tr!("进行中"),
        "in-review" => tr!("待审查"),
        "completed" => tr!("已完成"),
        _ => tr!("待办"),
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
            "kind": c.kind, "text": c.text, "hash": c.hash,
        })).collect::<Vec<_>>(),
        "notes": w.notes,
    })
}

/// 一行给人看的：`分支  状态  路径  [说明]`。
fn line(w: &WorktreeState) -> String {
    let branch = if w.branch.is_empty() {
        tr!("(分离头指针)")
    } else {
        &w.branch
    };
    let mut s = format!(
        "{}{}  {}  {}",
        branch,
        if w.main { tr!(" [主]") } else { "" },
        status_text(&w.status),
        w.path
    );
    if !w.comment.is_empty() {
        s.push_str(&format!("  — {}", w.comment));
    }
    match &w.progress {
        Some(p) if !p.error.is_empty() => {
            s.push_str(&tr!("  ✗ {step}：{error}", step = p.step, error = p.error))
        }
        Some(p) => s.push_str(&format!("  … {}", p.step)),
        None => {}
    }
    for n in &w.notes {
        s.push_str(&format!("\n    ! {n}"));
    }
    s
}

/// 在终端上问一句；不是终端（脚本、管道）时要用 `--yes` 明说。
pub fn confirm(prompt: &str) -> Result<bool, Fail> {
    use std::io::{IsTerminal, Write};
    if !std::io::stdin().is_terminal() {
        return Err(Fail::usage(tr!(
            "不是在终端里运行：看过上面的命令后加 --yes 来批准"
        )));
    }
    print!("{prompt}");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| Fail::new(tr!("读不到回答：{e}", e = e)))?;
    Ok(matches!(line.trim(), "y" | "Y" | "yes"))
}

/// `rm --check`：删除会丢什么。
fn print_check(r: &WorktreeReply) {
    let list = |title: &str, items: &[String]| {
        if !items.is_empty() {
            println!("{title}");
            for i in items {
                println!("  {i}");
            }
        }
    };
    list(tr!("未提交的改动 / 未跟踪的文件（要 --force）："), &r.dirty);
    list(
        tr!("改过或新加的本地文件（要 --discard-local）："),
        &r.local,
    );
    list(tr!("会被关闭的 pane："), &r.panes);
    if !r.commands.is_empty() {
        println!(
            "{}",
            tr!(
                "删除前运行的 archive 命令{v}：",
                v = if r.unapproved > 0 {
                    tr!("（{unapproved} 条还没批准）", unapproved = r.unapproved)
                } else {
                    String::new()
                }
            )
        );
        print_commands(r);
    }
    println!(
        "{}",
        tr!(
            "分支{v}",
            v = if r.merged {
                tr!("已经合进默认分支（--delete-branch 可以连同删除）")
            } else {
                tr!("还没合进默认分支（连同删除要 --force-delete-branch）")
            }
        )
    );
    if r.dirty.is_empty() && r.local.is_empty() && r.unapproved == 0 {
        println!("{}", tr!("可以直接删除。"));
    }
}

/// 仓库里写的命令要原样给人看：看不见的、能改写屏幕的字符画成「·」。
pub fn visible(text: &str) -> String {
    let mark = |c| match c {
        '\n' | '\t' => c,
        c if berth_client::commands::hidden(c) => '·',
        c => c,
    };
    text.chars().map(mark).collect()
}

fn print_commands(r: &WorktreeReply) {
    for c in &r.commands {
        println!("  [{}] {}", c.kind, visible(&c.text));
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
                msg: tr!("worktree 不见了").into(),
            });
        };
        match &w.progress {
            None => return Ok(w),
            Some(p) if !p.error.is_empty() => {
                return Err(Fail::new(tr!(
                    "{step}：{error}",
                    step = p.step,
                    error = p.error
                )));
            }
            Some(_) if !w.pending.is_empty() => {
                let mut msg = String::from(tr!(
                    "worktree 已建好，但仓库的命令要先批准（berth worktree approve，然后 berth worktree retry）："
                ));
                for c in &w.pending {
                    msg.push_str(&format!("\n  [{}] {}", c.kind, visible(&c.text)));
                }
                return Err(Fail {
                    code: exit::CONFLICT,
                    msg,
                });
            }
            Some(_) => {}
        }
        if Instant::now() >= deadline {
            return Err(Fail::new(tr!("等了 10 分钟还没建完")));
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
            let w = r.worktree.ok_or_else(|| Fail::new(tr!("意外的响应")))?;
            println!("{}", w.path);
            if wait {
                wait_ready(paths, &w.id, &w.repo)?;
            }
        }
        WorktreeCmd::Retry { worktree, wait } => {
            let r = call(paths, Op::Retry(WorktreeRetry { id: key(&worktree) }))?;
            let w = r.worktree.ok_or_else(|| Fail::new(tr!("意外的响应")))?;
            if wait {
                wait_ready(paths, &w.id, &w.repo)?;
            }
            println!("{}", r.message);
        }
        WorktreeCmd::Ls { repo, json } => {
            let all = list(paths, repo)?;
            if json {
                let v: Vec<serde_json::Value> = all.iter().map(to_json).collect();
                crate::json::emit(serde_json::json!({ "worktrees": v }));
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
                return Err(Fail::usage(tr!("要给 --status 或 --comment")));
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
            discard_local,
            check,
        } => {
            if check {
                let r = call(
                    paths,
                    Op::RemoveCheck(WorktreeRemoveCheck { id: key(&worktree) }),
                )?;
                print_check(&r);
                return Ok(());
            }
            let r = call(
                paths,
                Op::Remove(WorktreeRemove {
                    id: key(&worktree),
                    force,
                    delete_branch,
                    force_delete_branch,
                    discard_local,
                    // 命令行的删除不是「看过检查结果后的确认」：参数说了算。
                    ..Default::default()
                }),
            )?;
            if !r.output.trim().is_empty() {
                println!("{}", r.output.trim_end());
            }
            println!("{}", r.message);
        }
        WorktreeCmd::Skip { worktree } => {
            let r = call(paths, Op::Skip(WorktreeSkip { id: key(&worktree) }))?;
            println!("{}", r.message);
        }
        WorktreeCmd::Approve {
            repo,
            list,
            revoke,
            yes,
        } => {
            let repo = repo_dir(repo)?;
            if revoke {
                let r = call(
                    paths,
                    Op::Approve(WorktreeApprove {
                        repo,
                        revoke: true,
                        ..Default::default()
                    }),
                )?;
                println!("{}", r.message);
                return Ok(());
            }
            // 先列出来：批准的只能是用户看到的这几条（按哈希），之后文件再变也不会顺带批准。
            let shown = call(
                paths,
                Op::Approve(WorktreeApprove {
                    repo: repo.clone(),
                    list: true,
                    ..Default::default()
                }),
            )?;
            println!("{}", shown.message);
            print_commands(&shown);
            if list || shown.commands.is_empty() {
                return Ok(());
            }
            if !yes && !confirm(tr!("批准以上命令，让 Berth 以后可以运行它们？[y/N] "))?
            {
                return Err(Fail {
                    code: exit::ERROR,
                    msg: tr!("没有批准").into(),
                });
            }
            let r = call(
                paths,
                Op::Approve(WorktreeApprove {
                    repo,
                    hashes: shown.commands.iter().map(|c| c.hash.clone()).collect(),
                    ..Default::default()
                }),
            )?;
            // 一条都没批准上（看过之后命令变了）：不算成功。
            if r.commands.is_empty() {
                return Err(Fail {
                    code: exit::CONFLICT,
                    msg: r.message,
                });
            }
            println!("{}", r.message);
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
                crate::json::emit(serde_json::json!({ "repos": v }));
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

#[cfg(test)]
mod tests {
    use super::looks_like_path;

    #[test]
    fn bare_names_are_not_paths() {
        // 审查 I2：`docs` 是分支名，哪怕当前目录里有个 docs/。
        for name in ["docs", "feat/x", "main", "a1b2:c3d4"] {
            assert!(!looks_like_path(name), "{name}");
        }
        for path in [".", "..", "./docs", "../x", "~/src"] {
            assert!(looks_like_path(path), "{path}");
        }
        #[cfg(unix)]
        assert!(looks_like_path("/abs/path"));
    }
}
