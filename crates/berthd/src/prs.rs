//! worktree 分支的 GitHub PR 与 check（S6d 规格 5.2）：问用户自己登录好的 `gh`，不读令牌、不自己发请求。
//! 找不到 `gh`、没登录、remote 不是 GitHub：不显示，不报错。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use term_proto::msg::{ClientKind, PrState};

use crate::daemon::{Cont, Daemon, ToDaemon};

/// 多久看一次有没有该问的。
const TICK: Duration = Duration::from_secs(15);
/// 窗口开着时每个 worktree 多久问一次；没有窗口时；PR 已合并或关闭时。
const WITH_WINDOW: u64 = 60;
const WITHOUT_WINDOW: u64 = 300;
const ENDED: u64 = 1800;
/// 找不到 `gh` 或没登录时，多久再看一次。
const RECHECK: Duration = Duration::from_secs(1800);
/// 一次最多问几个（依次问，在一个后台线程里）。
const PER_TICK: usize = 5;
/// 一次 `gh` 调用最长等多久。
const GH_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_FAILED_NAMES: usize = 20;

#[derive(Default)]
pub(crate) struct PrPoll {
    /// None：还没找过；Some(None)：没有可用的 `gh`。
    gh: Option<Option<PathBuf>>,
    checked: Option<Instant>,
    /// 每个 worktree 下次什么时候问。
    due: HashMap<String, Instant>,
    running: bool,
}

/// `gh` 在哪：PATH 里，再看几个常见的安装位置（从图形界面起的 daemon，PATH 可能很短）。
fn locate_gh() -> Option<PathBuf> {
    // 用户（或测试）指定的。
    if let Some(p) = std::env::var_os("BERTH_GH").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    locate(if cfg!(windows) { "gh.exe" } else { "gh" })
}

/// 一个程序在哪：PATH 里，再看几个常见的安装位置（`gh`；pane 命名的 agent 命令也用）。
pub(crate) fn locate(name: &str) -> Option<PathBuf> {
    if Path::new(name).is_absolute() {
        return Some(PathBuf::from(name));
    }
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if cfg!(windows) {
        if let Some(pf) = std::env::var_os("ProgramFiles") {
            dirs.push(PathBuf::from(pf).join("GitHub CLI"));
        }
    } else {
        dirs.extend(
            [
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "/usr/bin",
                "/home/linuxbrew/.linuxbrew/bin",
            ]
            .map(PathBuf::from),
        );
        // Claude Code 的原生安装放在这里。
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join(".local/bin"));
        }
    }
    dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
}

/// 跑一次 `gh`：(退出码是 0, 标准输出, 标准错误)。起不来、超时为 None。
/// 在自己的进程组里：超时时连它起的子进程一起结束（`gh` 可能是个包装脚本）；读输出也有时限，
/// 留在后台占着管道的孙进程不会让这里一直等（终审 I1）。
fn run_gh(gh: &Path, dir: &Path, args: &[&str]) -> Option<(bool, Vec<u8>, Vec<u8>)> {
    let mut cmd = Command::new(gh);
    cmd.args(args)
        .current_dir(dir)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1");
    let (status, out, err) = run_captured(cmd, None, GH_TIMEOUT).ok()?;
    Some((status.success(), out?, err))
}

/// `run_captured` 没跑成。
#[derive(Debug)]
pub(crate) enum RunError {
    /// 起不来（没有执行权限、解释器不在……）。
    Start(std::io::Error),
    TimedOut,
}

/// 退出状态、标准输出（留在后台的孙进程占着、读不完为 None）、标准错误（读到多少算多少）。
pub(crate) type Captured = (std::process::ExitStatus, Option<Vec<u8>>, Vec<u8>);

