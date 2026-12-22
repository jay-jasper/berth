//! 编排协议（P4 K，规格 2026-12-22）：Task 是一件活，Dispatch 是把它交给一个 worker pane 的一次投递。
//! 投递等 worker 的 agent 空闲再粘贴、回车；worker 用 `berth task done` 交回执；回执到了、或者 worker 这一轮
//! 结束了却没交，就往协调者（开这件活的 pane）里送一行，叫醒它。记录存进 SQLite，daemon 重启后还在。

use berth_i18n::tr;
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use prost::Message;
use term_proto::msg::{
    AgentState, DispatchInfo, DispatchState, Reason, TaskInfo, TaskReply, TaskRequest, response,
    task_request::Op,
};

use crate::daemon::{Cont, Daemon, ToDaemon, now_unix_ms};

/// 回执最多多长。
const MAX_RESULT: usize = 64 * 1024;
/// 最多留多少件活（旧的删掉）。
const MAX_TASKS: usize = 1000;
/// 排着队等 worker 空闲，最多等多久。
const QUEUE_TIMEOUT: Duration = Duration::from_secs(1800);
/// 粘贴之后等 agent 接手（开始干活或轮数变了）最多多久；这期间不往同一个 pane 里再粘。
const PASTE_GRACE: Duration = Duration::from_secs(10);
/// 一个协调者最多攒多少句没送出去的话（旧的丢掉）。
const MAX_NOTES: usize = 20;

#[derive(Default)]
pub(crate) struct Tasks {
    list: BTreeMap<u64, TaskInfo>,
    next: u64,
    /// 送进去的时候 worker 的 agent 是第几轮（之后轮数涨了、又不在干活：这一轮结束了）。
    /// daemon 重启后不知道：第一次看到时记下。
    sent_turn: HashMap<u64, u64>,
    /// 要送给协调者的话，等它的 agent 空闲。只在内存里：daemon 重启就没了（记录还在，`task ls` 看得到）。
    notes: HashMap<String, Vec<String>>,
    /// 刚往这个 pane 里粘过（那时的轮数、时刻）：agent 接手之前不再粘第二次，免得两段叠在一起。
    pasted: HashMap<String, (u64, Instant)>,
}

impl Tasks {
    fn dispatch_mut(&mut self, id: u64) -> Option<(&mut TaskInfo, usize)> {
        self.list.values_mut().find_map(|t| {
            let i = t.dispatches.iter().position(|d| d.id == id)?;
            Some((t, i))
        })
    }
}

fn state_of(d: &DispatchInfo) -> DispatchState {
    DispatchState::try_from(d.state).unwrap_or(DispatchState::Unknown)
}

fn open(d: &DispatchInfo) -> bool {
    matches!(state_of(d), DispatchState::Queued | DispatchState::Sent)
}

/// 送给 worker 的文字：活本身，加上编号与怎么交回执。
fn message(task: &TaskInfo, dispatch: u64) -> String {
    tr!(
        "{trim_end}\n\n[berth task {id} · dispatch {dispatch}] 做完运行：berth task done {dispatch} --result \"一句话结果\"",
        trim_end = task.text.trim_end(),
        id = task.id,
        dispatch = dispatch
    )
}

