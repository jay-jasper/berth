//! 通知接外部命令（规格 2026-12-21）：该提醒人的时候跑用户配置的命令，内容以 JSON 从 stdin 给。
//! 收件箱新增一条就排一次；等一会儿，期间看过了、撤掉了就不跑。

use berth_i18n::tr;
use std::collections::{HashMap, VecDeque};
use std::process::Command;
use std::time::Duration;

use serde_json::json;
use term_proto::msg::{AgentState, AttentionItem, AttentionKind, AttentionOrigin};

use crate::daemon::{Daemon, ToDaemon};

const TIMEOUT: Duration = Duration::from_secs(30);
/// 同时最多跑几个、最多排几条。
const MAX_RUNNING: usize = 4;
const MAX_QUEUED: usize = 32;

#[derive(Debug, Default)]
pub(crate) struct NotifyCmd {
    /// pane → 在等的最新一条：等的时候又来一条，旧的不跑了。
    latest: HashMap<String, u64>,
    running: usize,
    /// 等着跑的：(收件箱条目, 哪种事)。轮到时再看一次还要不要。
    queue: VecDeque<(u64, &'static str)>,
}

/// 这一条是 `[notify] events` 里的哪一种；None = 不算。
fn event_of(item: &AttentionItem) -> Option<&'static str> {
    match AttentionKind::try_from(item.kind).ok()? {
        AttentionKind::Blocked | AttentionKind::FeedRequest => Some("blocked"),
        AttentionKind::Error => Some("error"),
        AttentionKind::TurnDone => Some("done"),
        // 只算 `berth notify` 发的：终端输出里的通知任何程序都能伪造。
        AttentionKind::Notification if item.origin == AttentionOrigin::Cli as i32 => {
            Some("message")
        }
        AttentionKind::Notification | AttentionKind::Unspecified => None,
    }
}

/// 没跑成的原因。`stderr` 可能带着通知内容（脚本把输入打印出来了）：只给 `--test` 看，不进日志。
#[derive(Debug, PartialEq)]
struct Failed {
    why: String,
    stderr: String,
}

/// 跑一次命令，`text` 从 stdin 给。
fn run(command: &[String], text: &str, timeout: Duration) -> Result<(), Failed> {
    let failed = |why: String| Failed {
        why,
        stderr: String::new(),
    };
    let (program, args) = command
        .split_first()
        .ok_or_else(|| failed(tr!("没有配置 [notify] command").into()))?;
    let exe = crate::prs::locate(program)
        .ok_or_else(|| failed(tr!("找不到 {program}，写全路径试试", program = program)))?;
    let mut cmd = Command::new(exe);
    cmd.args(args)
        // 不是哪个 pane 里的程序。
        .env_remove("BERTH_PANE_ID");
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        cmd.current_dir(home);
    }
    let input = format!("{text}\n").into_bytes();
    let (status, _, err) =
        crate::prs::run_captured(cmd, Some(input), timeout).map_err(|e| match e {
            crate::prs::RunError::Start(e) => failed(tr!("起不来：{e}", e = e)),
            crate::prs::RunError::TimedOut => failed(tr!(
                "{as_secs} 秒没跑完，已结束",
                as_secs = timeout.as_secs()
            )),
        })?;
    if status.success() {
        return Ok(());
    }
    Err(Failed {
        why: status.to_string(),
        stderr: crate::inbox::sanitize(String::from_utf8_lossy(&err).trim(), 1000),
    })
}

/// 跑完（包括线程崩了）就让出名额。
struct Slot(tokio::sync::mpsc::UnboundedSender<ToDaemon>);

impl Drop for Slot {
    fn drop(&mut self) {
        let _ = self.0.send(ToDaemon::Continue(Box::new(|d: &mut Daemon| {
            d.notify.running -= 1;
            d.notify_pump();
        })));
    }
}

