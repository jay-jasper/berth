//! `berth hook`、`berth inbox read|unread`、`berth ls` 的状态（S2a 计划 2 Task 3）。
// 大部分用例只在 Unix 上跑（pane 里是 sh 脚本）：其他平台上辅助函数没人用。
#![cfg_attr(not(unix), allow(dead_code, unused_imports))]
mod common;

use std::process::Command;
use std::time::{Duration, Instant};

use common::*;

struct Cleanup(berth_client::paths::Paths);

impl Drop for Cleanup {
    fn drop(&mut self) {
        shutdown(&self.0);
    }
}

fn berth_exe() -> &'static str {
    env!("CARGO_BIN_EXE_berth")
}

fn quote(s: &str) -> String {
    if cfg!(windows) {
        // 脚本经 daemon 传给 cmd.exe：嵌在参数里的引号会被转义成 cmd 不认的 `\"`。
        // 路径里没有空格时不需要引号。
        if s.contains(' ') {
            format!("\"{s}\"")
        } else {
            s.to_string()
        }
    } else {
        format!("'{s}'")
    }
}

/// 新建一个跑 `script` 的 pane，返回它的 id。
fn pane(p: &berth_client::paths::Paths, script: &str) -> String {
    let mut args = vec!["pane", "new", "--"];
    let argv = sh(script);
    args.extend(argv.iter().map(String::as_str));
    ok(berth(p, &args)).trim().to_string()
}