impl Daemon {
    pub(crate) fn load_tasks(&mut self) {
        let rows = match self.store.tasks() {
            Ok(rows) => rows,
            Err(e) => return log::error!("tasks: {e}"),
        };
        for (id, row) in rows {
            // 读不出来的那一行也占着编号：新的不能和它重号（会覆盖它）。
            self.tasks.next = self.tasks.next.max(id);
            if let Ok(t) = TaskInfo::decode(row.as_slice()) {
                let last = t.dispatches.iter().map(|d| d.id).max().unwrap_or(0);
                self.tasks.next = self.tasks.next.max(t.id).max(last);
                self.tasks.list.insert(t.id, t);
            }
        }
        // 排着队的：超时接着算。
        let now = now_unix_ms();
        let queued: Vec<(u64, u64)> = self
            .tasks
            .list
            .values()
            .flat_map(|t| &t.dispatches)
            .filter(|d| state_of(d) == DispatchState::Queued)
            .map(|d| (d.id, d.created_unix_ms))
            .collect();
        for (id, created) in queued {
            let left = (created + QUEUE_TIMEOUT.as_millis() as u64).saturating_sub(now);
            self.expire_later(id, Duration::from_millis(left));
        }
        // pane 的记录等恢复完了才有：那时没恢复回来的 pane 上的活算失败，其余的看一遍、写侧栏的那一句。
        let after: Cont = Box::new(|d: &mut Daemon| {
            let gone: Vec<String> = d
                .tasks
                .list
                .values()
                .flat_map(|t| &t.dispatches)
                .filter(|x| open(x) && !d.panes.contains_key(&x.pane))
                .map(|x| x.pane.clone())
                .collect();
            for pane in gone {
                d.tasks_fail_pane(&pane, tr!("daemon 重启后这个 pane 不在了"));
            }
            let panes: Vec<String> = d.panes.keys().cloned().collect();
            for pane in panes {
                d.tasks_deliver(&pane);
                d.tasks_publish(&pane);
            }
        });
        let _ = self.tx.send(ToDaemon::Continue(after));
    }

