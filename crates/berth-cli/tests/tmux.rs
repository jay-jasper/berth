//! `berth claude-teams` 与假 tmux（规格 2026-12-21）：假的 claude 按 agent teams 的顺序调 tmux。
#![cfg(unix)]

mod common;

use std::time::{Duration, Instant};

use common::*;

const FAKE_CLAUDE: &str = r#"#!/bin/sh
out="$OUT"
until_screen() {
  i=0
  while ! tmux capture-pane -p -t "$1" | grep -q "$2"; do
    i=$((i+1)); [ $i -gt 150 ] && return 1; sleep 0.2
  done
}
{
echo "TMUX=$TMUX"
echo "PANE=$TMUX_PANE"
echo "TEAMS=$CLAUDE_CODE_EXPERIMENTAL_AGENT_TEAMS"
echo "WHICH=$(command -v tmux)"
echo "VERSION=$(tmux -V)"
echo "ME=$(tmux display-message -p '#{session_name}:#{window_id}.#{pane_id}')"
new=$(tmux split-window -h -d -P -F '#{pane_id}' 'echo "teammate-up tp=$TMUX_PANE"; cat')
echo "NEW=$new"
until_screen "$new" teammate-up; echo "UP=$?"
tmux select-pane -t "$new" -T researcher
tmux send-keys -t "$new" -l 'ping-from-leader'
tmux send-keys -t "$new" Enter
until_screen "$new" 'ping-from-leader'; echo "PING=$?"
echo "CAP<<"; tmux capture-pane -p -t "$new"; echo ">>"
h=$(tmux split-window -d -P -F '#{pane_id}' 'seq 1 200; echo seq-done; cat')
until_screen "$h" seq-done
echo "SCREEN_HAS_5=$(tmux capture-pane -p -t "$h" | grep -cx 5)"
echo "HIST_HAS_5=$(tmux capture-pane -p -S -300 -t "$h" | grep -cx 5)"
echo "ALL_HAS_1=$(tmux capture-pane -p -S - -t "$h" | grep -cx 1)"
tmux kill-pane -t "$h"
echo "COUNT=$(tmux list-panes -F '#{pane_id}' | wc -l | tr -d ' ')"
tmux respawn-pane -t "$new" 'echo nope'; echo "RESPAWN_BUSY=$?"
tmux respawn-pane -k -t "$new" 'echo respawned-ok; cat'; echo "RESPAWN=$?"
until_screen "$new" respawned-ok; echo "AGAIN=$?"
echo "TITLE=$(tmux display-message -p -t "$new" '#{pane_title}')"
# leader 报了自己的当前目录：不带 -c 的跟着它，带 -c 的以 -c 为准。
printf '\033]7;file://localhost%s\007' "$DIR_A" > /dev/tty
i=0; got=
while [ "$got" != "$DIR_A" ] && [ $i -lt 50 ]; do
  p=$(tmux split-window -d -P -F '#{pane_id}' 'cat')
  got=$(tmux display-message -p -t "$p" '#{pane_current_path}'); tmux kill-pane -t "$p"
  i=$((i+1)); sleep 0.1
done
echo "NEAR=$got"
p=$(tmux split-window -d -c "$DIR_B" -P -F '#{pane_id}' 'cat')
echo "CWD=$(tmux display-message -p -t "$p" '#{pane_current_path}')"; tmux kill-pane -t "$p"
t2=$(tmux split-window -d -P -F '#{pane_id}' "trap '' TERM HUP; echo stubborn; while :; do sleep 1; done")
until_screen "$t2" stubborn
# 它的错误信息会插进下面那一行中间：不要。
tmux respawn-pane -k -t "$t2" 'echo should-not-run; cat' 2>/dev/null & rp=$!
sleep 0.5
tmux kill-pane -t "$t2"; echo "KILL2=$?"
wait $rp; echo "RESPAWN_CLOSED=$?"
t3=$(tmux split-window -d -P -F '#{pane_id}' 'echo short-lived')
i=0; while [ "$(tmux display-message -p -t "$t3" '#{pane_dead}')" != 1 ] && [ $i -lt 100 ]; do i=$((i+1)); sleep 0.2; done
tmux respawn-pane -t "$t3" 'echo revived; cat'; echo "REVIVE=$?"
until_screen "$t3" revived; echo "REVIVED=$?"
tmux kill-pane -t "$t3"
tmux kill-pane -t "$new"
i=0; while [ "$(tmux list-panes -F x | wc -l | tr -d ' ')" != 1 ] && [ $i -lt 100 ]; do i=$((i+1)); sleep 0.2; done
echo "COUNT2=$(tmux list-panes -F x | wc -l | tr -d ' ')"
tmux bogus-cmd; echo "BOGUS=$?"
tmux set-option -g mouse on; echo "SET=$?"
echo DONE
} > "$out.tmp" 2>&1
mv "$out.tmp" "$out"
cat
"#;