fn status(p: &berth_client::paths::Paths, id: &str) -> serde_json::Value {
    let v: serde_json::Value = serde_json::from_str(&ok(berth(p, &["ls", "--json"]))).unwrap();
    v["panes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == id)
        .map(|x| x["status"].clone())
        .unwrap_or(serde_json::Value::Null)
}

fn wait_state(p: &berth_client::paths::Paths, id: &str, state: &str) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let s = status(p, id);
        if s["state"] == state {
            return s;
        }
        assert!(
            Instant::now() < deadline,
            "never {state}: {s}\nscreen:\n{}",
            stdout(&berth(p, &["pane", "capture", id]))
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn hook_from_inside_a_pane_sets_its_status() {
    let p = paths("hk1");
    let _c = Cleanup(p.clone());
    let null = if cfg!(windows) { "nul" } else { "/dev/null" };
    let id = pane(
        &p,
        &format!(
            "{} hook UserPromptSubmit --agent claude < {null} && {}",
            quote(berth_exe()),
            sleep_cmd(30)
        ),
    );
    let s = wait_state(&p, &id, "working");
    assert_eq!(s["source"], "hook");
}

#[cfg(unix)]
#[test]
fn hook_from_a_setsid_child_is_attributed() {
    let p = paths("hk2");
    let _c = Cleanup(p.clone());
    // 另立会话的子进程（Codex 0.155+ 这样跑 hook）：父进程链不变，仍归属这个 pane。
    let id = pane(
        &p,
        &format!(
            "perl -e 'use POSIX; setsid(); exec @ARGV' {} hook UserPromptSubmit --agent claude < /dev/null; sleep 30",
            quote(berth_exe())
        ),
    );
    wait_state(&p, &id, "working");
}

#[cfg(unix)]
#[test]
fn session_start_prints_context() {
    let p = paths("hk3");
    let _c = Cleanup(p.clone());
    let id = pane(
        &p,
        &format!(
            "echo '{{\"session_id\":\"s1\"}}' | {} hook SessionStart --agent claude; sleep 30",
            quote(berth_exe())
        ),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let text = ok(berth(&p, &["pane", "capture", &id]));
        if text.contains(&id) {
            break;
        }
        assert!(Instant::now() < deadline, "no context printed:\n{text}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(unix)]
#[test]
fn codex_notify_payload_from_argument() {
    let p = paths("hk4");
    let _c = Cleanup(p.clone());
    let id = pane(
        &p,
        &format!(
            "{} hook notify --agent codex '{{\"type\":\"agent-turn-complete\"}}' < /dev/null; sleep 30",
            quote(berth_exe())
        ),
    );
    wait_state(&p, &id, "done");
}

#[test]
fn hook_without_daemon_is_silent() {
    let p = paths("hk5");
    let start = Instant::now();
    let o = Command::new(berth_exe())
        .args(["hook", "Stop", "--agent", "claude"])
        .envs(envs(&p))
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(0), "{o:?}");
    assert!(o.stdout.is_empty(), "{o:?}");
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "{:?}",
        start.elapsed()
    );
}

#[cfg(unix)]
#[test]
fn inbox_read_and_unread() {
    let p = paths("hk6");
    let _c = Cleanup(p.clone());
    let b = quote(berth_exe());
    let id = pane(
        &p,
        &format!(
            "{b} hook UserPromptSubmit --agent claude < /dev/null; {b} hook Stop --agent claude < /dev/null; sleep 30"
        ),
    );
    let s = wait_state(&p, &id, "done");
    assert_eq!(
        (s["turn"].as_u64(), s["unread"].as_bool()),
        (Some(1), Some(true))
    );
    ok(berth(&p, &["inbox", "read", &id]));
    assert_eq!(status(&p, &id)["seen_turn"], 1);
    ok(berth(&p, &["inbox", "unread", &id]));
    assert_eq!(status(&p, &id)["seen_turn"], 0);
    let o = berth(&p, &["inbox", "read", "nope"]);
    assert_eq!(o.status.code(), Some(4));
}

/// pane 命名规格 3.4：一轮结束时跑配置里的总结命令（这里是假的），同一轮的提问只总结一次；默认关时不跑。
#[cfg(unix)]
fn summary_case(tag: &str, on: bool) -> (berth_client::paths::Paths, String, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let p = paths(tag);
    std::fs::create_dir_all(&p.data_dir).unwrap();
    let agent = p.data_dir.join("fake-agent");
    let calls = p.data_dir.join("calls");
    std::fs::write(
        &agent,
        format!(
            "#!/bin/sh\ncat >> '{}'\necho '---' >> '{}'\necho '\"Fix login redirect\".'\n",
            calls.display(),
            calls.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(
        p.data_dir.join("config.toml"),
        format!(
            "[naming]\nsummarize = {on}\ncommand = ['{}']\n",
            agent.display()
        ),
    )
    .unwrap();
    let b = quote(berth_exe());
    let turn = format!(
        "{b} hook UserPromptSubmit --agent claude '{{\"prompt\":\"please fix the login redirect\"}}' < /dev/null && \
         {b} hook Stop --agent claude '{{}}' < /dev/null"
    );
    // 第二轮等第一轮的总结跑完再来（测的是「同样的提问不再总结」，不是「正在总结时不再起」）；
    // 再过一会儿 Claude 退出（SessionEnd）：总结的名字该清掉。
    let id = pane(
        &p,
        &format!(
            "{turn} && n=0; while [ ! -s '{calls}' ] && [ $n -lt 50 ]; do sleep 0.1; n=$((n+1)); done; \
             sleep 1 && {turn} && sleep 3 && {b} hook SessionEnd --agent claude '{{}}' < /dev/null; sleep 30",
            calls = calls.display()
        ),
    );
    (p, id, calls)
}

#[cfg(unix)]
fn summary_of(p: &berth_client::paths::Paths, id: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(&ok(berth(p, &["ls", "--json"]))).unwrap();
    v["panes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == id)
        .and_then(|x| x["summary"].as_str())
        .unwrap_or_default()
        .to_string()
}

#[cfg(unix)]
#[test]
fn a_finished_turn_is_summarized_once_when_enabled() {
    let (p, id, calls) = summary_case("hk-sum", true);
    let _c = Cleanup(p.clone());
    let deadline = Instant::now() + Duration::from_secs(15);
    while summary_of(&p, &id) != "Fix login redirect" {
        assert!(
            Instant::now() < deadline,
            "summary: {:?}",
            summary_of(&p, &id)
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    // 第二轮同样的提问：不再调一次。
    std::thread::sleep(Duration::from_secs(3));
    let got = std::fs::read_to_string(&calls).unwrap();
    assert_eq!(got.matches("---").count(), 1, "{got}");
    assert!(got.contains("please fix the login redirect"), "{got}");
    // agent 退出：总结不再代表这个 pane。
    let deadline = Instant::now() + Duration::from_secs(10);
    while !summary_of(&p, &id).is_empty() {
        assert!(
            Instant::now() < deadline,
            "summary kept: {:?}",
            summary_of(&p, &id)
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(unix)]
#[test]
fn summaries_are_off_by_default() {
    let (p, id, calls) = summary_case("hk-nosum", false);
    let _c = Cleanup(p.clone());
    wait_state(&p, &id, "done");
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(summary_of(&p, &id), "");
    assert!(!calls.exists());
}

/// `berth pane prompt --wait`：话交给 agent，等这一轮做完才返回（回合号、最后几行）；agent 在等确认时不送。
#[cfg(unix)]
#[test]
fn prompt_waits_for_the_turn() {
    let p = paths("hk-wait");
    let _c = Cleanup(p.clone());
    let b = quote(berth_exe());
    let script = r#"$b=shift; sub h { system("$b hook $_[0] --agent claude </dev/null") } $|=1; print "\e[?2004h"; h("UserPromptSubmit"); h("Stop"); while (<STDIN>) { h("UserPromptSubmit"); sleep 1; print "got it\n"; h("Stop"); }"#;
    let id = pane(&p, &format!("exec perl -e '{script}' {b}"));
    wait_state(&p, &id, "done");
    let o = ok(berth(
        &p,
        &[
            "pane",
            "prompt",
            &id,
            "--text",
            "hello",
            "--wait",
            "--timeout",
            "20",
            "--json",
        ],
    ));
    let v: serde_json::Value = serde_json::from_str(&o).unwrap();
    assert_eq!(v["turn"], 2, "{v}");
    assert_eq!(v["state"], "done", "{v}");
    assert!(v["tail"].as_str().unwrap().contains("got it"), "{v}");
}

/// 读屏幕兜底（N12）：没有 hook、OSC 7501 的 agent CLI（这里是叫 codex 的 perl）停在批准画面上：认成 blocked。
#[cfg(unix)]
#[test]
fn screen_rules_spot_an_approval_prompt() {
    let p = paths("hk-screen");
    let _c = Cleanup(p.clone());
    std::fs::create_dir_all(&p.data_dir).unwrap();
    let codex = p.data_dir.join("codex");
    let perl = ["/usr/bin/perl", "/bin/perl"]
        .into_iter()
        .find(|p| std::path::Path::new(p).exists())
        .expect("perl");
    std::os::unix::fs::symlink(perl, &codex).unwrap();
    let script = r#"$|=1; print "  Would you like to run the following command?\n  1. Yes, proceed\n  2. No, and tell Codex what to do differently\n"; sleep 60"#;
    let id = pane(
        &p,
        &format!("exec {} -e '{script}'", quote(codex.to_str().unwrap())),
    );
    let s = wait_state(&p, &id, "blocked");
    assert_eq!(s["source"], "screen", "{s}");
}
