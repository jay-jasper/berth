//! OSC 7501 记录表、探测应答、OSC 9（S2a 计划 1 Task 1；docs/02 第 2.1–2.2 节）。

use term_core::status::{BlockedKind, PROBE_REPLY, ProgramState};
use term_core::{TermEngine, TermEvent, Terminal};

fn fed(bytes: &[u8]) -> (Terminal, Vec<TermEvent>) {
    let mut t = Terminal::new(20, 5);
    let mut ev = Vec::new();
    t.feed(bytes, &mut ev);
    (t, ev)
}

fn b64(s: &str) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let b = s.as_bytes();
    let mut out = String::new();
    for chunk in b.chunks(3) {
        let n = chunk.len();
        let v = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= n {
                out.push(A[((v >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[test]
fn root_report_sets_state_kind_msg() {
    let (t, ev) = fed(format!(
        "\x1b]7501;state=blocked:kind=permission:app=claude-code:msg={}\x1b\\",
        b64("Bash: rm")
    )
    .as_bytes());
    let r = t.status().unwrap();
    assert_eq!(
        (r.state, r.kind, r.app.as_deref(), r.msg.as_deref()),
        (
            ProgramState::Blocked,
            Some(BlockedKind::Permission),
            Some("claude-code"),
            Some("Bash: rm")
        )
    );
    assert!(ev.contains(&TermEvent::Status));
}

#[test]
fn bad_pairs_are_skipped_and_bad_reports_dropped() {
    assert_eq!(
        fed(b"\x1b]7501;state=working:junk:progress=40\x07")
            .0
            .status()
            .unwrap()
            .progress,
        Some(40)
    );
    assert!(fed(b"\x1b]7501;state=sleeping\x07").0.status().is_none());
    assert!(
        fed(format!("\x1b]7501;state=done:msg={}\x07", b64("a\x1bb")).as_bytes())
            .0
            .status()
            .is_none()
    );
    assert_eq!(
        fed(b"\x1b]7501;state=working:kind=permission\x07")
            .0
            .status()
            .unwrap()
            .kind,
        None
    );
    // 没有 state：整条忽略
    assert!(fed(b"\x1b]7501;app=x\x07").0.status().is_none());
}

#[test]
fn probe_is_answered() {
    let mut t = Terminal::new(10, 2);
    t.feed(b"\x1b]7501;?\x1b\\", &mut Vec::new());
    assert_eq!(t.take_replies(), PROBE_REPLY);
}

#[test]
fn child_records_inherit_app_and_effective_prefers_root() {
    let (t, _) = fed(b"\x1b]7501;id=a:state=working:app=codex\x07\x1b]7501;id=a/b:state=blocked:kind=question\x07");
    let r = t.status().unwrap();
    assert_eq!(
        (r.id.as_str(), r.state, r.app.as_deref()),
        ("a/b", ProgramState::Blocked, Some("codex"))
    );
    let (t, _) = fed(b"\x1b]7501;state=idle\x07\x1b]7501;id=a:state=working\x07");
    assert_eq!(t.status().unwrap().id, "");
}

#[test]
fn clear_removes_the_record() {
    let (t, _) = fed(b"\x1b]7501;state=working\x07\x1b]7501;state=clear\x07");
    assert!(t.status().is_none());
}

#[test]
fn transient_records_drop_on_prompt_mark_and_ris_clears_all() {
    let (t, _) = fed(b"\x1b]7501;state=working\x07\x1b]133;A\x07");
    assert!(t.status().is_none());
    let (t, _) = fed(b"\x1b]7501;state=done\x07\x1b]133;A\x07");
    assert_eq!(t.status().unwrap().state, ProgramState::Done);
    let (t, _) = fed(b"\x1b]7501;state=done\x07\x1bc");
    assert!(t.status().is_none());
    let (mut t, _) = fed(b"\x1b]7501;state=working\x07");
    t.drop_transient_status();
    assert!(t.status().is_none());
}

#[test]
fn table_is_capped_at_256_records() {
    let mut s = String::new();
    for i in 0..300 {
        s.push_str(&format!("\x1b]7501;id=r{i}:state=working\x07"));
    }
    let (t, _) = fed(s.as_bytes());
    assert_eq!(t.status_records(), 256);
    // 最早的 r0 已被淘汰：effective 是最近更新的 r299
    assert_eq!(t.status().unwrap().id, "r299");
}

#[test]
fn oversized_fields_drop_the_report() {
    let long_app = "a".repeat(33);
    assert!(
        fed(format!("\x1b]7501;state=idle:app={long_app}\x07").as_bytes())
            .0
            .status()
            .is_none()
    );
    let deep = (0..9)
        .map(|i| format!("s{i}"))
        .collect::<Vec<_>>()
        .join("/");
    assert!(
        fed(format!("\x1b]7501;id={deep}:state=idle\x07").as_bytes())
            .0
            .status()
            .is_none()
    );
}

#[test]
fn osc9_notification_but_not_progress() {
    let (_, ev) = fed(b"\x1b]9;hello\x1b\\");
    assert!(ev.contains(&TermEvent::Osc9("hello".into())));
    let (_, ev) = fed(b"\x1b]9;4;50\x1b\\");
    assert!(!ev.iter().any(|e| matches!(e, TermEvent::Osc9(_))));
}

#[test]
fn osc777_and_osc99_notify() {
    let notify = |t: &str, b: &str| TermEvent::Notify {
        title: t.into(),
        body: b.into(),
    };
    let (_, ev) = fed(b"\x1b]777;notify;Build;done\x07");
    assert!(ev.contains(&notify("Build", "done")), "{ev:?}");
    let (_, ev) = fed(b"\x1b]99;;hello\x1b\\");
    assert!(ev.contains(&notify("", "hello")), "{ev:?}");
    let (_, ev) = fed(b"\x1b]99;p=title;Hi\x1b\\");
    assert!(ev.contains(&notify("Hi", "")), "{ev:?}");
    for quiet in [&b"\x1b]99;d=0;part\x1b\\"[..], b"\x1b]777;other;x\x07"] {
        let (_, ev) = fed(quiet);
        assert!(
            !ev.iter().any(|e| matches!(e, TermEvent::Notify { .. })),
            "{ev:?}"
        );
    }
}