/// 跑一个命令：`input` 写进 stdin（None = 空）。
/// 在自己的进程组里：超时时连它起的子进程一起结束；读输出也有时限。
pub(crate) fn run_captured(
    mut cmd: Command,
    input: Option<Vec<u8>>,
    timeout: Duration,
) -> Result<Captured, RunError> {
    use std::io::{Read, Write};
    cmd.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // 不弹控制台窗口。
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().map_err(RunError::Start)?;
    // Windows：gh 与它起的子进程放进一个 Job，这里返回时（读完、超时）一起结束。
    #[cfg(windows)]
    let _job = job::for_child(&child);
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
    }
    // 读到的随时放进共享的缓冲；读完了发个信号。
    let read = |pipe: Option<Box<dyn Read + Send>>, cap: u64| {
        let buf = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (tx, rx) = std::sync::mpsc::channel();
        let into = buf.clone();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 8192];
            if let Some(mut p) = pipe.map(|p| p.take(cap)) {
                while let Ok(n @ 1..) = p.read(&mut chunk) {
                    into.lock().expect("pipe").extend_from_slice(&chunk[..n]);
                }
            }
            let _ = tx.send(());
        });
        (buf, rx)
    };
    let (out, out_done) = read(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
        4 << 20,
    );
    let (err, err_done) = read(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
        64 << 10,
    );
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                #[cfg(unix)]
                if let Ok(pid) = i32::try_from(child.id()) {
                    // SAFETY: 只是给我们自己建的进程组发信号。
                    unsafe {
                        libc::kill(-pid, libc::SIGKILL);
                    }
                }
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let status = status.ok_or(RunError::TimedOut)?;
    let wait = Duration::from_secs(2);
    let whole = out_done.recv_timeout(wait).is_ok();
    let _ = err_done.recv_timeout(wait);
    let take = |b: &std::sync::Mutex<Vec<u8>>| std::mem::take(&mut *b.lock().expect("pipe"));
    Ok((status, whole.then(|| take(&out)), take(&err)))
}

