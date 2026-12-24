//! 一题多做（ADE F3）：同一个需求交给几个 agent，各在自己的 worktree 里做（分支 `try-<名字>-<agent>`，
//! 备注 `try:<名字> <agent> base=<起点提交>`）；比较、跑检查、采用一份。命令行与窗口共用。

use std::time::{Duration, Instant};

use berth_i18n::tr;
use term_proto::msg::{
    DiffRequest, DispatchState, TaskList, TaskRequest, WorktreeList, WorktreeRemove, WorktreeState,
    diff_request, request, response, task_request, worktree_request,
};

use crate::client::Client;
use crate::issue::{
    NewWorktree, Ready, TIMEOUT, failed, new_pane, new_task, send_task, unexpected, wait_ready,
    worktree_with_agent, wt_req,
};

/// 一次最多几个 agent。
pub const MAX_AGENTS: usize = 5;

/// 名字只留字母、数字、`-`（拿来拼分支名）。
pub fn slug(s: &str) -> String {
    let s: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let s = s
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    s.chars().take(30).collect()
}

/// agent 的名字：程序名；`sh -c '…'` 这种看脚本里最后一个词（`exec perl x/alpha.pl` → alpha）。
pub fn agent_name(argv: &[String]) -> String {
    let base = |s: &str| {
        let last = s.rsplit(['/', '\\']).next().unwrap_or(s);
        let last = last.trim_matches(|c| c == '\'' || c == '"');
        slug(last.split('.').next().unwrap_or(last))
    };
    // 选项（-x）与变量赋值（X=1）不是名字。
    let plain = |w: &&str| !w.is_empty() && !w.starts_with('-') && !w.contains('=');
    // `env X=1 claude …`：跳过 env 与赋值。
    let argv: Vec<&str> = argv.iter().map(String::as_str).collect();
    let skip = match argv.first() {
        Some(a) if base(a) == "env" => 1 + argv[1..].iter().take_while(|w| w.contains('=')).count(),
        _ => 0,
    };
    let argv = &argv[skip.min(argv.len())..];
    let first = argv.first().map(|a| base(a)).unwrap_or_default();
    if matches!(first.as_str(), "sh" | "bash" | "zsh")
        && argv.get(1) == Some(&"-c")
        && let Some(word) = argv.get(2).and_then(|s| {
            s.split(|c: char| c.is_whitespace() || c == ';')
                .rfind(plain)
        })
    {
        return base(word);
    }
    first
}

/// 这一组里的一份。
#[derive(Clone, Debug, PartialEq)]
pub struct Try {
    pub agent: String,
    pub worktree: WorktreeState,
    /// 起点提交。
    pub base: String,
}

/// 一份现在怎样了。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub agent: String,
    pub branch: String,
    pub path: String,
    /// 派活的状态（`DispatchState`），没派过是 Unknown。
    pub state: DispatchState,
    /// 相对起点（文件数, 加, 减）；不知道起点、取不到：None。
    pub diff: Option<(usize, u64, u64)>,
}

fn run_of(name: &str) -> String {
    format!("try:{name}")
}