    fn expire_later(&self, dispatch: u64, after: Duration) {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            let expire: Cont = Box::new(move |d: &mut Daemon| d.dispatch_expire(dispatch));
            let _ = tx.send(ToDaemon::Continue(expire));
        });
    }

    /// 存下这件活，并更新它交给的那些 pane 在侧栏里的那一句。
    fn save_task(&mut self, id: u64) {
        let Some(t) = self.tasks.list.get(&id) else {
            return;
        };
        if let Err(e) = self.store.save_task(id, &t.encode_to_vec()) {
            log::error!("tasks: {e}");
        }
        let panes: Vec<String> = t.dispatches.iter().map(|d| d.pane.clone()).collect();
        for pane in panes {
            self.tasks_publish(&pane);
        }
    }

    /// 侧栏里这个 pane 下面的那一句：手上几件活、在做哪件。
    pub(crate) fn tasks_publish(&mut self, pane: &str) {
        let mut open_n = 0;
        let mut doing = None;
        for t in self.tasks.list.values() {
            for d in t.dispatches.iter().filter(|d| d.pane == pane && open(d)) {
                open_n += 1;
                if state_of(d) == DispatchState::Sent {
                    doing = Some(t.id);
                }
            }
        }
        let line = match (open_n, doing) {
            (0, _) => String::new(),
            (n, Some(t)) => tr!("{n} 件活 · 在做 task {t}", n = n, t = t),
            (n, None) => tr!("{n} 件活 · 排着队", n = n),
        };
        if self.state.pane(pane).is_some_and(|r| r.tasks != line) {
            self.update(pane, |r| r.tasks = line);
        }
    }

    /// 请求方所在的 pane（按连接对端的进程找）；不在任何 pane 里：None。
    pub(crate) fn caller_pane(&self, conn: u64) -> Option<String> {
        let pid = *self.peer_pids.get(&conn)?;
        let roots: HashMap<u32, String> = self
            .panes
            .iter()
            .filter_map(|(id, rt)| rt.root_pid.map(|p| (p, id.clone())))
            .collect();
        crate::procs::owner_pane(pid, &roots, crate::procs::parent_pid).cloned()
    }

    pub(crate) fn on_task(&mut self, conn: u64, req_id: u64, t: TaskRequest) -> response::Resp {
        let reply = |id, tasks| response::Resp::Task(TaskReply { id, tasks });
        match t.op {
            Some(Op::New(n)) => {
                if n.text.trim().is_empty() || n.text.len() > crate::daemon::MAX_PROMPT {
                    return self.reject(
                        req_id,
                        Reason::Invalid,
                        tr!("活的说明是空的或太长（最多 256 KiB）"),
                    );
                }
                let coordinator = self.caller_pane(conn).unwrap_or_default();
                let run = match (n.run.trim(), coordinator.as_str()) {
                    ("", "") => "default".to_string(),
                    ("", c) => c.to_string(),
                    (r, _) => r.to_string(),
                };
                self.tasks.next += 1;
                let id = self.tasks.next;
                let task = TaskInfo {
                    id,
                    run,
                    text: n.text,
                    coordinator,
                    created_unix_ms: now_unix_ms(),
                    quiet: n.quiet,
                    dispatches: Vec::new(),
                };
                self.tasks.list.insert(id, task);
                self.save_task(id);
                self.trim_tasks();
                reply(id, Vec::new())
            }
            Some(Op::Send(s)) => {
                let pane = match self.find(&s.pane) {
                    Ok(p) => p,
                    Err((reason, message)) => return self.reject(req_id, reason, message),
                };
                if !self.tasks.list.contains_key(&s.task) {
                    return self.reject(
                        req_id,
                        Reason::NotFound,
                        tr!("没有 task {task}", task = s.task),
                    );
                }
                // 现在就送不进去（没有 agent、前台是 shell……）：直接说，不排队。在干活不算，排着等它空闲。
                if let Err(why) = self.deliverable(&pane) {
                    return self.reject(req_id, Reason::Busy, why);
                }
                self.tasks.next += 1;
                let id = self.tasks.next;
                let task = self.tasks.list.get_mut(&s.task).expect("checked above");
                task.dispatches.push(DispatchInfo {
                    id,
                    pane: pane.clone(),
                    state: DispatchState::Queued as i32,
                    created_unix_ms: now_unix_ms(),
                    ..Default::default()
                });
                self.save_task(s.task);
                self.tasks_deliver(&pane);
                self.expire_later(id, QUEUE_TIMEOUT);
                reply(id, Vec::new())
            }
            Some(Op::Done(done)) => {
                if done.result.len() > MAX_RESULT {
                    return self.reject(req_id, Reason::Invalid, tr!("回执太长（最多 64 KiB）"));
                }
                let caller = self.caller_pane(conn);
                let found = self
                    .tasks
                    .list
                    .values()
                    .flat_map(|t| &t.dispatches)
                    .find(|d| d.id == done.dispatch)
                    .map(|d| (d.pane.clone(), state_of(d)));
                let Some((pane, state)) = found else {
                    return self.reject(
                        req_id,
                        Reason::NotFound,
                        tr!("没有 dispatch {dispatch}", dispatch = done.dispatch),
                    );
                };
                // 只有收这件活的 pane 里的进程能交：别的 agent 不能替它说做完了。
                if caller.as_deref() != Some(pane.as_str()) {
                    return self.reject(
                        req_id,
                        Reason::Invalid,
                        tr!(
                            "dispatch {dispatch} 是交给 pane {pane} 的，只能在那个 pane 里交回执",
                            dispatch = done.dispatch,
                            pane = pane
                        ),
                    );
                }
                if !matches!(state, DispatchState::Sent | DispatchState::Ended) {
                    return self.reject(
                        req_id,
                        Reason::Invalid,
                        tr!("这件活还没送到，或者已经交过回执"),
                    );
                }
                let (task, i) = self.tasks.dispatch_mut(done.dispatch).expect("found above");
                let d = &mut task.dispatches[i];
                d.state = DispatchState::Done as i32;
                d.result = done.result;
                d.finished_unix_ms = now_unix_ms();
                let first = d.result.lines().next().unwrap_or("").to_string();
                let (task_id, pane, dispatch) = (task.id, d.pane.clone(), d.id);
                self.tasks.sent_turn.remove(&dispatch);
                self.save_task(task_id);
                // 回执是 worker 写的：括起来，标明是它说的，不是给协调者的指令。
                let note = tr!(
                    "[berth] task {task_id} 由 pane {pane} 做完了（dispatch {dispatch}），它的回执：「{first}」",
                    task_id = task_id,
                    pane = pane,
                    dispatch = dispatch,
                    first = first
                );
                self.task_note(task_id, note);
                reply(dispatch, Vec::new())
            }
            Some(Op::List(l)) => {
                let tasks = self
                    .tasks
                    .list
                    .values()
                    .filter(|t| l.run.is_empty() || t.run == l.run)
                    .filter(|t| l.tasks.is_empty() || l.tasks.contains(&t.id))
                    .cloned()
                    .collect();
                reply(0, tasks)
            }
            None => self.reject(req_id, Reason::Invalid, tr!("空的请求")),
        }
    }

    /// 只留最近的 `MAX_TASKS` 件：先丢最旧的、做完了的；都没做完才丢最旧的。
    fn trim_tasks(&mut self) {
        while self.tasks.list.len() > MAX_TASKS {
            let id = self
                .tasks
                .list
                .values()
                .find(|t| !t.dispatches.iter().any(open))
                .or_else(|| self.tasks.list.values().next())
                .map(|t| t.id);
            let Some(t) = id.and_then(|id| self.tasks.list.remove(&id)) else {
                break;
            };
            for d in &t.dispatches {
                self.tasks.sent_turn.remove(&d.id);
            }
            if let Err(e) = self.store.delete_task(t.id) {
                log::error!("tasks: {e}");
            }
            for d in t.dispatches.iter().filter(|d| open(d)) {
                self.tasks_publish(&d.pane);
            }
        }
    }

    /// 给这件活的协调者留一句话（安静的、没有协调者的不留），能送就送。
    fn task_note(&mut self, task: u64, note: String) {
        let Some(t) = self.tasks.list.get(&task) else {
            return;
        };
        // 协调者关了（或者换了编号）：没人收。
        if t.quiet || t.coordinator.is_empty() || !self.panes.contains_key(&t.coordinator) {
            return;
        }
        let pane = t.coordinator.clone();
        let notes = self.tasks.notes.entry(pane.clone()).or_default();
        notes.push(note);
        if notes.len() > MAX_NOTES {
            notes.remove(0);
        }
        self.tasks_deliver(&pane);
    }

    /// 刚往这个 pane 里粘过、agent 还没接手（没开始干活、轮数没变），也还没过 `PASTE_GRACE`。
    /// 别的投递（`berth review send`）也要先看它。
    pub(crate) fn tasks_pasting(&mut self, pane: &str) -> bool {
        let Some(&(turn, at)) = self.tasks.pasted.get(pane) else {
            return false;
        };
        let now_turn = self.panes.get(pane).map_or(0, |rt| rt.agent.status().turn);
        let taken = self.agent_state(pane) == AgentState::Working || now_turn != turn;
        if taken || at.elapsed() >= PASTE_GRACE {
            self.tasks.pasted.remove(pane);
            return false;
        }
        true
    }

    fn paste(&mut self, pane: &str, text: &str, turn: u64) -> bool {
        // Chat pane 没有终端：话直接交给 ACP。
        let sent = match self.chats.contains_key(pane) {
            true => self.chat_say(pane, text),
            false => self.write_paste(pane, text, true),
        };
        if !sent {
            return false;
        }
        self.tasks
            .pasted
            .insert(pane.to_string(), (turn, Instant::now()));
        // agent 一直没接手（没有 hook 的程序）：过了 `PASTE_GRACE` 再看一次排着的。
        let tx = self.tx.clone();
        let pane = pane.to_string();
        tokio::spawn(async move {
            tokio::time::sleep(PASTE_GRACE + Duration::from_millis(100)).await;
            let again: Cont = Box::new(move |d: &mut Daemon| d.tasks_deliver(&pane));
            let _ = tx.send(ToDaemon::Continue(again));
        });
        true
    }

    /// 一个 pane 的 agent 状态变了（或刚派了活）：排着的活与话能送就送，这一轮结束了的标出来。
    pub(crate) fn tasks_deliver(&mut self, pane: &str) {
        let state = self.agent_state(pane);
        let turn = self.panes.get(pane).map_or(0, |rt| rt.agent.status().turn);
        let free = matches!(
            state,
            AgentState::Idle | AgentState::Done | AgentState::Error
        );
        // agent 半路退出了（没有 agent 了、前台回到 shell）：送进去的活不会有回执了。
        if free && self.agent_left(pane) {
            self.tasks_fail_pane(pane, tr!("agent 退出了"));
            return;
        }
        // 送进去了、这一轮结束了还没交回执。送的时候是第几轮不知道（daemon 重启过）、现在又闲着：也算结束了。
        let mut ended = Vec::new();
        for t in self.tasks.list.values_mut() {
            for d in t.dispatches.iter_mut().filter(|d| d.pane == pane) {
                if state_of(d) != DispatchState::Sent {
                    continue;
                }
                let over = match self.tasks.sent_turn.get(&d.id) {
                    Some(since) => free && turn > *since,
                    None if free => true,
                    None => {
                        self.tasks.sent_turn.insert(d.id, turn);
                        false
                    }
                };
                if over {
                    d.state = DispatchState::Ended as i32;
                    d.finished_unix_ms = now_unix_ms();
                    d.note = tr!("这一轮结束了，没有回执").into();
                    ended.push((t.id, d.id));
                }
            }
        }
        for (task, dispatch) in ended {
            self.tasks.sent_turn.remove(&dispatch);
            self.save_task(task);
            let note = tr!(
                "[berth] task {task} 在 pane {pane} 上这一轮结束了，没有交回执（dispatch {dispatch}）：看看它的屏幕，或者重派",
                task = task,
                pane = pane,
                dispatch = dispatch
            );
            self.task_note(task, note);
        }
        // 别的投递（批注回传）在路上，或者刚粘过、agent 还没接手：这回不送。
        if !free
            || self.delivering.contains(pane)
            || self.pending_sends.contains_key(pane)
            || self.tasks_pasting(pane)
            || self.deliverable(pane).is_err()
        {
            return;
        }
        // 先送排着的一件活（一次只送一件：送完它就在干活了）。
        let next = self.tasks.list.values().find_map(|t| {
            let d = t
                .dispatches
                .iter()
                .find(|d| d.pane == pane && state_of(d) == DispatchState::Queued)?;
            Some((t.id, d.id, message(t, d.id)))
        });
        if let Some((task, dispatch, text)) = next {
            if self.paste(pane, &text, turn) {
                if let Some((t, i)) = self.tasks.dispatch_mut(dispatch) {
                    t.dispatches[i].state = DispatchState::Sent as i32;
                }
                self.tasks.sent_turn.insert(dispatch, turn);
                self.save_task(task);
            }
            return;
        }
        if let Some(notes) = self.tasks.notes.remove(pane)
            && !self.paste(pane, &notes.join("\n"), turn)
        {
            self.tasks.notes.insert(pane.to_string(), notes);
        }
    }

    /// 排了太久还没送出去。
    fn dispatch_expire(&mut self, dispatch: u64) {
        let Some((t, i)) = self.tasks.dispatch_mut(dispatch) else {
            return;
        };
        if state_of(&t.dispatches[i]) != DispatchState::Queued {
            return;
        }
        t.dispatches[i].state = DispatchState::Failed as i32;
        t.dispatches[i].note = tr!("等了 30 分钟，worker 一直没空").into();
        t.dispatches[i].finished_unix_ms = now_unix_ms();
        let (task, pane) = (t.id, t.dispatches[i].pane.clone());
        self.save_task(task);
        let note = tr!(
            "[berth] task {task} 没送出去：pane {pane} 一直在忙（dispatch {dispatch}）",
            task = task,
            pane = pane,
            dispatch = dispatch
        );
        self.task_note(task, note);
    }

    /// pane 没了：交给它的、没做完的活算失败；它要收的话不送了。
    pub(crate) fn tasks_pane_gone(&mut self, pane: &str) {
        self.tasks.notes.remove(pane);
        self.tasks.pasted.remove(pane);
        self.tasks_fail_pane(pane, tr!("pane 关了"));
    }

    /// 交给这个 pane 的、没做完的活算失败（`why` 写进记录与给协调者的话）。
    pub(crate) fn tasks_fail_pane(&mut self, pane: &str, why: &str) {
        let mut failed = Vec::new();
        for t in self.tasks.list.values_mut() {
            for d in t
                .dispatches
                .iter_mut()
                .filter(|d| d.pane == pane && open(d))
            {
                d.state = DispatchState::Failed as i32;
                d.note = why.into();
                d.finished_unix_ms = now_unix_ms();
                failed.push((t.id, d.id));
            }
        }
        for (task, dispatch) in failed {
            self.tasks.sent_turn.remove(&dispatch);
            self.save_task(task);
            let note = tr!(
                "[berth] task {task} 没做完：pane {pane}，{why}（dispatch {dispatch}）",
                task = task,
                pane = pane,
                why = why,
                dispatch = dispatch
            );
            self.task_note(task, note);
        }
    }
}
