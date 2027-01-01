mod common;

use std::time::{Duration, Instant};

use common::*;

fn json(s: &str) -> serde_json::Value {
    serde_json::from_str(s).unwrap_or_else(|e| panic!("bad json {s:?}: {e}"))
}

fn new_pane(p: &berthd::paths::Paths, argv: Vec<String>) -> String {
    let mut args = vec!["pane", "new", "--"];
    args.extend(argv.iter().map(String::as_str));
    ok(berth(p, &args)).trim().to_string()
}

#[test]
fn ls_is_empty_then_lists_a_new_pane() {
    let d = start_daemon("ls");
    let v = json(&ok(berth(&d.paths, &["ls", "--json"])));
    assert_eq!(v["panes"].as_array().unwrap().len(), 0);
    let id = new_pane(&d.paths, sh(&sleep_cmd(30)));
    assert_eq!(id.len(), 8, "{id:?}");
    let v = json(&ok(berth(&d.paths, &["ls", "--json"])));
    assert_eq!(v["panes"][0]["id"], id.as_str());
    assert_eq!(v["panes"][0]["alive"], true);
    let text = ok(berth(&d.paths, &["ls"]));
    assert!(text.contains(&id), "{text}");
}

#[test]
fn send_and_capture() {
    let d = start_daemon("send");
    // Windows：%x% 在 cmd 解析整行时就展开了，要用延迟展开 !x!。
    let argv = if cfg!(windows) {
        vec![
            "cmd.exe".to_string(),
            "/v:on".into(),
            "/c".into(),
            "set /p x= & echo got:!x! & ping -n 30 127.0.0.1 >nul".into(),
        ]
    } else {
        sh(&format!("read x; echo \"got:$x\"; {}", sleep_cmd(30)))
    };
    let id = new_pane(&d.paths, argv);
    ok(berth(
        &d.paths,
        &["pane", "send", &id, "--text", "hello", "--enter"],
    ));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let text = ok(berth(&d.paths, &["pane", "capture", &id]));
        if text.contains("got:hello") {
            break;
        }
        assert!(Instant::now() < deadline, "{text}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn capture_reaches_into_scrollback() {
    // 输出 200 行（屏幕放不下），然后停住。
    let d = start_daemon("scrollback");
    let argv = if cfg!(windows) {
        vec![
            "cmd.exe".to_string(),
            "/c".into(),
            "(for /l %i in (1,1,200) do @echo line-%i) & echo done & ping -n 30 127.0.0.1 >nul"
                .into(),
        ]
    } else {
        sh(&format!(
            "i=1; while [ $i -le 200 ]; do echo line-$i; i=$((i+1)); done; echo done; {}",
            sleep_cmd(30)
        ))
    };
    let id = new_pane(&d.paths, argv);
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let text = ok(berth(&d.paths, &["pane", "capture", &id]));
        if text.lines().any(|l| l.trim() == "done") {
            break;
        }
        assert!(Instant::now() < deadline, "{text}");
        std::thread::sleep(Duration::from_millis(100));
    }
    // 不带 --lines：只有屏幕上的，最早的那些行已经滚走了。
    let screen = ok(berth(&d.paths, &["pane", "capture", &id]));
    assert!(!screen.lines().any(|l| l.trim() == "line-1"), "{screen}");
    // 带 --lines：滚出屏幕的也拿得到，顺序不乱。
    let text = ok(berth(&d.paths, &["pane", "capture", &id, "--lines", "150"]));
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    assert_eq!(lines.len(), 150, "{text}");
    let at = |s: &str| lines.iter().position(|l| *l == s);
    let (a, b, c) = (
        at("line-60").unwrap(),
        at("line-61").unwrap(),
        at("line-200").unwrap(),
    );
    assert!(a + 1 == b && b < c, "{text}");
    assert!(at("line-1").is_none());
    // 要的比有的多：全部给出，从第一行起。
    let all = ok(berth(
        &d.paths,
        &["pane", "capture", &id, "--lines", "100000"],
    ));
    assert!(all.lines().any(|l| l.trim() == "line-1"), "{all}");
    assert!(all.lines().count() >= 201, "{all}");
}