/// 开始：每个 agent 一个 worktree（同一个起点），起 agent，一件活派给每个。返回每份的 (agent, worktree 路径, pane)。
pub fn start(
    c: &mut Client,
    dir: &str,
    name: &str,
    text: &str,
    agents: Vec<Vec<String>>,
    from_pane: &str,
) -> Result<Vec<(String, String, String)>, String> {
    let name = slug(name);
    if name.is_empty() {
        return Err(tr!("要给这一组起个名字（字母、数字）").into());
    }
    if agents.is_empty() || agents.len() > MAX_AGENTS {
        return Err(tr!("要 1 到 {n} 个 agent", n = MAX_AGENTS));
    }
    if text.trim().is_empty() {
        return Err(tr!("要写需求").into());
    }
    // 这个名字已经有一组（哪怕只剩一份）：不接着用旧的、带着上次改动的 worktree。
    if !members(c, dir, &name, from_pane)?.is_empty() {
        return Err(tr!(
            "已经有叫 {name} 的一组了：换个名字，或先采用 / 删掉旧的",
            name = name
        ));
    }
    let mut made = Vec::new();
    let mut base = String::new();
    let mut seen = std::collections::HashSet::new();
    for argv in agents {
        // 同名的 agent 加编号。
        let mut who = agent_name(&argv);
        if who.is_empty() {
            who = "agent".into();
        }
        let mut n = 2;
        let first = who.clone();
        while !seen.insert(who.clone()) {
            who = format!("{first}-{n}");
            n += 1;
        }
        let branch = format!("try-{name}-{who}");
        // 第一个用默认分支；后面的都从第一个的起点提交开始（中间默认分支动了也一样）。
        let comment = |b: &str| format!("try:{name} {who} base={b}");
        let (w, pane) = worktree_with_agent(
            c,
            dir,
            &NewWorktree {
                branch: &branch,
                base: &base,
                comment: &comment(&base),
                reuse: false,
            },
            argv,
            from_pane,
        )?;
        if base.is_empty() {
            base = w.head.clone();
            let note = wt_req(
                worktree_request::Op::Set(term_proto::msg::WorktreeSet {
                    id: w.id.clone(),
                    status: None,
                    comment: Some(comment(&base)),
                }),
                from_pane,
            );
            let _ = c.request(note, TIMEOUT);
        }
        made.push((who, w, pane));
    }
    // agent 都起来了再派活（等的时候别的也在启动）。
    let task = new_task(c, text.to_string(), run_of(&name), from_pane)?;
    let mut out = Vec::new();
    for (who, w, pane) in made {
        match wait_ready(c, &pane) {
            Ready::Yes => send_task(c, task, &pane, from_pane)?,
            Ready::Exited => {
                return Err(tr!(
                    "{who} 一启动就退出了（{path}）",
                    who = who,
                    path = w.path
                ));
            }
            Ready::Silent => {
                return Err(tr!(
                    "{who} 一直没报状态，没把需求交过去（{path}）：装上它的 hook（berth skill install）",
                    who = who,
                    path = w.path
                ));
            }
        }
        out.push((who, w.path, pane));
    }
    Ok(out)
}

/// 这一组里的几份（按备注找）。
pub fn members(c: &mut Client, dir: &str, name: &str, from_pane: &str) -> Result<Vec<Try>, String> {
    let list = wt_req(
        worktree_request::Op::List(WorktreeList {
            repo: dir.to_string(),
        }),
        from_pane,
    );
    let all = match c.request(list, TIMEOUT).map_err(failed)? {
        response::Resp::Worktree(r) => r.worktrees,
        _ => return Err(unexpected()),
    };
    Ok(pick(&all, name))
}

/// 从全部 worktree 里挑出这一组：分支是 `try-<名字>-<agent>`、不是主 checkout；备注写了别的组名的不算
/// （`try-a-b-c` 可能是组 a 的 b-c，也可能是组 a-b 的 c）。起点提交从备注里读（没有：空）。
fn pick(all: &[WorktreeState], name: &str) -> Vec<Try> {
    let name = slug(name);
    let branch_prefix = format!("try-{name}-");
    let comment_prefix = format!("try:{name} ");
    all.iter()
        .filter(|w| !w.main)
        .filter_map(|w| {
            let agent = w.branch.strip_prefix(&branch_prefix)?.to_string();
            let base = match w.comment.strip_prefix(&comment_prefix) {
                Some(rest) => {
                    let mut words = rest.split_whitespace();
                    // 备注里的 agent 要与分支对得上。
                    if words.next() != Some(agent.as_str()) {
                        return None;
                    }
                    words
                        .find_map(|x| x.strip_prefix("base="))
                        .unwrap_or("")
                        .to_string()
                }
                None if w.comment.starts_with("try:") => return None,
                None => String::new(),
            };
            (!agent.is_empty()).then(|| Try {
                agent,
                worktree: w.clone(),
                base,
            })
        })
        .collect()
}