fn host() -> String {
    #[cfg(unix)]
    let name = rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .into_owned();
    #[cfg(not(unix))]
    let name = std::env::var("COMPUTERNAME").unwrap_or_default();
    name
}

impl Daemon {
    /// 收件箱新增了一条：种类在配置里就排一次。
    pub(crate) fn notify_later(&mut self, item: &AttentionItem) {
        let Some(event) = event_of(item) else {
            return;
        };
        // 改了配置不用重启。
        self.read_config();
        if self.config.notify_command.is_empty()
            || !self.config.notify_events.iter().any(|e| e == event)
        {
            return;
        }
        if !item.pane.is_empty() {
            self.notify.latest.insert(item.pane.clone(), item.id);
        }
        let wait = Duration::from_secs(self.config.notify_delay_secs.into());
        let (tx, id, pane) = (self.tx.clone(), item.id, item.pane.clone());
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            let _ = tx.send(ToDaemon::Continue(Box::new(move |d: &mut Daemon| {
                d.notify_due(id, &pane, event);
            })));
        });
    }

    /// 等够了：没有更新的一条才排上。
    fn notify_due(&mut self, id: u64, pane: &str, event: &'static str) {
        if !pane.is_empty() {
            if self.notify.latest.get(pane) != Some(&id) {
                return;
            }
            self.notify.latest.remove(pane);
        }
        if self.notify.queue.len() >= MAX_QUEUED {
            log::warn!("notify: too many waiting, dropping the oldest");
            self.notify.queue.pop_front();
        }
        self.notify.queue.push_back((id, event));
        self.notify_pump();
    }

    /// 现在还该不该说这一条：没看过、没撤掉、没人正看着那个 pane；说「在等人」的，agent 还真在等。
    fn notify_wanted(&self, id: u64, event: &str) -> Option<AttentionItem> {
        let item = self.inbox.items().find(|i| i.id == id && !i.read)?;
        let waiting = event != "blocked" || self.agent_state(&item.pane) == AgentState::Blocked;
        // 没有 pane 的（在 pane 外面跑的 `berth notify`）谈不上正看着。
        let watched = !item.pane.is_empty() && self.watched(&item.pane);
        (waiting && !watched).then(|| item.clone())
    }

    fn notify_pump(&mut self) {
        while self.notify.running < MAX_RUNNING
            && let Some((id, event)) = self.notify.queue.pop_front()
        {
            let command = self.config.notify_command.clone();
            let Some(item) = self.notify_wanted(id, event) else {
                continue;
            };
            // 等的时候关掉了。
            if command.is_empty() {
                continue;
            }
            let text = self.notify_text(&item, event);
            self.notify.running += 1;
            let slot = Slot(self.tx.clone());
            std::thread::spawn(move || {
                let _slot = slot;
                if let Err(e) = run(&command, &text, TIMEOUT) {
                    log::warn!("notify: {}: {}", command[0], e.why);
                }
            });
        }
    }

    /// 给命令的那一行 JSON：只加字段、不改含义，没有的是空字符串。
    fn notify_text(&self, item: &AttentionItem, event: &str) -> String {
        let rec = self.state.pane(&item.pane);
        let clean = |s: &str| crate::inbox::sanitize(s, crate::inbox::TEXT_MAX);
        let name = rec.map(|r| {
            [&r.name, &r.summary, &r.title]
                .into_iter()
                .find(|s| !s.is_empty())
                .map_or_else(|| self.command_name(&item.pane), |s| clean(s))
        });
        let cwd = rec.map(|r| match r.now_in.is_empty() {
            true => r.cwd.clone(),
            false => r.now_in.clone(),
        });
        json!({
            "event": event,
            "title": item.title,
            "body": item.body,
            // `terminal`：来自终端输出，任何程序都能写。
            "source": match AttentionOrigin::try_from(item.origin) {
                Ok(AttentionOrigin::Hook) => "hook",
                Ok(AttentionOrigin::TerminalOutput) => "terminal",
                Ok(AttentionOrigin::Cli) => "cli",
                _ => "",
            },
            "pane": item.pane,
            "name": name.unwrap_or_default(),
            "agent": clean(&self.agent_name(&item.pane)),
            "cwd": cwd.unwrap_or_default(),
            "branch": rec.map(|r| self.state.branch_of(&r.worktree)).unwrap_or_default(),
            "host": host(),
            "time": item.created_unix_ms / 1000,
        })
        .to_string()
    }

    /// `berth notify --test`：不管 `events` 与延迟，立刻跑一次，跑完再回复。
    pub(crate) fn notify_test(&mut self, conn: u64, cmd_id: u64, pane: &str) {
        self.read_config();
        let item = AttentionItem {
            pane: pane.to_string(),
            title: tr!("Berth 测试通知").into(),
            body: tr!("收到这条说明 [notify] command 能用").into(),
            origin: AttentionOrigin::Cli as i32,
            created_unix_ms: crate::daemon::now_unix_ms(),
            ..Default::default()
        };
        let text = self.notify_text(&item, "message");
        let command = self.config.notify_command.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = run(&command, &text, TIMEOUT).map_err(|e| match e.stderr.is_empty() {
                true => e.why,
                false => tr!("{why}：{stderr}", why = e.why, stderr = e.stderr),
            });
            let _ = tx.send(ToDaemon::Continue(Box::new(move |d: &mut Daemon| {
                d.reply_test(conn, cmd_id, result);
            })));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: AttentionKind, origin: AttentionOrigin) -> AttentionItem {
        AttentionItem {
            kind: kind as i32,
            origin: origin as i32,
            ..Default::default()
        }
    }

    #[test]
    fn only_things_worth_a_push_count() {
        use AttentionKind as K;
        use AttentionOrigin as O;
        assert_eq!(event_of(&item(K::Blocked, O::Hook)), Some("blocked"));
        assert_eq!(event_of(&item(K::Error, O::Hook)), Some("error"));
        assert_eq!(event_of(&item(K::TurnDone, O::Hook)), Some("done"));
        assert_eq!(event_of(&item(K::Notification, O::Cli)), Some("message"));
        assert_eq!(event_of(&item(K::Notification, O::TerminalOutput)), None);
    }

    #[cfg(unix)]
    #[test]
    fn failures_say_why() {
        let sh = |s: &str| vec!["/bin/sh".to_string(), "-c".into(), s.into()];
        let run = |c: &[String], text| run(c, text, Duration::from_secs(10));
        assert_eq!(run(&sh("read x; test \"$x\" = hi"), "hi"), Ok(()));
        // 放到后台的活占着管道：不算失败，也不吞掉已经说了的原因。
        assert_eq!(run(&sh("cat >/dev/null; sleep 4 & exit 0"), "x"), Ok(()));
        let e = run(&sh("echo oops >&2; sleep 4 & exit 3"), "x").unwrap_err();
        assert!(e.why.contains('3') && e.stderr == "oops", "{e:?}");
        let e = run(&["no-such-program-here".into()], "x").unwrap_err();
        assert!(e.why.contains("找不到"), "{e:?}");
        let e = run(&["/etc/hosts".into()], "x").unwrap_err();
        assert!(e.why.contains("起不来"), "{e:?}");
        assert!(run(&[], "x").unwrap_err().why.contains("没有配置"));
    }

    #[cfg(unix)]
    #[test]
    fn a_hung_command_is_ended_with_its_children() {
        let mark = std::env::temp_dir().join(format!("berth-nc-{}", std::process::id()));
        let script = format!("(sleep 2; touch '{}') & sleep 30", mark.display());
        let hung = ["/bin/sh".to_string(), "-c".into(), script];
        let e = run(&hung, "x", Duration::from_millis(300)).unwrap_err();
        assert!(e.why.contains("没跑完"), "{e:?}");
        std::thread::sleep(Duration::from_millis(2500));
        assert!(!mark.exists(), "the child went on");
    }
}
