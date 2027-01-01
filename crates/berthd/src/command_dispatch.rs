//! daemon 收到的命令（`CommandEnvelope`）：按种类分派（从 daemon.rs 搬来，只搬代码）。

use crate::daemon::*;
use berth_i18n::tr;
use std::time::Duration;
use term_proto::frame_msg::Frame;
use term_proto::msg::*;

impl Daemon {
    pub(crate) fn on_command(&mut self, conn: u64, env: CommandEnvelope) -> Flow {
        use command_envelope::Command;
        let cmd_id = env.cmd_id;
        let epoch = self.state.epoch();
        let Some(cmd) = env.command else {
            self.send(
                conn,
                rejected(cmd_id, Reason::Unsupported, "unknown command", epoch),
            );
            return Flow::Continue;
        };
        if let Command::StopDaemon(_) = cmd {
            self.ack(conn, cmd_id, String::new());
            return Flow::Stop;
        }
        if let Command::NewPane(np) = cmd {
            self.new_pane_near(conn, cmd_id, np);
            return Flow::Continue;
        }
        if self.tab_command(conn, cmd_id, &cmd) {
            return Flow::Continue;
        }
        // 窗口布局改成存在标签里（工作区与标签页规格）：旧窗口发来的照样答应，不存。
        if let Command::SaveLayout(_) = cmd {
            self.ack(conn, cmd_id, String::new());
            return Flow::Continue;
        }
        if let Command::OpenLayout(o) = cmd {
            let window = o.window.unwrap_or_default();
            let checked = crate::layouts::check(&SaveLayout {
                windows: vec![window.clone()],
            });
            // 交给一个窗口：正看着东西的那个，没有就随便一个。
            let focused = self.focus.keys().copied();
            let apps = self
                .conn_kinds
                .iter()
                .filter(|(_, k)| **k == ClientKind::App);
            let target = focused
                .chain(apps.map(|(c, _)| *c))
                .find(|c| self.conn_kinds.get(c) == Some(&ClientKind::App));
            match (checked, target) {
                (Err(msg), _) => self.send(conn, rejected(cmd_id, Reason::Invalid, msg, epoch)),
                (Ok(()), None) => {
                    let why = tr!("没有开着的 Berth 窗口");
                    self.send(conn, rejected(cmd_id, Reason::NotFound, why, epoch));
                }
                (Ok(()), Some(app)) => {
                    let op = term_proto::msg::state_op::Op::OpenWindow(window);
                    let ops = vec![term_proto::msg::StateOp { op: Some(op) }];
                    let patch = term_proto::msg::StatePatch { epoch, ops };
                    self.send(app, Frame::StatePatch(patch));
                    self.ack(conn, cmd_id, String::new());
                }
            }
            return Flow::Continue;
        }
        if let Command::RespawnPane(r) = cmd {
            self.respawn_pane(conn, cmd_id, r);
            return Flow::Continue;
        }
        if let Command::Restore(r) = cmd {
            // 「以后自动恢复」只认窗口发来的（CLI 不提供这个命令）。
            let window = self.conn_kinds.get(&conn) == Some(&ClientKind::App);
            if window && !r.auto.is_empty() {
                let known = |a: &String| matches!(a.as_str(), "claude" | "codex");
                self.auto_resume
                    .extend(r.auto.iter().filter(|a| known(a)).cloned());
                self.save_auto_resume();
            }
            let ids = |list: &[String], d: &Daemon| -> Vec<String> {
                list.iter().filter_map(|p| d.find(p).ok()).collect()
            };
            for id in ids(&r.discard, self) {
                if self.state.pane(&id).is_some_and(|p| p.restorable) {
                    self.remove(&id);
                }
            }
            for id in ids(&r.restore, self) {
                self.restore_pane(&id);
            }
            self.ack(conn, cmd_id, String::new());
            return Flow::Continue;
        }
        if let Command::UndoClose(u) = cmd {
            match self.undo_close(&u.pane) {
                Ok(id) => self.ack(conn, cmd_id, id),
                Err((reason, why)) => self.send(conn, rejected(cmd_id, reason, why, epoch)),
            }
            return Flow::Continue;
        }
        if let Command::Hook(h) = cmd {
            // 挂起的 Feed 请求在回答、超时或撤回时才回复。
            self.handle_hook(conn, cmd_id, &h);
            return Flow::Continue;
        }
        if let Command::SetFocus(f) = cmd {
            if f.pane.is_empty() {
                self.focus.remove(&conn);
            } else {
                // 用户转去看挂着卡片的 pane：交还给 agent 自己的界面（审查 I4）。
                let gone = self.feeds.take_pane_hooks(&f.pane);
                self.feed_close(gone, "withdrawn");
                self.focus.insert(conn, f.pane);
            }
            // 窗口回到前面：顺便看看仓库的 worktree 有没有在外面变过（S3c，节流）。
            self.scan_on_focus();
            self.ack(conn, cmd_id, String::new());
            return Flow::Continue;
        }
        if let Command::AnswerFeed(a) = cmd {
            // pane 里的进程（可能是被注入的 agent）不能批准自己或别的在跑的 agent 的请求（审查 I1）。
            if let Some(reason) = self.answer_refused(conn, a.id) {
                self.send(conn, rejected(cmd_id, Reason::Invalid, reason, epoch));
                return Flow::Continue;
            }
            match self.answer_feed(&a) {
                Ok(pane) => self.ack(conn, cmd_id, pane),
                Err((reason, msg)) => self.send(conn, rejected(cmd_id, reason, msg, epoch)),
            }
            return Flow::Continue;
        }
        if let Command::MarkSeen(m) = cmd {
            match self.find(&m.pane) {
                Ok(id) => {
                    if let Some(rt) = self.panes.get_mut(&id)
                        && rt.agent.mark_seen(m.unseen)
                    {
                        self.publish_status(&id, true);
                    }
                    let changes = self.inbox.mark_pane(&id, !m.unseen);
                    self.inbox_commit(changes);
                    self.ack(conn, cmd_id, id);
                }
                Err((reason, msg)) => self.send(conn, rejected(cmd_id, reason, msg, epoch)),
            }
            return Flow::Continue;
        }
        if let Command::MarkRead(m) = cmd {
            let changes = self.inbox.mark(&m.ids, !m.unread);
            self.inbox_commit(changes);
            self.ack(conn, cmd_id, String::new());
            return Flow::Continue;
        }
        if let Command::NotifyTest(n) = cmd {
            // 在哪个 pane 里跑的只用来填内容，认不出来就空着。
            let pane = self.find(&n.pane).unwrap_or_default();
            self.notify_test(conn, cmd_id, &pane);
            return Flow::Continue;
        }
        if let Command::Notify(n) = cmd {
            let pane = if n.pane.is_empty() {
                String::new()
            } else {
                match self.find(&n.pane) {
                    Ok(id) => id,
                    Err((reason, msg)) => {
                        self.send(conn, rejected(cmd_id, reason, msg, epoch));
                        return Flow::Continue;
                    }
                }
            };
            let turn = self.panes.get(&pane).map_or(0, |rt| rt.agent.status().turn);
            self.inbox_push(crate::inbox::NewItem {
                pane: pane.clone(),
                kind: AttentionKind::Notification,
                title: n.title,
                body: n.body,
                origin: AttentionOrigin::Cli,
                turn,
            });
            self.ack(conn, cmd_id, pane);
            return Flow::Continue;
        }
        let pane = match &cmd {
            Command::ClosePane(c) => &c.pane,
            Command::SetTitle(c) => &c.pane,
            Command::ClaimSizeOwner(c) => &c.pane,
            Command::ToggleBookmark(c) => &c.pane,
            Command::SleepPane(c) => &c.pane,
            Command::WakePane(c) => &c.pane,
            Command::NewPane(_)
            | Command::StopDaemon(_)
            | Command::Hook(_)
            | Command::MarkSeen(_)
            | Command::MarkRead(_)
            | Command::Notify(_)
            | Command::AnswerFeed(_)
            | Command::SetFocus(_)
            | Command::UndoClose(_)
            | Command::RespawnPane(_)
            | Command::OpenLayout(_)
            | Command::SaveLayout(_)
            | Command::NotifyTest(_)
            | Command::TabNew(_)
            | Command::TabClose(_)
            | Command::TabSelect(_)
            | Command::TabMove(_)
            | Command::TabSetLayout(_)
            | Command::TabRename(_)
            | Command::SetWorkspaceLevel(_)
            | Command::SaveWindows(_)
            | Command::Restore(_) => unreachable!(),
        };
        let id = match self.find(pane) {
            Ok(id) => id,
            Err((reason, msg)) => {
                self.send(conn, rejected(cmd_id, reason, msg, epoch));
                return Flow::Continue;
            }
        };
        match cmd {
            // 要先看进程、看目录：做完了才回复。
            Command::SleepPane(_) => {
                self.sleep_pane(&id, conn, cmd_id);
                return Flow::Continue;
            }
            Command::WakePane(_) => {
                self.wake_pane(&id, conn, cmd_id);
                return Flow::Continue;
            }
            Command::ClosePane(c) if c.undo => {
                let undo_secs = self.close_with_undo(&id);
                let ack = Ack {
                    cmd_id,
                    epoch: self.state.epoch(),
                    pane: id,
                    undo_secs,
                    ..Default::default()
                };
                let reply = Some(command_reply::Reply::Ack(ack));
                self.send(conn, Frame::CommandReply(CommandReply { reply }));
                return Flow::Continue;
            }
            Command::ClosePane(c) => {
                let grace = match c.grace_ms {
                    0 => DEFAULT_GRACE,
                    ms => Duration::from_millis(u64::from(ms)),
                };
                self.close_pane_now(&id, grace);
            }
            Command::SetTitle(mut c) => {
                // 名字只用来显示：去掉控制字符与改书写方向的字符，最多 80 个字（谁发来的都一样）。
                c.title = clean_name(&c.title);
                // 还在启动的 pane 不在 state 里：记在待发的记录上。
                if let Some(r) = self.pending_recs.get_mut(&id) {
                    r.name = c.title.clone();
                }
                if let Err(e) = self.store.set_title(&id, &c.title) {
                    log::error!("persist: {e}");
                }
                self.extras.entry(id.clone()).or_default().title = c.title.clone();
                self.update(&id, |r| r.name = c.title);
            }
            Command::ClaimSizeOwner(_) => self.update(&id, |r| r.size_owner = Some(conn)),
            Command::ToggleBookmark(c) => {
                let term = self.panes.get_mut(&id).and_then(|rt| rt.term.as_mut());
                let done = term
                    .filter(|t| t.term.history_range().epoch == c.epoch)
                    .and_then(|t| t.term.toggle_bookmark(c.row));
                if done.is_none() {
                    let f = rejected(cmd_id, Reason::Invalid, tr!("这一行打不了书签"), epoch);
                    self.send(conn, f);
                    return Flow::Continue;
                }
                // 没有新输出也要让窗口看到。
                self.flush_pane(&id);
            }
            Command::NewPane(_)
            | Command::StopDaemon(_)
            | Command::Hook(_)
            | Command::MarkSeen(_)
            | Command::MarkRead(_)
            | Command::Notify(_)
            | Command::AnswerFeed(_)
            | Command::SetFocus(_)
            | Command::UndoClose(_)
            | Command::RespawnPane(_)
            | Command::OpenLayout(_)
            | Command::SaveLayout(_)
            | Command::NotifyTest(_)
            | Command::TabNew(_)
            | Command::TabClose(_)
            | Command::TabSelect(_)
            | Command::TabMove(_)
            | Command::TabSetLayout(_)
            | Command::TabRename(_)
            | Command::SetWorkspaceLevel(_)
            | Command::SaveWindows(_)
            | Command::Restore(_) => unreachable!(),
        }
        self.ack(conn, cmd_id, id);
        Flow::Continue
    }
}
