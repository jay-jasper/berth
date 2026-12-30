//! 远程控制在 daemon 线程上做的事（ADE F6）：看、回答、补一句话；每次改东西都进收件箱。

use berth_i18n::tr;
use serde_json::{Value, json};
use term_proto::msg::{
    AnswerFeed, AttentionKind, AttentionOrigin, FeedDecision, PromptRequest, response,
};

use crate::daemon::Daemon;

/// 外来的名字、摘要：去掉控制字符、截短。
fn clean(s: &str, max: usize) -> String {
    berth_client::prompts::no_bidi(s)
        .chars()
        .filter(|c| !c.is_control())
        .take(max)
        .collect()
}

impl Daemon {
    /// 配置写了 `[remote_control] listen` 才起（默认关）。起不来记日志、告诉连上来的窗口。
    pub(crate) fn webctl_start(&mut self) {
        let listen = self.config.remote_control_listen.clone();
        if listen.is_empty() {
            return;
        }
        let Ok(addr) = listen.parse::<std::net::SocketAddr>() else {
            return;
        };
        let devices = std::sync::Arc::new(std::sync::Mutex::new(
            crate::webctl::auth::Devices::load(&self.paths.data_dir),
        ));
        match crate::webctl::server::start(
            addr,
            self.paths.data_dir.clone(),
            devices.clone(),
            self.tx.clone(),
        ) {
            Ok(fp) => {
                log::info!("remote control on https://{listen} (certificate {fp})");
                self.webctl = Some((listen, fp, devices));
            }
            Err(e) => {
                log::error!("remote control: {e}");
                self.warnings.push(tr!("远程控制没起来：{e}", e = e));
            }
        }
    }

    /// `berth remote-control`：状态、要配对码、吊销。配对、吊销不收 pane 里发的。
    pub(crate) fn on_remote_control(
        &mut self,
        conn: u64,
        req_id: u64,
        r: term_proto::msg::RemoteControlRequest,
    ) -> response::Resp {
        let Some((listen, fp, devices)) = self.webctl.clone() else {
            return response::Resp::RemoteControl(Default::default());
        };
        let mut code = String::new();
        if r.pair || !r.revoke.is_empty() {
            if self.may_approve(conn).is_err() {
                return self.reject(
                    req_id,
                    term_proto::msg::Reason::Invalid,
                    tr!("配对、吊销设备要在你自己的终端里运行，或在 Berth 窗口里点"),
                );
            }
            let mut d = devices.lock().expect("devices");
            if r.pair {
                match d.pair_code() {
                    Ok(c) => code = c,
                    Err(e) => {
                        return self.reject(
                            req_id,
                            term_proto::msg::Reason::Internal,
                            e.to_string(),
                        );
                    }
                }
            }
            if !r.revoke.is_empty() && !d.revoke(&r.revoke).unwrap_or(false) {
                return self.reject(
                    req_id,
                    term_proto::msg::Reason::NotFound,
                    tr!("没有这台设备：{id}", id = r.revoke),
                );
            }
        }
        let list = devices
            .lock()
            .expect("devices")
            .list
            .iter()
            .map(|x| term_proto::msg::RemoteDevice {
                id: x.id.clone(),
                name: x.name.clone(),
                created_unix: x.created_unix,
            })
            .collect();
        response::Resp::RemoteControl(term_proto::msg::RemoteControlReply {
            listen,
            fingerprint: fp,
            code,
            devices: list,
        })
    }

    /// 进收件箱（桌面上有通知）：远程做了什么。
    pub(crate) fn web_notice(&mut self, pane: &str, what: &str) {
        log::info!("remote control: {what}");
        self.inbox_push(crate::inbox::NewItem {
            pane: pane.to_string(),
            kind: AttentionKind::Notification,
            title: tr!("远程控制").into(),
            body: clean(what, 300),
            origin: AttentionOrigin::Cli,
            turn: 0,
        });
    }

