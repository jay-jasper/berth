//! agent 休眠（规格 F）：结束一个闲着的 agent pane 的进程，pane 与最后一屏留着；唤醒时在原来那个 pane 里
//! 重新起 shell，接回会话。只停停了不会丢东西的：下面每一条都满足才行。

use berth_i18n::tr;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use term_proto::frame_msg::Frame;
use term_proto::msg::{AgentState, DetachReason, Detached, NewPane, Reason};

use crate::daemon::{
    CWD_PATIENCE, Cont, DEFAULT_GRACE, Daemon, ToDaemon, is_gateway, rejected, running_as_root,
};
use crate::procs::Family;

/// 自动休眠多久看一次。
pub(crate) const TICK: Duration = Duration::from_secs(300);

impl Daemon {
    /// 能不能现在停掉它：Err 是给用户看的原因。拿不准的都算不能。
    fn can_sleep(&self, id: &str) -> Result<(), String> {
        let rt = self.panes.get(id).ok_or(tr!("pane 已经不在了"))?;
        let rec = self.state.pane(id).ok_or(tr!("pane 已经不在了"))?;
        if rec.asleep {
            return Err(tr!("已经休眠了").into());
        }
        if !rec.alive || !rt.steady() {
            return Err(tr!("pane 正在启动、正在关，或者已经退出").into());
        }
        if self.extras.get(id).and_then(|e| e.resume_line()).is_none() {
            return Err(tr!("没有能接回的 agent 会话").into());
        }
        if running_as_root() {
            return Err(tr!("以 root 运行时不接回会话，也就不能休眠").into());
        }
        if rt.teams {
            return Err(tr!("它在 berth claude-teams 里，单独接不回来").into());
        }
        let state = self.deliverable(id)?;
        if !matches!(state, AgentState::Idle | AgentState::Done) {
            return Err(tr!("agent 没有闲着").into());
        }
        if !rt.agent.settled() {
            return Err(
                tr!("agent 还有后台任务，或者还不知道它停下来没有（等它做完一轮再试）").into(),
            );
        }
        let front = rt.root_pid.and_then(crate::procs::foreground_name);
        if front.as_deref().is_some_and(is_gateway) {
            return Err(tr!("agent 在别的机器上跑，会话接不回来").into());
        }
        let unseen = rec.status.as_ref().is_some_and(|s| s.turn > s.seen_turn);
        if unseen || self.inbox.items().any(|i| i.pane == id && !i.read) {
            return Err(tr!("还有没看过的消息").into());
        }
        if self.watched(id) || !rt.screen.subs.is_empty() {
            return Err(tr!("有窗口正显示着它：先切到别的 pane").into());
        }
        if self.pending_sends.contains_key(id) || self.delivering.contains(id) {
            return Err(tr!("还有排队要发给它的文字").into());
        }
        if rt.agent_at.is_none() {
            return Err(tr!("还不知道哪个进程是 agent（等它做完一轮再试）").into());
        }
        Ok(())
    }

    /// 让它休眠；要先看一遍它终端上的进程，看完才回复请求方（`conn` 0 = 没有）。
    pub(crate) fn sleep_pane(&mut self, id: &str, conn: u64, cmd_id: u64) {
        if let Err(why) = self.can_sleep(id) {
            return self.refuse(conn, cmd_id, why);
        }
        let Some(root) = self.panes.get(id).and_then(|rt| rt.root_pid) else {
            return self.refuse(conn, cmd_id, tr!("pane 正在启动").into());
        };
        let (tx, id) = (self.tx.clone(), id.to_string());
        tokio::spawn(async move {
            let pane = id.clone();
            let look = move || {
                let mut family = crate::procs::family(root, &pane)?;
                // 刚跑完的 hook、状态行一闪就没：有别的程序时隔一会儿再看一次。
                if family.stranger(family.leader).is_some() {
                    std::thread::sleep(Duration::from_millis(500));
                    family = crate::procs::family(root, &pane)?;
                }
                let ours = |pid| {
                    let p = family.all.iter().find(|p| p.pid == pid)?;
                    (!family.is_agents(pid)).then_some(p)
                };
                let mut open = crate::ports::listeners().into_iter();
                let port = open.find_map(|l| Some((ours(l.pid)?.name.clone(), l.port)));
                Some((family, port))
            };
            let look = tokio::task::spawn_blocking(look).await;
            let cont: Cont = Box::new(move |d: &mut Daemon| {
                let result = match look {
                    Ok(Some((family, port))) => d.sleep_now(&id, &family, port),
                    _ => Err(tr!("看不到 pane 里的进程").into()),
                };
                match result {
                    Ok(()) => d.ack(conn, cmd_id, id),
                    Err(why) => d.refuse(conn, cmd_id, why),
                }
            });
            let _ = tx.send(ToDaemon::Continue(cont));
        });
    }

    fn sleep_now(
        &mut self,
        id: &str,
        family: &Family,
        port: Option<(String, u16)>,
    ) -> Result<(), String> {
        // 看的这一会儿里可能变了。
        self.can_sleep(id)?;
        let rt = self.panes.get_mut(id).ok_or(tr!("pane 已经不在了"))?;
        let agent = rt.agent_at.filter(|a| *a == family.leader);
        let agent = agent.ok_or(tr!("前台不是 agent"))?;
        if let Some(name) = family.stranger(agent) {
            return Err(tr!("还有别的程序会跟着停掉（{name}）", name = name));
        }
        if let Some((name, port)) = port {
            return Err(tr!(
                "里面有程序在监听端口（{name} :{port}）",
                name = name,
                port = port
            ));
        }
        let io = rt.io.as_ref().ok_or(tr!("pane 正在启动"))?;
        // 先记下来再动手：daemon 这时没了，下一个接着停完，不会当成 agent 自己退出、把会话忘掉。
        self.store
            .set_resting(id, true)
            .map_err(|e| tr!("记不下来：{e}", e = e))?;
        io.kill(DEFAULT_GRACE);
        (rt.sleeping, rt.wake) = (true, false);
        self.idle_since.remove(id);
        log::info!("pane {id}: going to sleep");
        Ok(())
    }