/// 这个仓库里有哪几组（按备注里的名字，排好、去重）。
pub fn groups(c: &mut Client, dir: &str, from_pane: &str) -> Result<Vec<String>, String> {
    let list = wt_req(
        worktree_request::Op::List(WorktreeList {
            repo: dir.to_string(),
        }),
        from_pane,
    );
    let all = match c.request(list, TIMEOUT).map_err(failed)? {
        response::Resp::Worktree(r) => r.worktrees,
        _ => return Err(unexpected()),
    };
    let mut names: Vec<String> = all
        .iter()
        .filter_map(|w| {
            w.comment
                .strip_prefix("try:")?
                .split_whitespace()
                .next()
                .map(str::to_string)
        })
        .collect();
    names.sort();
    names.dedup();
    Ok(names)
}

/// 每份的状态：派活走到哪了、相对起点改了几个文件、加减几行。
pub fn status(
    c: &mut Client,
    dir: &str,
    name: &str,
    from_pane: &str,
) -> Result<Vec<Status>, String> {
    let tries = members(c, dir, name, from_pane)?;
    let tasks = request::Req::Task(TaskRequest {
        op: Some(task_request::Op::List(TaskList {
            run: run_of(&slug(name)),
            tasks: Vec::new(),
        })),
    });
    let dispatches: Vec<term_proto::msg::DispatchInfo> = match c.request(tasks, TIMEOUT) {
        Ok(response::Resp::Task(r)) => r.tasks.into_iter().flat_map(|t| t.dispatches).collect(),
        _ => Vec::new(),
    };
    let mut out = Vec::new();
    for t in tries {
        let diff = request::Req::Diff(DiffRequest {
            dir: t.worktree.path.clone(),
            base: Some(diff_request::Base::Reference(t.base.clone())),
            stat_only: true,
            ..Default::default()
        });
        let diff = match c.request(diff, TIMEOUT) {
            Ok(response::Resp::Diff(d)) if !t.base.is_empty() => Some((
                d.files.len(),
                d.files.iter().map(|f| u64::from(f.insertions)).sum(),
                d.files.iter().map(|f| u64::from(f.deletions)).sum(),
            )),
            _ => None,
        };
        // 这份的 pane 是哪个：worktree 里的 pane 之一收过这件活。
        let panes: Vec<String> = c
            .snapshot()
            .panes
            .iter()
            .filter(|p| p.worktree == t.worktree.id)
            .map(|p| p.id.clone())
            .collect();
        let state = dispatches
            .iter()
            .filter(|d| panes.contains(&d.pane))
            .map(|d| DispatchState::try_from(d.state).unwrap_or(DispatchState::Unknown))
            .next_back()
            .unwrap_or(DispatchState::Unknown);
        out.push(Status {
            agent: t.agent,
            branch: t.worktree.branch,
            path: t.worktree.path,
            state,
            diff,
        });
    }
    Ok(out)
}

/// 在每份里开一个 pane 跑 `argv`，等它们退出：每份的 (agent, 退出码；None = 没跑完)。
pub fn check(
    c: &mut Client,
    dir: &str,
    name: &str,
    argv: Vec<String>,
    patience: Duration,
    from_pane: &str,
) -> Result<Vec<(String, Option<i32>)>, String> {
    if argv.is_empty() {
        return Err(tr!("要给检查的命令").into());
    }
    let mut running = Vec::new();
    for t in members(c, dir, name, from_pane)? {
        let pane = new_pane(c, &t.worktree, argv.clone())?;
        running.push((t.agent, pane));
    }
    let deadline = Instant::now() + patience;
    let done = |s: &term_proto::msg::Snapshot| {
        running
            .iter()
            .all(|(_, p)| s.panes.iter().any(|x| x.id == *p && !x.alive))
    };
    let _ = c.wait(deadline.saturating_duration_since(Instant::now()), done);
    let snap = c.snapshot().clone();
    let out = running
        .iter()
        .map(|(who, p)| {
            let code = snap
                .panes
                .iter()
                .find(|x| x.id == *p && !x.alive)
                .and_then(|x| x.exit_code);
            (who.clone(), code)
        })
        .collect();
    // 检查用的 pane 用完就关（没跑完的也关）。
    for (_, p) in running {
        let _ = c.command(term_proto::msg::command_envelope::Command::ClosePane(
            term_proto::msg::ClosePane {
                pane: p,
                ..Default::default()
            },
        ));
    }
    Ok(out)
}

