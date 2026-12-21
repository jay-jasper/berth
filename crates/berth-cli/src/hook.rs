//! `berth hook <事件> --agent <agent> [PAYLOAD]`：agent 的 hook 调用它上报事件（S2 规格 5.3）。
//! 无论发生什么都退出码 0、不往 stdout 写多余的东西：不能让 agent 因为 Berth 失败。

use std::io::{IsTerminal, Read};
use std::sync::mpsc::channel;
use std::time::Duration;

use berth_client::client::Client;
use berth_client::paths::Paths;
use term_proto::msg::command_envelope::Command;
use term_proto::msg::command_reply::Reply;
use term_proto::msg::{ClientKind, Hook};

/// 整个 hook 调用的时间上限。
const TOTAL: Duration = Duration::from_secs(2);
/// `--wait`（Feed）的上限：daemon 120 秒交还，留点余量；Claude 那边的 hook 超时是 150 秒。
const TOTAL_WAIT: Duration = Duration::from_secs(140);
/// payload 最多读这么多（与 daemon 一侧的上限一致）。
const MAX_PAYLOAD: u64 = 4 * 1024 * 1024;

/// 读 stdin（不是终端时），最多 `MAX_PAYLOAD` 字节。
fn read_stdin() -> String {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return String::new();
    }
    let mut buf = String::new();
    let _ = stdin.lock().take(MAX_PAYLOAD).read_to_string(&mut buf);
    buf
}

/// 上报并返回要写到 stdout 的内容；任何失败都返回空串。
fn report(
    paths: &Paths,
    event: String,
    agent: String,
    payload: Option<String>,
    wait: bool,
) -> String {
    let payload = payload.unwrap_or_else(read_stdin);
    // 没有事件数据（stdin 为空）也是一个事件：当作空对象。
    let payload = if payload.trim().is_empty() {
        "{}".to_string()
    } else {
        payload
    };
    // 不自动拉起 daemon：它不在就说明用户没在用 Berth 的 pane。
    let Ok(mut c) = Client::connect(paths, ClientKind::Cli) else {
        return String::new();
    };
    match c.command(Command::Hook(Hook {
        wait,
        agent,
        event,
        payload,
        teams: crate::tmux::in_teams(),
    })) {
        Ok(r) => match r.reply {
            Some(Reply::Ack(a)) => a.output,
            _ => String::new(),
        },
        Err(_) => String::new(),
    }
}

/// 在后台线程里上报，最多等 `TOTAL`；超时就当什么都没发生。
pub fn run(paths: &Paths, event: String, agent: String, payload: Option<String>, wait: bool) {
    let (tx, rx) = channel();
    let paths = paths.clone();
    std::thread::spawn(move || {
        let _ = tx.send(report(&paths, event, agent, payload, wait));
    });
    if let Ok(out) = rx.recv_timeout(if wait { TOTAL_WAIT } else { TOTAL })
        && !out.is_empty()
    {
        println!("{out}");
    }
}