#[test]
fn missing_pane_exits_4() {
    let d = start_daemon("miss");
    let o = berth(&d.paths, &["pane", "capture", "nosuch"]);
    assert_eq!(o.status.code(), Some(4));
    assert!(String::from_utf8_lossy(&o.stderr).contains("berth:"));
}

#[test]
fn daemon_unreachable_exits_5() {
    // docs/10 第 4 节：5 = daemon 不可达。
    let p = paths("unreach");
    let o = berth_no_autostart(&p, &["ls"]);
    assert_eq!(o.status.code(), Some(5));
}

#[test]
fn usage_errors_exit_2() {
    let d = start_daemon("usage");
    let id = new_pane(&d.paths, sh(&sleep_cmd(30)));
    assert_eq!(
        berth(&d.paths, &["pane", "resize", &id, "wide"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        berth(&d.paths, &["pane", "send", &id]).status.code(),
        Some(2)
    );
    assert_eq!(
        berth(&d.paths, &["attach", &id, "--detach-key", "x"])
            .status
            .code(),
        Some(2)
    );
}

#[test]
fn attach_to_a_busy_pane_exits_3() {
    // docs/10 第 4 节：3 = 冲突（pane 已有 attach 端）。
    let d = start_daemon("busy");
    let id = new_pane(&d.paths, sh(&sleep_cmd(30)));
    let _holder = berthd::client::Client::connect(&d.paths, term_proto::msg::ClientKind::Attach)
        .unwrap()
        .attach(&id, 80, 24, false)
        .unwrap();
    assert_eq!(berth(&d.paths, &["attach", &id]).status.code(), Some(3));
}

#[test]
fn close_removes_the_pane() {
    let d = start_daemon("close");
    let id = new_pane(&d.paths, sh(&sleep_cmd(30)));
    ok(berth(&d.paths, &["pane", "close", &id, "--grace", "500ms"]));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let v = json(&ok(berth(&d.paths, &["ls", "--json"])));
        if v["panes"].as_array().unwrap().is_empty() {
            break;
        }
        assert!(Instant::now() < deadline, "{v}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// S4a：鼠标、焦点、带新修饰键的按键经 daemon 编码后写给程序；程序没开对应的模式时不写。
#[cfg(unix)]
#[test]
fn mouse_focus_and_extended_keys_reach_the_program() {
    use term_proto::msg::{KeyInput, MouseInput, NamedKey, pane_input::Event};
    let d = start_daemon("mouse-input");
    let wait = |id: &str, want: &str| {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let text = ok(berth(&d.paths, &["pane", "capture", id]));
            if text.contains(want) {
                return text;
            }
            assert!(Instant::now() < deadline, "want {want:?} in {text}");
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    let press = Event::Mouse(MouseInput {
        kind: 0,
        button: 1,
        x: 2,
        y: 1,
        ..Default::default()
    });
    let super_a = Event::Key(KeyInput {
        key: NamedKey::Char as i32,
        ch: 'a' as u32,
        sup: true,
        ..Default::default()
    });
    let mut c =
        berthd::client::Client::connect(&d.paths, term_proto::msg::ClientKind::Cli).unwrap();

    // 开了鼠标（SGR 编码）、焦点上报、Kitty 键盘协议的程序：三样都收到。
    let on = new_pane(
        &d.paths,
        sh(
            "stty -icanon -echo min 1; printf '\\033[?1000h\\033[?1006h\\033[?1004h\\033[>1u'; echo ready; cat -v",
        ),
    );
    wait(&on, "ready");
    c.input(&on, press.clone()).unwrap();
    c.input(&on, Event::Focus(true)).unwrap();
    c.input(&on, super_a).unwrap();
    c.input(&on, Event::Text("end".into())).unwrap();
    let text = wait(&on, "end");
    assert!(text.contains("^[[<0;3;2M^[[I^[[97;9uend"), "{text}");

    // 什么都没开的程序：鼠标与焦点不写给它，不认识的事件类型也不写。
    let off = new_pane(&d.paths, sh("stty -icanon -echo min 1; echo ready; cat -v"));
    wait(&off, "ready");
    c.input(&off, press).unwrap();
    c.input(&off, Event::Focus(false)).unwrap();
    c.input(
        &off,
        Event::Mouse(MouseInput {
            kind: 9,
            button: 1,
            ..Default::default()
        }),
    )
    .unwrap();
    c.input(&off, Event::Text("end".into())).unwrap();
    let text = wait(&off, "end");
    assert!(text.contains("ready") && !text.contains("^["), "{text}");
}

/// pane 命名规格：用户起的名字与程序标题分开放，名字在 daemon 重启后还在。
#[cfg(unix)]
#[test]
fn rename_keeps_the_given_name_apart_from_the_program_title() {
    let p = paths("rn");
    let id = new_pane(
        &p,
        sh(&format!(
            "printf '\\033]2;prog-title\\007'; {}",
            sleep_cmd(60)
        )),
    );
    let pane = |p: &berthd::paths::Paths| {
        let v = json(&ok(berth(p, &["ls", "--json"])));
        v["panes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["id"] == id.as_str())
            .cloned()
            .unwrap()
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while pane(&p)["title"] != "prog-title" {
        assert!(std::time::Instant::now() < deadline, "{}", pane(&p));
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    ok(berth(&p, &["pane", "rename", &id, "mine"]));
    let v = pane(&p);
    assert_eq!(
        (v["name"].as_str(), v["title"].as_str()),
        (Some("mine"), Some("prog-title"))
    );
    assert!(ok(berth(&p, &["ls"])).contains("— mine"));

    // daemon 重启：起的名字还在。
    ok(berth(&p, &["daemon", "stop"]));
    assert_eq!(pane(&p)["name"], "mine");

    ok(berth(&p, &["pane", "rename", &id, ""]));
    assert_eq!(pane(&p)["name"], "");
    assert!(
        !berth(&p, &["pane", "rename", "nosuchpane", "x"])
            .status
            .success()
    );
    assert!(
        !berth(&p, &["pane", "rename", &id, "a\u{7}b"])
            .status
            .success()
    );
    shutdown(&p);
}

/// 放连接文件的目录别人也能访问：说清楚怎么修（chmod 700），不是一大段英文。
#[cfg(unix)]
#[test]
fn an_open_socket_directory_is_explained() {
    use std::os::unix::fs::PermissionsExt;
    let p = paths("sockmode");
    std::fs::create_dir_all(&p.run_dir).unwrap();
    std::fs::set_permissions(&p.run_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let o = berth(&p, &["ls"]);
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("chmod 700"), "{err}");
}

/// BERTH_JSON=v1：--json 的输出套上统一外壳；出错时标准输出上是 ok=false 的外壳。
#[test]
fn json_envelope_when_asked() {
    let p = paths("envelope");
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_berth"))
        .args(["ls", "--json"])
        .envs(envs(&p))
        .env("BERTH_JSON", "v1")
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(
        (v["schema"].as_str(), v["ok"].as_bool()),
        (Some("berth.v1"), Some(true)),
        "{v}"
    );
    assert!(v["data"]["panes"].is_array(), "{v}");
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_berth"))
        .args(["pane", "capture", "nope"])
        .envs(envs(&p))
        .env("BERTH_JSON", "v1")
        .output()
        .unwrap();
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["ok"], false, "{v}");
    assert_eq!(v["error"]["code"], 4, "{v}");
    shutdown(&p);
}