/// GitHub issue（ADE F2）：`number` 为 0 列出开着的（最多 50 个），否则看这一个（正文、最近 5 条评论）。
/// 外来的字：去掉控制字符，正文最多 32 KiB、每条评论最多 4 KiB。
pub(crate) fn issues(dir: &Path, number: u64) -> Result<Vec<term_proto::msg::IssueInfo>, String> {
    if !dir.is_absolute() {
        return Err(berth_i18n::tr!("要给绝对路径").into());
    }
    let gh = locate_gh().ok_or_else(|| berth_i18n::tr!("没有找到 gh（GitHub CLI）").to_string())?;
    let n = number.to_string();
    let args: Vec<&str> = match number {
        0 => vec![
            "issue",
            "list",
            "--state",
            "open",
            "--limit",
            "50",
            "--json",
            "number,title,labels,url",
        ],
        _ => vec![
            "issue",
            "view",
            &n,
            "--json",
            "number,title,body,labels,url,comments",
        ],
    };
    let (ok, out, err) =
        run_gh(&gh, dir, &args).ok_or_else(|| berth_i18n::tr!("gh 没有回答").to_string())?;
    if !ok {
        return Err(String::from_utf8_lossy(&err)
            .trim()
            .chars()
            .take(500)
            .collect());
    }
    let v: serde_json::Value = serde_json::from_slice(&out).map_err(|e| e.to_string())?;
    let clean = |s: &str, max: usize| -> String {
        berth_client::prompts::no_bidi(s)
            .chars()
            .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
            .take(max)
            .collect()
    };
    let one = |v: &serde_json::Value| term_proto::msg::IssueInfo {
        number: v["number"].as_u64().unwrap_or(0),
        title: clean(v["title"].as_str().unwrap_or(""), 300).replace('\n', " "),
        body: clean(v["body"].as_str().unwrap_or(""), 32 * 1024),
        labels: v["labels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|l| l["name"].as_str().map(|n| clean(n, 60)))
            .collect(),
        url: clean(v["url"].as_str().unwrap_or(""), 300),
        comments: {
            let all: Vec<String> = v["comments"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| {
                    let who = c["author"]["login"].as_str().unwrap_or("?");
                    format!(
                        "{}: {}",
                        clean(who, 60),
                        clean(c["body"].as_str().unwrap_or(""), 4096)
                    )
                })
                .collect();
            let skip = all.len().saturating_sub(5);
            all.into_iter().skip(skip).collect()
        },
    };
    Ok(match &v {
        serde_json::Value::Array(a) => a.iter().map(one).collect(),
        single => vec![one(single)],
    })
}

/// 有 `gh` 并且能用 github.com。
fn ready_gh() -> Option<PathBuf> {
    let gh = locate_gh()?;
    let home = std::env::temp_dir();
    // 只看 github.com：别的主机上的旧令牌失效时，`gh auth status` 整体也会失败（终审）。
    let args = ["auth", "status", "--hostname", "github.com"];
    matches!(run_gh(&gh, &home, &args), Some((true, _, _))).then_some(gh)
}

/// 问一次的结果。
#[derive(Debug, PartialEq)]
pub(crate) enum Asked {
    /// 有 PR，或者明确说了没有（None）。
    Pr(Option<PrState>),
    /// 这个仓库不在 GitHub 上：很久之后再问。
    NotGitHub,
    /// 没问成（离线、限流、超时）：保留上次的。
    Failed,
    /// `gh` 起不来（被卸载了？）：重新找。
    Gone,
}

/// 问 `dir` 所在分支的 PR。
fn view(gh: &Path, dir: &Path) -> Asked {
    let fields = "number,state,isDraft,url,statusCheckRollup";
    if !gh.is_file() {
        return Asked::Gone;
    }
    match run_gh(gh, dir, &["pr", "view", "--json", fields]) {
        Some((true, out, _)) => Asked::Pr(parse(&out)),
        Some((false, _, err)) => classify(&String::from_utf8_lossy(&err)),
        None => Asked::Failed,
    }
}

/// `gh pr view` 失败时说了什么。
pub(crate) fn classify(err: &str) -> Asked {
    let err = err.to_ascii_lowercase();
    if err.contains("no pull requests found") || err.contains("no open pull requests") {
        Asked::Pr(None)
    } else if err.contains("none of the git remotes") || err.contains("not a git repository") {
        Asked::NotGitHub
    } else {
        Asked::Failed
    }
}

/// `gh pr view --json number,state,isDraft,url,statusCheckRollup` 的输出。
pub(crate) fn parse(json: &[u8]) -> Option<PrState> {
    let v: serde_json::Value = serde_json::from_slice(json).ok()?;
    let text = |o: &serde_json::Value, k: &str| {
        o.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
    };
    let mut pr = PrState {
        number: u32::try_from(v.get("number")?.as_u64()?).ok()?,
        state: text(&v, "state"),
        draft: v.get("isDraft").and_then(|x| x.as_bool()).unwrap_or(false),
        url: text(&v, "url"),
        ..Default::default()
    };
    for c in v
        .get("statusCheckRollup")
        .and_then(|x| x.as_array())
        .into_iter()
        .flatten()
    {
        // CheckRun：status + conclusion；StatusContext：state。
        let (name, verdict) = match text(c, "__typename").as_str() {
            "StatusContext" => (text(c, "context"), text(c, "state")),
            _ if text(c, "status") != "COMPLETED" => (text(c, "name"), "PENDING".to_string()),
            _ => (text(c, "name"), text(c, "conclusion")),
        };
        match verdict.as_str() {
            "SUCCESS" | "NEUTRAL" | "SKIPPED" => pr.passed += 1,
            "FAILURE" | "ERROR" | "TIMED_OUT" | "CANCELLED" | "ACTION_REQUIRED"
            | "STARTUP_FAILURE" => {
                pr.failed += 1;
                if pr.failed_names.len() < MAX_FAILED_NAMES {
                    pr.failed_names.push(clean(&name));
                }
            }
            _ => pr.pending += 1,
        }
    }
    Some(pr)
}

/// 别人起的名字：去掉控制字符与看不见的格式字符（改变书写方向、零宽的），最多 200 个字。
fn clean(name: &str) -> String {
    let invisible = |c: char| matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}');
    name.chars()
        .filter(|c| !c.is_control() && !invisible(*c))
        .take(200)
        .collect()
}