#[test]
fn agent_teams_turn_teammates_into_panes() {
    let d = start_daemon("tm");
    let dir = d.paths.data_dir.parent().unwrap().join("fake");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let claude = bin.join("claude");
    std::fs::write(&claude, FAKE_CLAUDE).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = dir.join("out");
    let (dir_a, dir_b) = (dir.join("a"), dir.join("b"));
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();

    let script = format!(
        "PATH='{}':$PATH OUT='{}' DIR_A='{}' DIR_B='{}' exec '{}' claude-teams --some-flag",
        bin.display(),
        out.display(),
        dir_a.display(),
        dir_b.display(),
        env!("CARGO_BIN_EXE_berth")
    );
    let mut args = vec!["pane", "new", "--"];
    let argv = sh(&script);
    args.extend(argv.iter().map(String::as_str));
    let leader = ok(berth(&d.paths, &args)).trim().to_string();

    let deadline = Instant::now() + Duration::from_secs(90);
    while !out.exists() {
        let screen = stdout(&berth(&d.paths, &["pane", "capture", &leader]));
        assert!(
            Instant::now() < deadline,
            "no result; leader screen:\n{screen}"
        );
        std::thread::sleep(Duration::from_millis(200));
    }
    let text = std::fs::read_to_string(&out).unwrap();
    let get = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(&format!("{k}=")))
            .unwrap_or_else(|| panic!("{k} missing:\n{text}"))
            .to_string()
    };
    let me = berth_client::ids::tmux_pane(&leader).unwrap();
    assert!(get("TMUX").contains("/tmux-shim/"), "{text}");
    assert_eq!(get("PANE"), me, "{text}");
    assert_eq!(get("TEAMS"), "1");
    assert!(get("WHICH").ends_with("/tmux-shim/tmux"), "{text}");
    assert_eq!(get("VERSION"), "tmux 3.4");
    assert_eq!(get("ME"), format!("berth:@1.{me}"));
    let new = get("NEW");
    let new_id = berth_client::ids::from_tmux_pane(&new).expect("a %n pane id");
    assert_eq!(get("UP"), "0", "{text}");
    // teammate 的 pane 拿到了自己的 TMUX_PANE。
    assert!(text.contains(&format!("tp={new}")), "{text}");
    assert_eq!(get("PING"), "0", "{text}");
    assert_eq!(get("COUNT"), "2", "{text}");
    // capture-pane -S：负数往历史里取，「-」从历史的开头。
    assert_eq!(get("SCREEN_HAS_5"), "0", "{text}");
    assert_eq!(get("HIST_HAS_5"), "1", "{text}");
    assert_eq!(get("ALL_HAS_1"), "1", "{text}");
    assert_ne!(get("RESPAWN_BUSY"), "0", "{text}");
    assert_eq!(get("RESPAWN"), "0", "{text}");
    assert_eq!(get("AGAIN"), "0", "{text}");
    // 换了进程，名字还在、编号不变。
    assert_eq!(get("TITLE"), "researcher", "{text}");
    assert_eq!(get("NEAR"), dir_a.to_string_lossy(), "{text}");
    assert_eq!(get("CWD"), dir_b.to_string_lossy(), "{text}");
    // 等着换进程时被关掉：不再换，换的请求报错。
    assert_eq!(get("KILL2"), "0", "{text}");
    assert_ne!(get("RESPAWN_CLOSED"), "0", "{text}");
    assert!(!text.contains("should-not-run"), "{text}");
    // 已经退出的不用 -k 也能换。
    assert_eq!(get("REVIVE"), "0", "{text}");
    assert_eq!(get("REVIVED"), "0", "{text}");
    assert_eq!(get("COUNT2"), "1", "{text}");
    assert_ne!(get("BOGUS"), "0");
    assert_eq!(get("SET"), "0");
    assert!(text.contains("DONE"));

    // 关掉了的 teammate 不在了；日志记了命令，不记发送的内容。
    let ls = ok(berth(&d.paths, &["ls"]));
    assert!(!ls.contains(&new_id), "{ls}");
    let log = std::fs::read_to_string(d.paths.data_dir.join("logs/tmux-shim.log")).unwrap();
    assert!(log.contains("bogus-cmd  FAILED"), "{log}");
    assert!(log.contains("split-window"), "{log}");
    assert!(!log.contains("ping-from-leader"), "{log}");
}

#[test]
fn claude_teams_needs_a_berth_pane() {
    let p = paths("tmn");
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_berth"))
        .arg("claude-teams")
        .envs(envs(&p))
        .env_remove("BERTH_PANE_ID")
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("Berth 的 pane"));
    // 不在 claude-teams 里调假 tmux：报错。
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_berth"))
        .args(["tmux", "list-panes"])
        .envs(envs(&p))
        .env_remove("TMUX")
        .output()
        .unwrap();
    assert!(!o.status.success());
}