    fn refuse(&self, conn: u64, cmd_id: u64, why: String) {
        let f = rejected(cmd_id, Reason::Busy, why, self.state.epoch());
        self.send(conn, f);
    }

    /// 休眠的进程真的没了：pane 与画面留着。
    pub(crate) fn fell_asleep(&mut self, id: &str) {
        self.pending_sends.remove(id);
        let Some(rt) = self.panes.get_mut(id) else {
            return;
        };
        let wake = std::mem::take(&mut rt.wake);
        (rt.io, rt.sleeping) = (None, false);
        let attached = rt.attach.take();
        if let Some(conn) = attached {
            let reason = DetachReason::PaneExited as i32;
            self.send(conn, Frame::Detached(Detached { reason }));
        }
        if let Err(e) = self.store.set_resting(id, false) {
            log::error!("persist: {e}");
        }
        self.update(id, |r| {
            (r.alive, r.asleep, r.attached) = (false, true, false);
            r.size_owner = None;
            r.status = None;
            r.ports.clear();
        });
        if wake {
            self.wake_pane(id, 0, 0);
        }
    }

    /// 唤醒；起来了（或起不来）才回复请求方。
    pub(crate) fn wake_pane(&mut self, id: &str, conn: u64, cmd_id: u64) {
        // 还在停：停好了马上醒。
        if let Some(rt) = self.panes.get_mut(id).filter(|rt| rt.sleeping) {
            rt.wake = true;
            return self.ack(conn, cmd_id, id.to_string());
        }
        let rec = self.state.pane(id).cloned();
        let Some(rec) = rec.filter(|r| r.asleep) else {
            // 已经醒着的：没什么要做（连点两下）。
            return match self.state.pane(id).is_some_and(|r| r.alive) {
                true => self.ack(conn, cmd_id, id.to_string()),
                false => self.refuse(conn, cmd_id, tr!("它没有在休眠").into()),
            };
        };
        // 正在醒。
        if self.pending_recs.contains_key(id) || !self.waking.insert(id.to_string()) {
            return self.ack(conn, cmd_id, id.to_string());
        }
        let extra = self.extras.get(id).cloned().unwrap_or_default();
        let dir = match extra.dir.as_str() {
            "" => rec.cwd.clone(),
            d => d.to_string(),
        };
        let line = extra.resume_line();
        let (tx, id) = (self.tx.clone(), id.to_string());
        tokio::spawn(async move {
            let inside = PathBuf::from(&dir).join(".");
            let look = tokio::task::spawn_blocking(move || inside.is_dir());
            let here = matches!(tokio::time::timeout(CWD_PATIENCE, look).await, Ok(Ok(true)));
            let cont: Cont = Box::new(move |d: &mut Daemon| {
                d.waking.remove(&id);
                // 等的时候关掉了、已经用别的办法醒了。
                let asleep = d.state.pane(&id).is_some_and(|r| r.asleep);
                if !asleep || d.pending_recs.contains_key(&id) {
                    return d.refuse(conn, cmd_id, tr!("它已经不在休眠了").into());
                }
                if !here {
                    let how = line.unwrap_or_default();
                    let why = tr!(
                        "打不开 {dir}：目录回来了再点它，或者在别处跑 {how}",
                        dir = dir,
                        how = how
                    );
                    return d.refuse(conn, cmd_id, why);
                }
                let np = NewPane {
                    cwd: dir,
                    cols: u32::from(rec.cols.max(20)),
                    rows: u32::from(rec.rows.max(5)),
                    ..Default::default()
                };
                d.start_respawn(&id, conn, cmd_id, np);
                if let Some(r) = d.pending_recs.get_mut(&id) {
                    r.resume = extra.agent.clone();
                }
                if let Some(rt) = d.panes.get_mut(&id) {
                    rt.woken = true;
                }
                d.type_later(&id, line);
            });
            let _ = tx.send(ToDaemon::Continue(cont));
        });
    }

    /// `[agent] sleep_after_hours`：一直闲着、随时能停的，满了这么久就停。
    pub(crate) fn sleep_idle(&mut self) {
        self.read_config();
        let after = match std::env::var("BERTH_SLEEP_AFTER_MS").map(|v| v.parse()) {
            Ok(Ok(ms)) => Duration::from_millis(ms),
            _ => Duration::from_secs(3600 * u64::from(self.config.sleep_after_hours)),
        };
        if after.is_zero() {
            return self.idle_since.clear();
        }
        let now = Instant::now();
        let ids: Vec<String> = self.panes.keys().cloned().collect();
        self.idle_since.retain(|id, _| ids.contains(id));
        for id in ids {
            if self.can_sleep(&id).is_err() {
                self.idle_since.remove(&id);
                continue;
            }
            let since = *self.idle_since.entry(id.clone()).or_insert(now);
            if now - since >= after {
                self.sleep_pane(&id, 0, 0);
            }
        }
    }
}