/// `secs` 上下浮动 10%（不让所有 worktree 挤在同一刻问）。
fn jittered(secs: u64) -> Duration {
    use std::hash::BuildHasher;
    // 每次新的随机种子（macOS 的时钟只到微秒，拿纳秒的尾数当随机数总是 0）。
    let r = std::collections::hash_map::RandomState::new().hash_one(Instant::now());
    let frac = (r % 1000) as f64 / 1000.0;
    Duration::from_secs_f64(secs as f64 * (0.9 + 0.2 * frac))
}

/// 这条命令跑完可能改了 PR：马上问一次。`a && b`、`X=1 git push`、`git -C dir push` 都算。
pub(crate) fn touches_pr(cmdline: &str) -> bool {
    cmdline.split(['&', '|', ';']).any(|part| {
        let mut words = part
            .split_whitespace()
            .skip_while(|w| w.contains('=') && !w.starts_with('-'));
        match words.next() {
            Some("gh") => words.next() == Some("pr"),
            Some("git") => {
                let mut rest = words;
                while let Some(w) = rest.next() {
                    match w {
                        "-C" | "-c" => {
                            rest.next();
                        }
                        w if w.starts_with('-') => {}
                        w => return w == "push",
                    }
                }
                false
            }
            _ => false,
        }
    })
}

impl Daemon {
    /// 开始定时看（daemon 起来时调一次）。
    pub(crate) fn pr_start(&self) {
        self.pr_tick_later(Duration::from_secs(2));
    }

