//! `berth chat`：Chat pane（ACP 卡片流，P4 M）。daemon 起 agent、存卡片；这里发请求、打印。

use berth_i18n::tr;
use std::time::Duration;

use berth_client::paths::Paths;
use term_proto::msg::{
    ChatCard, ChatCardKind, ChatNew, ChatRead, ChatReply, ChatRequest, ChatSend, chat_request::Op,
    request, response,
};

use crate::cli::ChatCmd;
use crate::commands::{Fail, connect};

const TIMEOUT: Duration = Duration::from_secs(30);

fn ask(paths: &Paths, op: Op) -> Result<ChatReply, Fail> {
    let req = request::Req::Chat(ChatRequest { op: Some(op) });
    match connect(paths)?.request(req, TIMEOUT)? {
        response::Resp::Chat(r) => Ok(r),
        _ => Err(Fail::new(tr!("意外的响应"))),
    }
}

fn read(paths: &Paths, pane: &str, after: u64) -> Result<ChatReply, Fail> {
    ask(
        paths,
        Op::Read(ChatRead {
            pane: pane.to_string(),
            after,
        }),
    )
}

/// agent 给的字：去掉控制字符再打到终端上（不让它往你的终端里注入转义、写剪贴板）。
fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| *c == '\n' || *c == '\t' || !c.is_control())
        .collect()
}

fn kind_word(c: &ChatCard) -> &'static str {
    match ChatCardKind::try_from(c.kind).unwrap_or(ChatCardKind::Unknown) {
        ChatCardKind::User => "you",
        ChatCardKind::Agent => "agent",
        ChatCardKind::Thought => "thought",
        ChatCardKind::Tool => "tool",
        ChatCardKind::Plan => "plan",
        ChatCardKind::Permission => "permission",
        ChatCardKind::Note => "note",
        ChatCardKind::Unknown => "?",
    }
}

fn print(c: &ChatCard, json: bool) {
    if json {
        crate::json::emit(serde_json::json!({
            "index": c.index, "seq": c.seq, "kind": kind_word(c), "title": c.title,
            "text": c.text, "status": c.status, "feed": c.feed,
        }));
        return;
    }
    let mut head = format!("[{}", kind_word(c));
    if !c.status.is_empty() {
        let word = match c.status.as_str() {
            "allowed" => tr!("已允许"),
            "rejected" => tr!("已拒绝"),
            "cancelled" => tr!("已取消"),
            "answered" => tr!("已回答"),
            "declined" => tr!("已谢绝"),
            other => other,
        };
        head.push_str(&format!(" · {word}"));
    }
    if c.feed != 0 {
        head.push_str(&format!(" · berth feed answer {} allow|deny", c.feed));
    }
    head.push(']');
    if !c.title.is_empty() {
        head.push_str(&format!(" {}", plain(&c.title)));
    }
    println!("{head}");
    if !c.text.is_empty() {
        println!("{}", plain(&c.text));
    }
}

pub fn run(paths: &Paths, cmd: ChatCmd) -> Result<(), Fail> {
    match cmd {
        ChatCmd::New {
            cwd,
            title,
            from,
            api,
            argv,
        } => {
            // 裸的 `berth`：daemon 换成它旁边的那个（远程窗口也是 daemon 那台机器上的）。
            let (argv, title) = match api {
                true => {
                    let chat_agent = berth_client::config::default_path()
                        .and_then(|p| berth_client::config::load(&p).0)
                        .map(|c| c.chat_agent)
                        .unwrap_or_default();
                    let argv = api_argv(&chat_agent);
                    let name = api_title(&argv);
                    (argv, title.or(Some(name)))
                }
                false => (argv, title),
            };
            let cwd = match cwd {
                Some(c) => c,
                None => std::env::current_dir().map_err(|e| Fail::new(e.to_string()))?,
            };
            let cwd = std::path::absolute(&cwd).map_err(|e| Fail::new(e.to_string()))?;
            let r = ask(
                paths,
                Op::New(ChatNew {
                    cwd: cwd.display().to_string(),
                    argv,
                    title: title.unwrap_or_default(),
                    from_pane: from.unwrap_or_default(),
                }),
            )?;
            println!("{}", r.pane);
        }
        ChatCmd::Continue { pane } => {
            let r = ask(paths, Op::Continue(pane))?;
            println!("{}", r.pane);
        }
        ChatCmd::Send { pane, text, wait } => {
            let before = read(paths, &pane, u64::MAX)?;
            ask(
                paths,
                Op::Send(ChatSend {
                    pane: pane.clone(),
                    text,
                }),
            )?;
            if !wait {
                return Ok(());
            }
            // 等到：握完了手、排着的都送了、这一轮做完了（轮数比发之前多）。一直连着收状态推送，有变化就再问。
            let mut after = before.seq;
            let mut watch = crate::task::Watch::new(paths)?;
            loop {
                watch.until_change();
                let r = read(paths, &pane, after)?;
                for c in &r.cards {
                    print(c, false);
                }
                after = r.seq.max(after);
                if !r.ended.is_empty() {
                    return Err(Fail::new(plain(&r.ended)));
                }
                if r.ready && !r.busy && r.queued == 0 && r.turns > before.turns {
                    return Ok(());
                }
            }
        }
        ChatCmd::Read {
            pane,
            after,
            follow,
            json,
        } => {
            let mut after = after;
            loop {
                let r = read(paths, &pane, after)?;
                for c in &r.cards {
                    print(c, json);
                }
                after = r.seq.max(after);
                if !follow {
                    return Ok(());
                }
                if !r.ended.is_empty() {
                    return Err(Fail::new(plain(&r.ended)));
                }
                std::thread::sleep(Duration::from_millis(300));
            }
        }
        ChatCmd::Cancel { pane } => {
            ask(paths, Op::Cancel(pane))?;
        }
    }
    Ok(())
}

/// `chat new --api` 起的命令：设置里给 Chat 选了内置 API agent 就用那个，否则用 Claude。
fn api_argv(chat_agent: &[String]) -> Vec<String> {
    match chat_agent.starts_with(&["berth".to_string(), "acp-api".to_string()]) {
        true => chat_agent.to_vec(),
        false => ["berth", "acp-api", "--provider", "claude"]
            .map(String::from)
            .to_vec(),
    }
}

/// Chat 的标题：「<供应商> (API)」。
fn api_title(argv: &[String]) -> String {
    let id = argv
        .iter()
        .position(|a| a == "--provider")
        .and_then(|i| argv.get(i + 1))
        .map_or("claude", String::as_str);
    let name = berth_client::ai::find(id).map_or(id, |p| p.name);
    format!("{name} (API)")
}

#[cfg(test)]
mod api_tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn api_chat_uses_the_configured_provider_or_claude() {
        let mine = v(&["berth", "acp-api", "--provider", "deepseek", "--model", "m"]);
        assert_eq!(api_argv(&mine), mine);
        assert_eq!(api_title(&mine), "DeepSeek (API)");
        let other = api_argv(&v(&["gemini", "--acp"]));
        assert_eq!(other, v(&["berth", "acp-api", "--provider", "claude"]));
        assert_eq!(api_title(&other), "Claude (API)");
    }
}