/// 采用 `keep` 那份：别的 worktree 删掉连同分支（有没保存的改动就停下，什么都不删）。返回留下的分支。
pub fn adopt(
    c: &mut Client,
    dir: &str,
    name: &str,
    keep: &str,
    force: bool,
    from_pane: &str,
) -> Result<String, String> {
    let tries = members(c, dir, name, from_pane)?;
    let kept = tries
        .iter()
        .find(|t| t.agent == keep)
        .ok_or_else(|| tr!("这一组里没有 {keep}", keep = keep))?
        .worktree
        .branch
        .clone();
    // 先全部检查一遍：有没提交的改动就一个都不删（不删到一半停下）。
    if !force {
        for t in tries.iter().filter(|t| t.agent != keep) {
            let check = wt_req(
                worktree_request::Op::RemoveCheck(term_proto::msg::WorktreeRemoveCheck {
                    id: t.worktree.id.clone(),
                }),
                from_pane,
            );
            match c.request(check, TIMEOUT).map_err(failed)? {
                response::Resp::Worktree(r) if !r.dirty.is_empty() => {
                    return Err(tr!(
                        "{who} 有没提交的改动（{files}），什么都没删；要连它一起删加 --force",
                        who = t.agent,
                        files = r.dirty.join(", ")
                    ));
                }
                response::Resp::Worktree(_) => {}
                _ => return Err(unexpected()),
            }
        }
    }
    for t in tries.iter().filter(|t| t.agent != keep) {
        let req = wt_req(
            worktree_request::Op::Remove(WorktreeRemove {
                id: t.worktree.id.clone(),
                delete_branch: true,
                force,
                force_delete_branch: force,
                ..Default::default()
            }),
            from_pane,
        );
        c.request(req, TIMEOUT)
            .map_err(|e| tr!("没删 {who}：{e}", who = t.agent, e = failed(e)))?;
    }
    Ok(kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wt(branch: &str, comment: &str, main: bool) -> WorktreeState {
        WorktreeState {
            branch: branch.into(),
            comment: comment.into(),
            main,
            ..Default::default()
        }
    }

    /// 成员按分支名认（备注只用来分开名字相近的两组）；主 checkout、备注冒充的都不算。
    #[test]
    fn members_are_recognised_by_branch() {
        let all = vec![
            wt("try-fix-alpha", "try:fix alpha base=abc", false),
            wt("try-fix-beta", "", false),
            wt("feature-x", "try:fix gamma base=abc", false),
            wt("main", "try:fix delta", true),
            wt("try-fix-b-c", "try:fix-b c base=abc", false),
        ];
        let got: Vec<(String, String)> = pick(&all, "fix")
            .into_iter()
            .map(|t| (t.agent, t.base))
            .collect();
        assert_eq!(
            got,
            [
                ("alpha".to_string(), "abc".to_string()),
                ("beta".to_string(), String::new())
            ]
        );
        let other: Vec<String> = pick(&all, "fix-b").into_iter().map(|t| t.agent).collect();
        assert_eq!(other, ["c"]);
    }

    #[test]
    fn names_come_from_the_command() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(agent_name(&v(&["claude"])), "claude");
        assert_eq!(
            agent_name(&v(&["/usr/local/bin/codex", "--full-auto"])),
            "codex"
        );
        assert_eq!(
            agent_name(&v(&["/bin/sh", "-c", "exec perl '/t/alpha.pl'"])),
            "alpha"
        );
        // env 与变量赋值跳过；sh -c 里取最后一个不是选项的词。
        assert_eq!(agent_name(&v(&["env", "X=1", "claude", "-c"])), "claude");
        assert_eq!(agent_name(&v(&["/usr/bin/env", "claude"])), "claude");
        assert_eq!(
            agent_name(&v(&["sh", "-c", "exec claude --resume x=1"])),
            "claude"
        );
        assert_eq!(agent_name(&v(&["sh", "-c", "aider;"])), "aider");
        assert_eq!(slug("Fix the Login bug!"), "fix-the-login-bug");
    }
}
