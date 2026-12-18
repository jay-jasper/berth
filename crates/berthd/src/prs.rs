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
    let name = if cfg!(windows) { "gh.exe" } else { "gh" };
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
    }
    dirs.into_iter().map(|d| d.join(name)).find(|p| p.is_file())
}

/// 跑一次 `gh`：(退出码是 0, 标准输出)。起不来、超时为 None。
fn run_gh(gh: &Path, dir: &Path, args: &[&str]) -> Option<(bool, Vec<u8>)> {
    use std::io::Read;
    let mut cmd = Command::new(gh);
    cmd.args(args)
        .current_dir(dir)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // 不弹控制台窗口。
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.by_ref().take(4 << 20).read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + GH_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let buf = reader.join().unwrap_or_default();
    status.map(|s| (s.success(), buf))
}

/// 有 `gh` 并且登录了。
fn ready_gh() -> Option<PathBuf> {
    let gh = locate_gh()?;
    let home = std::env::temp_dir();
    matches!(run_gh(&gh, &home, &["auth", "status"]), Some((true, _))).then_some(gh)
}

/// 问 `dir` 所在分支的 PR。Ok(None)：没有 PR（或不是 GitHub 的仓库）；Err：没问成（超时、起不来），保留上次的。
fn view(gh: &Path, dir: &Path) -> Result<Option<PrState>, ()> {
    let fields = "number,state,isDraft,url,statusCheckRollup";
    match run_gh(gh, dir, &["pr", "view", "--json", fields]) {
        Some((true, out)) => Ok(parse(&out)),
        Some((false, _)) => Ok(None),
        None => Err(()),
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
                    pr.failed_names
                        .push(name.chars().filter(|c| !c.is_control()).take(200).collect());
                }
            }
            _ => pr.pending += 1,
        }
    }
    Some(pr)
}

/// `secs` 上下浮动 10%（不让所有 worktree 挤在同一刻问）。
fn jittered(secs: u64) -> Duration {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let frac = f64::from(nanos % 1000) / 1000.0;
    Duration::from_secs_f64(secs as f64 * (0.9 + 0.2 * frac))
}

/// 这条命令跑完可能改了 PR：马上问一次。
pub(crate) fn touches_pr(cmdline: &str) -> bool {
    let words: Vec<&str> = cmdline.split_whitespace().collect();
    matches!(words.as_slice(), ["git", "push", ..] | ["gh", "pr", ..])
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

    /// `worktree` 里刚跑完 `git push` / `gh pr …`：过一会儿就问（push 之后 GitHub 要一点时间）。
    pub(crate) fn pr_soon(&mut self, worktree: &str) {
        if worktree.is_empty() {
            return;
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
        let due: Vec<(String, PathBuf)> = self
            .state
            .worktrees()
            .filter(|w| !w.branch.is_empty() && w.progress.is_none())
            .filter(|w| self.prs.due.get(&w.id).is_none_or(|t| *t <= now))
            .take(PER_TICK)
            .map(|w| (w.id.clone(), PathBuf::from(&w.path)))
            .collect();
        if due.is_empty() {
            return;
        }
        self.prs.running = true;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let found = tokio::task::spawn_blocking(move || {
                due.into_iter()
                    .map(|(id, dir)| (id, view(&gh, &dir)))
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            let done: Cont = Box::new(move |d: &mut Daemon| d.pr_found(found));
            let _ = tx.send(ToDaemon::Continue(done));
        });
    }

    fn pr_found(&mut self, found: Vec<(String, Result<Option<PrState>, ()>)>) {
        self.prs.running = false;
        let window = self.conn_kinds.values().any(|k| *k == ClientKind::App);
        for (id, r) in found {
            if self.state.worktree(&id).is_none() {
                self.prs.due.remove(&id);
                continue;
            }
            let old = self.wt.rt.get(&id).and_then(|r| r.pr.clone());
            let pr = r.unwrap_or_else(|()| old.clone());
            let every = match pr.as_ref().map(|p| p.state.as_str()) {
                Some("MERGED" | "CLOSED") => ENDED,
                _ if window => WITH_WINDOW,
                _ => WITHOUT_WINDOW,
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
        assert!(!touches_pr("git pushd"));
        assert!(!touches_pr("echo git push"));
    }

    #[test]
    fn jitter_stays_within_ten_percent() {
        let d = jittered(100).as_secs_f64();
        assert!((90.0..=110.0).contains(&d), "{d}");
    }
}
