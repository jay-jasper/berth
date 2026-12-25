//! 执行过的命令（终端像 Mac 的 spec B5、B6）：开着 shell 集成的 zsh 里跑命令，daemon 记进历史；补全在 pane 的目录里补。
#![cfg(unix)]

mod common;

use std::time::{Duration, Instant};

use common::*;
use term_proto::msg::{ClientKind, CompleteRequest, HistoryRequest, request, response};

fn ask(p: &berthd::paths::Paths, req: request::Req) -> response::Resp {
    berthd::client::Client::connect(p, ClientKind::Cli)
        .unwrap()
        .request(req, Duration::from_secs(10))
        .unwrap()
}

#[test]
fn commands_run_in_zsh_land_in_history_and_completion_works() {
    let zsh = std::path::Path::new("/bin/zsh");
    if !zsh.exists() {
        return;
    }
    // 空的家目录：不读开发者自己的 .zshrc（Berth 的 shell 集成照常装上）。
    let home = std::env::temp_dir().join(format!("bchist{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let d = start_daemon_with("hist", &[("HOME", home.to_str().unwrap())]);
    let id = ok(berth(&d.paths, &["pane", "new", "--", "/bin/zsh"]))
        .trim()
        .to_string();
    // 等提示符（shell 集成装好）再打命令。
    std::thread::sleep(Duration::from_millis(1500));
    ok(berth(
        &d.paths,
        &[
            "pane",
            "send",
            &id,
            "--text",
            "echo berth-history-probe",
            "--enter",
        ],
    ));
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let got = ask(
            &d.paths,
            request::Req::History(HistoryRequest {
                query: "probe".into(),
                limit: 10,
            }),
        );
        let response::Resp::History(h) = got else {
            panic!("{got:?}")
        };
        if h.entries
            .iter()
            .any(|e| e.text == "echo berth-history-probe" && e.exit == 0)
        {
            break;
        }
        assert!(Instant::now() < deadline, "{:?}", h.entries);
        std::thread::sleep(Duration::from_millis(300));
    }
    let got = ask(
        &d.paths,
        request::Req::Complete(CompleteRequest {
            pane: id,
            text: "ech".into(),
            caret: 3,
        }),
    );
    let response::Resp::Complete(c) = got else {
        panic!("{got:?}")
    };
    assert!(c.items.iter().any(|i| i == "echo "), "{:?}", c.items);
}
