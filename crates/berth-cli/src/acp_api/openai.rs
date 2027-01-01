//! OpenAI 兼容的 Chat Completions（OpenAI、Gemini、DeepSeek、Kimi、通义、智谱、豆包、xAI、Mistral、Groq、
//! OpenRouter、Ollama、LM Studio、自定义）：流式，工具调用的参数分片按 `index` 累积，`finish_reason` 是
//! `tool_calls` 才跑工具。对话只追加。

use serde_json::{Value, json};

use super::{Cancel, Step, Stop, ToolCall, ToolResult, Wire, say, think, tool_specs};

pub(super) struct Model {
    http: reqwest::Client,
    /// 给人看的供应商名（出错时用）。
    name: String,
    base: String,
    key: Option<String>,
    /// 缺 key 时的说明（本机服务不要 key：None）。
    missing_key: Option<String>,
    model: String,
    pub(super) history: Vec<Value>,
}

/// 接口地址拼路径：不出现 `//`，也不重复 `/v1`。
pub(crate) fn join(base: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

impl Model {
    pub(super) fn new(
        name: String,
        base: String,
        key: Option<String>,
        missing_key: Option<String>,
        model: String,
        system: String,
    ) -> Model {
        super::tls();
        Model {
            // 连不上的早点说；回得慢的（本机加载大模型）不限总时长，按「停止」随时停。
            http: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                .build()
                .unwrap_or_default(),
            name,
            base,
            key,
            missing_key,
            model,
            history: vec![json!({ "role": "system", "content": system })],
        }
    }

    pub(super) fn push_user(&mut self, text: String) {
        self.history
            .push(json!({ "role": "user", "content": text }));
    }

    pub(super) fn push_results(&mut self, results: Vec<ToolResult>) {
        for r in results {
            // 没有 is_error 字段：失败的在内容前面说明。
            let content = match r.is_error {
                true => format!("Error: {}", r.text),
                false => r.text,
            };
            self.history
                .push(json!({ "role": "tool", "tool_call_id": r.id, "content": content }));
        }
    }

    pub(super) async fn step(
        &mut self,
        wire: &Wire,
        sid: &str,
        cancel: &Cancel,
    ) -> Result<Option<Step>, String> {
        if self.key.is_none()
            && let Some(why) = &self.missing_key
        {
            return Err(why.clone());
        }
        let tools: Vec<Value> = tool_specs()
            .into_iter()
            .map(|(name, desc, schema)| {
                json!({ "type": "function",
                        "function": { "name": name, "description": desc, "parameters": schema } })
            })
            .collect();
        let body = json!({
            "model": self.model,
            "messages": self.history,
            "stream": true,
            "stream_options": { "include_usage": true },
            "tools": tools,
            "tool_choice": "auto",
        });
        let mut req = self
            .http
            .post(join(&self.base, "chat/completions"))
            .header("content-type", "application/json")
            .body(body.to_string());
        if let Some(k) = &self.key {
            req = req.bearer_auth(k);
        }
        let mut resp = tokio::select! {
            r = req.send() => r.map_err(|e| self.net_error(&e))?,
            () = cancel.wait() => return Ok(None),
        };
        if !resp.status().is_success() {
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            return Err(http_error(&self.name, status, &text));
        }
        let mut acc = Acc::default();
        let mut buf = Vec::new();
        'read: loop {
            let chunk = tokio::select! {
                c = resp.chunk() => c.map_err(|e| self.net_error(&e))?,
                () = cancel.wait() => return Ok(None),
            };
            let Some(chunk) = chunk else { break };
            buf.extend_from_slice(&chunk);
            while let Some(i) = buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = buf.drain(..=i).collect();
                let line = String::from_utf8_lossy(&line);
                let Some(data) = line.trim().strip_prefix("data:") else {
                    continue;
                };
                let data = data.trim();
                if data == "[DONE]" {
                    break 'read;
                }
                if let Ok(v) = serde_json::from_str::<Value>(data) {
                    acc.feed(&v, wire, sid);
                }
            }
        }
        let (stop, calls, message) = acc.finish();
        self.history.push(message);
        Ok(Some(Step {
            stop,
            calls,
            usage: acc.usage,
        }))
    }

    fn net_error(&self, e: &reqwest::Error) -> String {
        berth_i18n::tr!(
            "连不上 {name}（{url}）：{e}",
            name = self.name,
            url = self.base,
            e = e
        )
        .to_string()
    }
}

