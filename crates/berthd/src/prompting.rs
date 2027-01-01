//! 把话交给 pane 里的 agent（`Request::Prompt`、`berth pane prompt`、网页远程控制）；`--wait` 的等待者：
//! 这一轮做完（完成、出错、停下来等确认）或超时再回复。

use std::time::Duration;

use berth_i18n::tr;
use term_proto::frame_msg::Frame;
use term_proto::msg::{AgentState, Reason, Response, pane_input, response};

use crate::daemon::{Cont, Daemon, MAX_PROMPT, ToDaemon};

/// 一个在等 agent 做完这一轮的请求：哪条连接、哪个请求、哪个 pane、送进去时的回合号。
pub(crate) struct PromptWaiter {
    pub(crate) conn: u64,
    req_id: u64,
    pane: String,
    turn: u64,
}

impl Daemon {
    pub(crate) fn prompt_for_web(&mut self, p: &term_proto::msg::PromptRequest) -> response::Resp {
        // 网页不等（它自己看状态）。
        let p = term_proto::msg::PromptRequest {
            wait: false,
            ..p.clone()
        };
        self.on_prompt(0, 0, &p)
            .unwrap_or_else(|| response::Resp::Prompt(Default::default()))
    }

    /// 把话交给 pane 里的 agent。`wait`：登记一个等待者，这一轮做完（或超时）再回复——返回 None。
    pub(crate) fn on_prompt(
        &mut self,
        conn: u64,
        req_id: u64,
        p: &term_proto::msg::PromptRequest,
    ) -> Option<response::Resp> {
        let resp = self.prompt_now(req_id, p);
        if !p.wait || !matches!(resp, response::Resp::Prompt(_)) {
            return Some(resp);
        }
        let id = self.find(&p.pane).ok()?;
        // agent 正在干上一轮：这一轮完了才轮到这句话，等的是再下一轮（不拿上一轮的结果交差）。
        let turn = self.panes.get(&id).map_or(0, |rt| {
            let st = rt.agent.status();
            st.turn + u64::from(st.state == AgentState::Working as i32)
        });
        let ms = if p.timeout_ms == 0 {
            600_000
        } else {
            p.timeout_ms
        };
        self.prompt_waiters.push(PromptWaiter {
            conn,
            req_id,
            pane: id,
            turn,
        });
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(u64::from(ms)));
            let f: Cont = Box::new(move |d: &mut Daemon| d.prompt_timed_out(conn, req_id));
            let _ = tx.send(ToDaemon::Continue(f));
        });
        None
    }

    /// 等的这一轮做完了没有：回合号往前走了、agent 不在干活（完成、出错、停下来等确认）——回复。
    pub(crate) fn check_prompt_waiters(&mut self, id: &str) {
        if !self.prompt_waiters.iter().any(|w| w.pane == id) {
            return;
        }
        let Some(st) = self.panes.get(id).map(|rt| rt.agent.status()) else {
            return;
        };
        let state = AgentState::try_from(st.state).unwrap_or(AgentState::None);
        if state == AgentState::Working {
            return;
        }
        let (done, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.prompt_waiters)
            .into_iter()
            .partition(|w| w.pane == id && st.turn > w.turn);
        self.prompt_waiters = rest;
        for w in done {
            self.answer_prompt_waiter(&w, false);
        }
    }

    /// 这个 pane 没了（程序退出）：在等它的现在就回（带上它最后的状态和屏幕）。
    pub(crate) fn answer_waiters_of(&mut self, id: &str) {
        let (done, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.prompt_waiters)
            .into_iter()
            .partition(|w| w.pane == id);
        self.prompt_waiters = rest;
        for w in done {
            self.answer_prompt_waiter(&w, false);
        }
    }

    /// 等太久了：照样回复（`timed_out`），带上现在的状态和最后几行。
    fn prompt_timed_out(&mut self, conn: u64, req_id: u64) {
        let Some(at) = self
            .prompt_waiters
            .iter()
            .position(|w| w.conn == conn && w.req_id == req_id)
        else {
            return;
        };
        let w = self.prompt_waiters.remove(at);
        self.answer_prompt_waiter(&w, true);
    }

    fn answer_prompt_waiter(&mut self, w: &PromptWaiter, timed_out: bool) {
        let (turn, state, tail) = match self.panes.get(&w.pane) {
            Some(rt) => {
                let st = rt.agent.status();
                let tail = rt.term.as_ref().map(|t| t.capture(20)).unwrap_or_default();
                (st.turn, st.state, tail)
            }
            None => (0, AgentState::None as i32, String::new()),
        };
        let resp = Some(response::Resp::Prompt(term_proto::msg::PromptReply {
            turn,
            state,
            tail,
            timed_out,
        }));
        self.send(
            w.conn,
            Frame::Response(Response {
                req_id: w.req_id,
                resp,
            }),
        );
    }

    fn prompt_now(&mut self, req_id: u64, p: &term_proto::msg::PromptRequest) -> response::Resp {
        if p.text.len() > MAX_PROMPT {
            return self.reject(req_id, Reason::Invalid, tr!("文字太长（最多 256 KiB）"));
        }
        if p.text.trim().is_empty() {
            return self.reject(req_id, Reason::Invalid, tr!("没有内容"));
        }
        let id = match self.find(&p.pane) {
            Ok(id) => id,
            Err((reason, message)) => return self.reject(req_id, reason, message),
        };
        match self.deliverable(&id) {
            Err(why) => return self.reject(req_id, Reason::Busy, why),
            // 要等这一轮：agent 正停着等你确认时送进去只会被当成对确认的回答。
            Ok(AgentState::Blocked) if p.wait => {
                return self.reject(
                    req_id,
                    Reason::AgentBlocked,
                    tr!("agent 正在等你确认，先处理它再送"),
                );
            }
            Ok(_) => {}
        }
        // Chat pane 的回合不走终端 agent 的计数：`--wait` 等不到，指给它自己的等法。
        if p.wait && self.chats.contains_key(&id) {
            return self.reject(
                req_id,
                Reason::Invalid,
                tr!("Chat pane 要等回复请用 berth chat send --wait"),
            );
        }
        // Chat pane：话交给 ACP（「只放进输入框」就放进它的输入框）。
        if self.chats.contains_key(&id) {
            match p.no_submit {
                true => self.chat_input(&id, Some(pane_input::Event::Paste(p.text.clone()))),
                false => {
                    self.chat_say(&id, &p.text);
                }
            }
            return response::Resp::Prompt(term_proto::msg::PromptReply::default());
        }
        if !self.write_paste(&id, &p.text, !p.no_submit) {
            return self.reject(req_id, Reason::Busy, tr!("pane 还没有接上"));
        }
        response::Resp::Prompt(term_proto::msg::PromptReply::default())
    }
}