    /// 网页上看的：活着的 pane（名字、agent 状态）与挂起的请求。
    pub(crate) fn web_state(&mut self) -> Value {
        let snap = self.state.snapshot();
        let panes: Vec<Value> = snap
            .panes
            .iter()
            .filter(|p| p.alive)
            .map(|p| {
                let name = [&p.name, &p.title]
                    .into_iter()
                    .find(|n| !n.is_empty())
                    .map(|n| clean(n, 80))
                    .unwrap_or_else(|| p.argv.first().map(|a| clean(a, 80)).unwrap_or_default());
                let state = p
                    .status
                    .as_ref()
                    .map(|s| {
                        use term_proto::msg::AgentState as A;
                        match A::try_from(s.state) {
                            Ok(A::Idle) => "idle",
                            Ok(A::Working) => "working",
                            Ok(A::Done) => "done",
                            Ok(A::Blocked) => "waiting",
                            Ok(A::Error) => "error",
                            _ => "",
                        }
                    })
                    .unwrap_or_default();
                json!({ "id": p.id, "name": name, "state": state })
            })
            .collect();
        let feed: Vec<Value> = snap
            .feed
            .iter()
            .map(|f| json!({ "id": f.id, "pane": f.pane, "summary": clean(&f.summary, 300), "tool": clean(&f.tool, 60) }))
            .collect();
        json!({ "panes": panes, "feed": feed })
    }

    /// 一个 pane 最近的 40 行。
    pub(crate) fn web_tail(&mut self, pane: &str) -> Result<String, String> {
        let id = self.find(pane).map_err(|(_, m)| m)?;
        Ok(self
            .panes
            .get(&id)
            .and_then(|rt| rt.term.as_ref())
            .map(|t| t.capture(40))
            .unwrap_or_default())
    }

    /// 回答一个请求：allow / always / deny。
    pub(crate) fn web_answer(
        &mut self,
        id: u64,
        decision: &str,
        device: &str,
    ) -> Result<(), String> {
        // 网页上只能这一次允许或拒绝：「总是允许」会放宽以后的权限，要在电脑前做。
        let decision = match decision {
            "allow" => FeedDecision::Allow,
            "deny" => FeedDecision::Deny,
            _ => return Err(tr!("只能是 allow、deny").into()),
        };
        // agent 要填的表单（elicitation）在网页上答不了。
        if self
            .feeds
            .get(id)
            .is_some_and(|p| p.parsed.event == crate::acp::ELICIT_EVENT)
        {
            return Err(tr!("这是要填的表单：到电脑上答").into());
        }
        let a = AnswerFeed {
            id,
            decision: decision as i32,
            ..Default::default()
        };
        let pane = self.answer_feed(&a).map_err(|(_, m)| m)?;
        let word = match decision {
            FeedDecision::Allow => "allow",
            _ => "deny",
        };
        self.web_notice(
            &pane,
            &tr!(
                "{device} 回答了请求 #{id}：{word}",
                device = device,
                id = id,
                word = word
            ),
        );
        Ok(())
    }

    /// 给 pane 里的 agent 补一句话（与 Compose 同一个检查）。
    pub(crate) fn web_say(&mut self, pane: &str, text: &str, device: &str) -> Result<(), String> {
        if text.trim().is_empty() {
            return Err(tr!("要写点什么").into());
        }
        let id = self.find(pane).map_err(|(_, m)| m)?;
        let req = PromptRequest {
            pane: id.clone(),
            text: text.to_string(),
            no_submit: false,
            ..Default::default()
        };
        match self.prompt_for_web(&req) {
            response::Resp::Error(e) => Err(e.message),
            _ => {
                self.web_notice(
                    &id,
                    &tr!(
                        "{device} 发给 agent：{text}",
                        device = device,
                        text = clean(text, 120)
                    ),
                );
                Ok(())
            }
        }
    }
}