/// 流里累积的：说的话、每个工具调用（按 index）、怎么停的、用量。
#[derive(Default)]
struct Acc {
    text: String,
    calls: Vec<(String, String, String)>,
    finish: Option<String>,
    usage: (i64, i64, i64),
}

impl Acc {
    fn feed(&mut self, v: &Value, wire: &Wire, sid: &str) {
        if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
            let cached = u["prompt_tokens_details"]["cached_tokens"]
                .as_i64()
                .unwrap_or(0);
            self.usage = (
                u["prompt_tokens"].as_i64().unwrap_or(0) - cached,
                cached,
                u["completion_tokens"].as_i64().unwrap_or(0),
            );
        }
        let Some(choice) = v["choices"].get(0) else {
            return;
        };
        let delta = &choice["delta"];
        if let Some(t) = delta["content"].as_str().filter(|t| !t.is_empty()) {
            self.text.push_str(t);
            say(wire, sid, t);
        }
        if let Some(t) = delta["reasoning_content"]
            .as_str()
            .filter(|t| !t.is_empty())
        {
            think(wire, sid, t);
        }
        for tc in delta["tool_calls"].as_array().into_iter().flatten() {
            let i = tc["index"].as_u64().unwrap_or(0) as usize;
            if self.calls.len() <= i {
                self.calls.resize(i + 1, Default::default());
            }
            let c = &mut self.calls[i];
            if let Some(id) = tc["id"].as_str() {
                c.0 = id.to_string();
            }
            if let Some(n) = tc["function"]["name"].as_str() {
                c.1.push_str(n);
            }
            if let Some(a) = tc["function"]["arguments"].as_str() {
                c.2.push_str(a);
            }
        }
        if let Some(f) = choice["finish_reason"].as_str() {
            self.finish = Some(f.to_string());
        }
    }

    /// 停的原因、要调的工具、要追加进对话的 assistant 消息。
    fn finish(&self) -> (Stop, Vec<ToolCall>, Value) {
        // 有的服务（Gemini 的兼容接口、一些本机服务）工具调用完整了也报 `stop`：参数都能解析就照样跑。
        let complete = !self.calls.is_empty()
            && self
                .calls
                .iter()
                .filter(|c| !c.1.is_empty())
                .all(|c| c.2.trim().is_empty() || serde_json::from_str::<Value>(&c.2).is_ok());
        let stop = match self.finish.as_deref() {
            Some("tool_calls") => Stop::ToolUse,
            Some("stop") | None if complete => Stop::ToolUse,
            Some("stop") | None => Stop::End,
            Some("length") => Stop::MaxTokens,
            Some("content_filter") => Stop::Refusal,
            Some(other) => Stop::Other(other.to_string()),
        };
        let calls: Vec<ToolCall> = self
            .calls
            .iter()
            .filter(|c| !c.1.is_empty())
            .map(|(id, name, args)| ToolCall {
                id: id.clone(),
                name: name.clone(),
                input: match args.trim() {
                    "" => Ok(json!({})),
                    a => serde_json::from_str(a).map_err(|e| e.to_string()),
                },
            })
            .collect();
        let mut message = json!({ "role": "assistant", "content": self.text });
        if !calls.is_empty() {
            message["tool_calls"] = self
                .calls
                .iter()
                .filter(|c| !c.1.is_empty())
                .map(|(id, name, args)| {
                    json!({ "id": id, "type": "function",
                            "function": { "name": name, "arguments": args } })
                })
                .collect();
        }
        (stop, calls, message)
    }
}