    fn pr_tick_later(&self, after: Duration) {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            let _ = tx.send(ToDaemon::Continue(Box::new(|d: &mut Daemon| d.pr_tick())));
        });
    }

    /// `gh` 用不了了：撤掉显示着的 PR，下次重新找。
    fn pr_lost(&mut self) {
        self.prs.gh = None;
        let ids: Vec<String> = self
            .wt
            .rt
            .iter()
            .filter(|(_, r)| r.pr.is_some())
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            if let Some(r) = self.wt.rt.get_mut(&id) {
                r.pr = None;
            }
            self.wt_touch(&id);
        }
    }

    /// worktree 换了分支（或分离了）：旧分支的 PR 撤掉，下次就问新的（终审 I2）。
    pub(crate) fn pr_branch_changed(&mut self, worktree: &str) {
        self.prs.due.remove(worktree);
        if let Some(r) = self.wt.rt.get_mut(worktree) {
            r.pr = None;
        }
    }

    /// `worktree` 里刚跑完 `git push` / `gh pr …`：过一会儿就问（push 之后 GitHub 要一点时间）。
    pub(crate) fn pr_soon(&mut self, worktree: &str) {
        if worktree.is_empty() {
            return;
        }
        // 先前没找到 `gh`（或没登录）：用户可能刚登录，马上再找一次。
        if matches!(self.prs.gh, Some(None)) {
            self.prs.gh = None;
        }
        self.prs.due.insert(
            worktree.to_string(),
            Instant::now() + Duration::from_secs(3),
        );
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(4)).await;
            let _ = tx.send(ToDaemon::Continue(Box::new(|d: &mut Daemon| d.pr_check())));
        });
    }

    fn pr_tick(&mut self) {
        self.pr_tick_later(TICK);
        self.pr_check();
    }

    /// 有到时候的就问。
    fn pr_check(&mut self) {
        if self.prs.running {
            return;
        }
        let gh = match &self.prs.gh {
            Some(Some(gh)) => gh.clone(),
            Some(None) if self.prs.checked.is_some_and(|t| t.elapsed() < RECHECK) => return,
            _ => {
                // 找一次 `gh`、看登录了没有（在后台线程里）。
                if self.state.worktrees().next().is_none() {
                    return;
                }
                self.prs.running = true;
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let gh = tokio::task::spawn_blocking(ready_gh).await.ok().flatten();
                    let done: Cont = Box::new(move |d: &mut Daemon| {
                        d.prs.running = false;
                        d.prs.checked = Some(Instant::now());
                        let found = gh.is_some();
                        d.prs.gh = Some(gh);
                        if found {
                            d.pr_check();
                        }
                    });
                    let _ = tx.send(ToDaemon::Continue(done));
                });
                return;
            }
        };
        let now = Instant::now();
        // 不在了的 worktree 不再记着。
        let known: std::collections::HashSet<String> =
            self.state.worktrees().map(|w| w.id.clone()).collect();
        self.prs.due.retain(|id, _| known.contains(id));
        // 问的时候记下分支：回来时分支换了，结果作废（终审 I2）。
        let due: Vec<(String, String, PathBuf)> = self
            .state
            .worktrees()
            .filter(|w| !w.branch.is_empty() && w.progress.is_none())
            .filter(|w| self.prs.due.get(&w.id).is_none_or(|t| *t <= now))
            .take(PER_TICK)
            .map(|w| (w.id.clone(), w.branch.clone(), PathBuf::from(&w.path)))
            .collect();
        if due.is_empty() {
            return;
        }
        self.prs.running = true;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let found = tokio::task::spawn_blocking(move || {
                due.into_iter()
                    .map(|(id, branch, dir)| (id, branch, view(&gh, &dir)))
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            let done: Cont = Box::new(move |d: &mut Daemon| d.pr_found(found));
            let _ = tx.send(ToDaemon::Continue(done));
        });
    }

    fn pr_found(&mut self, found: Vec<(String, String, Asked)>) {
        self.prs.running = false;
        let window = self.conn_kinds.values().any(|k| *k == ClientKind::App);
        for (id, branch, asked) in found {
            if self.state.worktree(&id).is_none_or(|w| w.branch != branch) {
                self.prs.due.remove(&id);
                continue;
            }
            let old = self.wt.rt.get(&id).and_then(|r| r.pr.clone());
            // 有打开的 PR 才常问；没有 PR 的分支等 `git push` / `gh pr create` 来提醒（终审 I3）。
            let (pr, every) = match asked {
                Asked::Pr(Some(p)) if matches!(p.state.as_str(), "MERGED" | "CLOSED") => {
                    (Some(p), ENDED)
                }
                Asked::Pr(Some(p)) => (Some(p), if window { WITH_WINDOW } else { WITHOUT_WINDOW }),
                Asked::Pr(None) => (None, WITHOUT_WINDOW),
                Asked::NotGitHub => (None, ENDED),
                Asked::Failed => (
                    old.clone(),
                    if window { WITH_WINDOW } else { WITHOUT_WINDOW },
                ),
                Asked::Gone => {
                    // `gh` 不在了：重新找，显示着的都撤掉。
                    self.pr_lost();
                    return;
                }
            };
            self.prs
                .due
                .insert(id.clone(), Instant::now() + jittered(every));
            if pr != old {
                self.wt.rt.entry(id.clone()).or_default().pr = pr;
                self.wt_touch(&id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_are_counted() {
        let json = br#"{"number":12,"state":"OPEN","isDraft":true,"url":"https://github.com/o/r/pull/12",
            "statusCheckRollup":[
              {"__typename":"CheckRun","name":"test (ubuntu)","status":"COMPLETED","conclusion":"FAILURE"},
              {"__typename":"CheckRun","name":"lint","status":"COMPLETED","conclusion":"SUCCESS"},
              {"__typename":"CheckRun","name":"build","status":"IN_PROGRESS","conclusion":""},
              {"__typename":"StatusContext","context":"ci/legacy","state":"ERROR"},
              {"__typename":"StatusContext","context":"deploy","state":"PENDING"},
              {"__typename":"CheckRun","name":"docs","status":"COMPLETED","conclusion":"SKIPPED"}
            ]}"#;
        let pr = parse(json).unwrap();
        assert_eq!((pr.number, pr.state.as_str(), pr.draft), (12, "OPEN", true));
        assert_eq!((pr.passed, pr.failed, pr.pending), (2, 2, 2));
        assert_eq!(pr.failed_names, ["test (ubuntu)", "ci/legacy"]);
        assert_eq!(parse(b"not json"), None);
        assert_eq!(parse(br#"{"state":"OPEN"}"#), None);
    }

    #[test]
    fn push_and_pr_commands_trigger_a_refresh() {
        assert!(touches_pr("git push -u origin feat/x"));
        assert!(touches_pr("  gh pr create --fill"));
        assert!(touches_pr("cd a && git push"));
        assert!(touches_pr("GIT_TRACE=1 git -C sub push"));
        assert!(touches_pr("git -c http.x=y push"));
        assert!(!touches_pr("git status; echo push"));
        assert!(!touches_pr("git pushd"));
        assert!(!touches_pr("echo git push"));
    }

    #[test]
    fn jitter_stays_within_ten_percent() {
        let all: Vec<f64> = (0..200).map(|_| jittered(100).as_secs_f64()).collect();
        assert!(all.iter().all(|d| (90.0..=110.0).contains(d)), "{all:?}");
        // 真的在变（终审：macOS 上曾经总是 90）。
        assert!(all.iter().any(|d| *d > 95.0) && all.iter().any(|d| *d < 105.0));
        assert!(all.iter().any(|d| (*d - all[0]).abs() > 0.5));
    }

    #[test]
    fn gh_errors_are_told_apart() {
        assert_eq!(
            classify("no pull requests found for branch \"x\""),
            Asked::Pr(None)
        );
        assert_eq!(
            classify(
                "none of the git remotes configured for this repository point to a known GitHub host"
            ),
            Asked::NotGitHub
        );
        assert_eq!(
            classify("error connecting to api.github.com"),
            Asked::Failed
        );
        assert_eq!(clean("a\u{202e}b\u{200b}c\u{7}"), "abc");
    }
}

/// 一个「句柄关了就结束里面所有进程」的 Job（Windows）。待 Windows 实机验收。
// shortcut: 进程起来之后才放进 Job，中间有极短的空当它起的子进程不在里面；要严格时用 CREATE_SUSPENDED 起再恢复。
#[cfg(windows)]
mod job {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    /// 建一个 Job，把 `child` 放进去；失败了（比如它已经在别的不许嵌套的 Job 里）：None，照旧只结束它自己。
    pub fn for_child(child: &std::process::Child) -> Option<OwnedHandle> {
        // SAFETY: 无名 Job、默认安全属性；成功后句柄归我们所有。
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            return None;
        }
        // SAFETY: 上面刚建的句柄。
        let job = unsafe { OwnedHandle::from_raw_handle(job as RawHandle) };
        // SAFETY: 全零是合法初值；指针与长度描述同一个结构体。
        let ok = unsafe {
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(
                job.as_raw_handle() as HANDLE,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const core::ffi::c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        // SAFETY: 两个句柄都有效（子进程的由 Child 持有）。
        let ok = ok != 0
            && unsafe {
                AssignProcessToJobObject(
                    job.as_raw_handle() as HANDLE,
                    child.as_raw_handle() as HANDLE,
                )
            } != 0;
        ok.then_some(job)
    }
}