/// HTTP 出错：说人话。
pub(crate) fn http_error(name: &str, status: u16, body: &str) -> String {
    let lower = body.to_lowercase();
    match status {
        401 | 403 => berth_i18n::tr!(
            "{name} 不认这个 key（{status}）：在设置 → AI 里换一个",
            name = name,
            status = status
        )
        .to_string(),
        402 => berth_i18n::tr!("{name} 的额度不足", name = name).to_string(),
        429 if lower.contains("quota") || lower.contains("insufficient") => {
            berth_i18n::tr!("{name} 的额度不足", name = name).to_string()
        }
        429 => berth_i18n::tr!("{name} 限流了，过一会儿再试", name = name).to_string(),
        404 => berth_i18n::tr!(
            "{name} 找不到这个模型或接口（404）：检查模型名和接口地址",
            name = name
        )
        .to_string(),
        _ => {
            let snippet: String = body.chars().take(300).collect();
            format!("{name}: HTTP {status} {snippet}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write as _};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// 测试里的假服务器：按顺序回一段段 SSE，记下每个请求（请求行 + 头 + 体）。
    pub(crate) struct Fake {
        pub base: String,
        pub seen: Arc<Mutex<Vec<(String, String)>>>,
    }

    pub(crate) fn fake(replies: Vec<(u16, String)>) -> Fake {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", l.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s = seen.clone();
        std::thread::spawn(move || {
            for (status, body) in replies {
                let Ok((mut c, _)) = l.accept() else { return };
                let mut r = BufReader::new(c.try_clone().unwrap());
                let mut head = String::new();
                let mut len = 0usize;
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                    head.push_str(&line);
                }
                let mut b = vec![0; len];
                let _ = r.read_exact(&mut b);
                s.lock()
                    .unwrap()
                    .push((head, String::from_utf8_lossy(&b).into_owned()));
                let kind = if status == 200 {
                    "text/event-stream"
                } else {
                    "application/json"
                };
                let _ = write!(
                    c,
                    "HTTP/1.1 {status} X\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Fake { base, seen }
    }

    pub(crate) fn sse(events: &[Value]) -> String {
        let mut s: String = events.iter().map(|e| format!("data: {e}\n\n")).collect();
        s.push_str("data: [DONE]\n\n");
        s
    }

    fn tool_delta(index: u64, id: Option<&str>, name: Option<&str>, args: &str) -> Value {
        let mut f = json!({ "arguments": args });
        if let Some(n) = name {
            f["name"] = json!(n);
        }
        let mut tc = json!({ "index": index, "function": f });
        if let Some(i) = id {
            tc["id"] = json!(i);
            tc["type"] = json!("function");
        }
        json!({ "choices": [{ "index": 0, "delta": { "tool_calls": [tc] }, "finish_reason": null }] })
    }

    fn finish(reason: &str) -> Value {
        json!({ "choices": [{ "index": 0, "delta": {}, "finish_reason": reason }] })
    }

    fn text(t: &str) -> Value {
        json!({ "choices": [{ "index": 0, "delta": { "content": t }, "finish_reason": null }] })
    }

    fn usage(p: i64, c: i64) -> Value {
        json!({ "choices": [], "usage": { "prompt_tokens": p, "completion_tokens": c } })
    }

    fn session(dir: &std::path::Path, base: &str, key: Option<&str>) -> super::super::Session {
        super::super::Session {
            cwd: dir.to_path_buf(),
            backend: super::super::Backend::OpenAi(Model::new(
                "Test".into(),
                base.into(),
                key.map(String::from),
                None,
                "m1".into(),
                "sys".into(),
            )),
        }
    }

    fn history(s: &super::super::Session) -> &Vec<Value> {
        match &s.backend {
            super::super::Backend::OpenAi(m) => &m.history,
            _ => unreachable!(),
        }
    }

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("acp-oai-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn quiet_wire() -> Arc<Wire> {
        Arc::new(Wire {
            out: Mutex::new(Box::new(std::io::sink())),
            next: Default::default(),
            waiting: Mutex::new(Default::default()),
        })
    }

    #[test]
    fn base_url_joins_cleanly() {
        assert_eq!(join("https://x/v1/", "/models"), "https://x/v1/models");
        assert_eq!(
            join("https://x/v1", "chat/completions"),
            "https://x/v1/chat/completions"
        );
    }

    #[tokio::test]
    async fn streamed_tool_call_arguments_are_joined_and_the_result_goes_back() {
        let d = dir("join");
        std::fs::write(d.join("notes.txt"), "x").unwrap();
        let f = fake(vec![
            (
                200,
                sse(&[
                    tool_delta(0, Some("call_1"), Some("list_files"), "{\"path\":"),
                    tool_delta(0, None, None, "\".\"}"),
                    finish("tool_calls"),
                ]),
            ),
            (
                200,
                sse(&[text("There is notes.txt."), finish("stop"), usage(30, 5)]),
            ),
        ]);
        let mut sess = session(&d, &f.base, Some("sk-test"));
        let stop = super::super::turn(
            &quiet_wire(),
            "s1",
            &mut sess,
            &Cancel::default(),
            "ls".into(),
        )
        .await
        .unwrap();
        assert_eq!(stop, "end_turn");
        let seen = f.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 2);
        assert!(
            seen[0].0.starts_with("POST /v1/chat/completions"),
            "{}",
            seen[0].0
        );
        assert!(
            seen[0]
                .0
                .to_lowercase()
                .contains("authorization: bearer sk-test")
        );
        let first: Value = serde_json::from_str(&seen[0].1).unwrap();
        assert_eq!(first["model"], "m1");
        assert_eq!(first["stream"], true);
        assert_eq!(first["tools"][0]["type"], "function");
        let second: Value = serde_json::from_str(&seen[1].1).unwrap();
        let msgs = second["messages"].as_array().unwrap();
        let asked = &msgs[2];
        assert_eq!(
            asked["tool_calls"][0]["function"]["arguments"],
            "{\"path\":\".\"}"
        );
        let tool = &msgs[3];
        assert_eq!(tool["role"], "tool");
        assert_eq!(tool["tool_call_id"], "call_1");
        assert!(tool["content"].as_str().unwrap().contains("notes.txt"));
        assert_eq!(history(&sess).len(), 5);
    }

    #[tokio::test]
    async fn two_interleaved_calls_keep_their_own_arguments() {
        let d = dir("two");
        let f = fake(vec![
            (
                200,
                sse(&[
                    tool_delta(0, Some("a"), Some("list_files"), "{\"pa"),
                    tool_delta(1, Some("b"), Some("search"), "{\"pattern\":"),
                    tool_delta(0, None, None, "th\":\".\"}"),
                    tool_delta(1, None, None, "\"zzz\"}"),
                    finish("tool_calls"),
                ]),
            ),
            (200, sse(&[text("ok"), finish("stop")])),
        ]);
        let mut sess = session(&d, &f.base, Some("k"));
        super::super::turn(
            &quiet_wire(),
            "s1",
            &mut sess,
            &Cancel::default(),
            "go".into(),
        )
        .await
        .unwrap();
        let h = history(&sess);
        assert_eq!(
            h[2]["tool_calls"][0]["function"]["arguments"],
            "{\"path\":\".\"}"
        );
        assert_eq!(
            h[2]["tool_calls"][1]["function"]["arguments"],
            "{\"pattern\":\"zzz\"}"
        );
        assert_eq!(h[3]["tool_call_id"], "a");
        assert_eq!(h[4]["tool_call_id"], "b");
    }

    #[tokio::test]
    async fn complete_calls_run_even_when_the_stream_says_stop() {
        let d = dir("stop");
        let f = fake(vec![
            (
                200,
                sse(&[
                    tool_delta(0, Some("s1"), Some("list_files"), "{}"),
                    finish("stop"),
                ]),
            ),
            (200, sse(&[text("done"), finish("stop")])),
        ]);
        let mut sess = session(&d, &f.base, Some("k"));
        super::super::turn(
            &quiet_wire(),
            "s1",
            &mut sess,
            &Cancel::default(),
            "go".into(),
        )
        .await
        .unwrap();
        assert_eq!(f.seen.lock().unwrap().len(), 2);
        let h = history(&sess);
        assert_eq!(h[3]["role"], "tool");
        assert!(!h[3]["content"].as_str().unwrap().starts_with("Error:"));
    }

    #[tokio::test]
    async fn cancel_works_while_the_server_is_silent() {
        let d = dir("silent");
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let _held = l.accept();
            std::thread::sleep(std::time::Duration::from_secs(30));
        });
        let mut sess = session(&d, &base, Some("k"));
        let cancel = Arc::new(Cancel::default());
        let later = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            later.cancel();
        });
        let stop = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            super::super::turn(&quiet_wire(), "s1", &mut sess, &cancel, "hi".into()),
        )
        .await
        .expect("cancel did not stop a silent request")
        .unwrap();
        assert_eq!(stop, "cancelled");
    }

    #[tokio::test]
    async fn length_cut_call_gets_an_error_result() {
        let d = dir("cut");
        let f = fake(vec![(
            200,
            sse(&[
                tool_delta(0, Some("c"), Some("write_file"), "{\"path\":\"big"),
                finish("length"),
            ]),
        )]);
        let mut sess = session(&d, &f.base, Some("k"));
        let stop = super::super::turn(
            &quiet_wire(),
            "s1",
            &mut sess,
            &Cancel::default(),
            "go".into(),
        )
        .await
        .unwrap();
        assert_eq!(stop, "max_tokens");
        let last = history(&sess).last().unwrap();
        assert_eq!(last["role"], "tool");
        assert_eq!(last["tool_call_id"], "c");
        assert!(last["content"].as_str().unwrap().starts_with("Error:"));
    }

    #[tokio::test]
    async fn no_key_sends_no_authorization_header_and_usage_is_reported() {
        let d = dir("local");
        let f = fake(vec![(
            200,
            sse(&[text("hi"), finish("stop"), usage(12, 3)]),
        )]);
        let mut sess = session(&d, &f.base, None);
        let buf = Arc::new(Mutex::new(Vec::<u8>::new()));
        struct W(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for W {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let wire = Arc::new(Wire {
            out: Mutex::new(Box::new(W(buf.clone()))),
            next: Default::default(),
            waiting: Mutex::new(Default::default()),
        });
        super::super::turn(&wire, "s1", &mut sess, &Cancel::default(), "hi".into())
            .await
            .unwrap();
        let seen = f.seen.lock().unwrap().clone();
        assert!(!seen[0].0.to_lowercase().contains("authorization"));
        let out = String::from_utf8_lossy(&buf.lock().unwrap()).into_owned();
        assert!(out.contains("tokens: input 12"), "{out}");
    }

    #[tokio::test]
    async fn a_bad_key_is_reported_in_words() {
        let d = dir("401");
        let f = fake(vec![(401, "{\"error\":{\"message\":\"bad key\"}}".into())]);
        let mut sess = session(&d, &f.base, Some("nope"));
        let e = super::super::turn(
            &quiet_wire(),
            "s1",
            &mut sess,
            &Cancel::default(),
            "hi".into(),
        )
        .await
        .unwrap_err();
        assert!(e.contains("key"), "{e}");
    }
}
