//! S3a 计划 2 Task 2：回合引擎（真实的 git，不经 daemon）。
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use berthd::turns::{Base, Engine, TurnsError};

static SEQ: AtomicU32 = AtomicU32::new(0);

fn plain(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => p.to_path_buf(),
    }
}

fn tmp(name: &str) -> PathBuf {
    berth_git::testdirs::sweep_old();
    let d = std::env::temp_dir().join(format!(
        "bturn{}-{}-{name}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    plain(&d.canonicalize().unwrap())
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn write(root: &Path, rel: &str, content: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, content).unwrap();
}

fn commit_all(root: &Path, msg: &str) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", msg, "--allow-empty"]);
}

fn repo(name: &str) -> PathBuf {
    let root = tmp(name);
    git(&root, &["init", "-q", "-b", "main"]);
    for (k, v) in [
        ("core.autocrlf", "false"),
        ("user.name", "t"),
        ("user.email", "t@t"),
        ("maintenance.auto", "false"),
        ("gc.auto", "0"),
    ] {
        git(&root, &["config", k, v]);
    }
    write(&root, "README.md", "hello\n");
    commit_all(&root, "init");
    root
}

fn engine_at(data: &Path) -> Engine {
    let g = berth_git::Git::probe()
        .unwrap()
        .with_env("GIT_CONFIG_NOSYSTEM", "1")
        .with_env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        );
    Engine::with_git(data.to_path_buf(), g)
}

fn engine() -> Engine {
    engine_at(&tmp("data"))
}

fn paths(r: &term_proto::msg::DiffReply) -> Vec<&str> {
    r.files.iter().map(|f| f.path.as_str()).collect()
}

#[test]
fn begin_end_then_latest_diff() {
    let root = repo("e1");
    let mut e = engine();
    e.begin("p1", "claude", &root, 100).unwrap();
    write(&root, "a.txt", "a\n");
    let t = e.end("p1", &root, 200, false).unwrap().unwrap();
    assert_eq!(t.meta.n, 1);
    let d = e.diff(Some("p1"), &root, &Base::LatestTurn, false).unwrap();
    assert_eq!(paths(&d), ["a.txt"]);
    assert_eq!(d.turn, 1);
    assert!(!d.base_label.is_empty() && !d.head_label.is_empty());
    assert!(d.patch.contains("+a"));
    assert!(!d.low_precision && !d.overlaps && !d.stale && !d.interrupted);
    let turns = e.turns("p1", &root).unwrap();
    assert_eq!(turns.len(), 1);
    let t = &turns[0];
    assert_eq!(
        (t.n, t.open, t.files_changed, t.started_ms, t.ended_ms),
        (1, false, 1, 100, 200)
    );
    assert_eq!(t.agent, "claude");
}

#[test]
fn between_turn_edits_are_excluded() {
    let root = repo("e2");
    let mut e = engine();
    e.begin("p1", "claude", &root, 1).unwrap();
    write(&root, "one.txt", "1\n");
    e.end("p1", &root, 2, false).unwrap();
    write(&root, "user.txt", "mine\n");
    e.begin("p1", "claude", &root, 3).unwrap();
    write(&root, "two.txt", "2\n");
    e.end("p1", &root, 4, false).unwrap();
    assert_eq!(
        paths(&e.diff(Some("p1"), &root, &Base::LatestTurn, true).unwrap()),
        ["two.txt"]
    );
    assert_eq!(
        paths(&e.diff(Some("p1"), &root, &Base::Turn(1), true).unwrap()),
        ["one.txt"]
    );
    assert_eq!(
        paths(
            &e.diff(Some("p1"), &root, &Base::SinceTurn(1), true)
                .unwrap()
        ),
        ["one.txt", "two.txt", "user.txt"]
    );
}

#[test]
fn open_turn_diffs_against_live_worktree() {
    let root = repo("e3");
    let mut e = engine();
    e.begin("p1", "claude", &root, 1).unwrap();
    write(&root, "wip.txt", "w\n");
    let d = e.diff(Some("p1"), &root, &Base::LatestTurn, true).unwrap();
    assert_eq!(paths(&d), ["wip.txt"]);
    let turns = e.turns("p1", &root).unwrap();
    assert!(turns[0].open);
    assert_eq!(turns[0].ended_ms, 0);
}

#[test]
fn interrupted_turn_is_closed_by_the_next_begin() {
    let root = repo("e4");
    let mut e = engine();
    e.begin("p1", "claude", &root, 1).unwrap();
    write(&root, "a.txt", "a\n");
    e.begin("p1", "claude", &root, 5).unwrap();
    write(&root, "b.txt", "b\n");
    e.end("p1", &root, 9, false).unwrap();
    let turns = e.turns("p1", &root).unwrap();
    assert_eq!(turns.len(), 2);
    assert!(turns[0].interrupted && !turns[0].open);
    assert_eq!(turns[0].ended_ms, 5);
    assert!(!turns[1].interrupted);
    let d1 = e.diff(Some("p1"), &root, &Base::Turn(1), true).unwrap();
    assert_eq!(paths(&d1), ["a.txt"]);
    assert!(d1.interrupted);
    assert_eq!(
        paths(&e.diff(Some("p1"), &root, &Base::Turn(2), true).unwrap()),
        ["b.txt"]
    );
}

#[test]
fn codex_completions_chain() {
    let root = repo("e5");
    let mut e = engine();
    assert!(e.complete("p1", "codex", &root, 1).unwrap().is_none());
    assert!(e.turns("p1", &root).unwrap().is_empty());
    write(&root, "a.txt", "a\n");
    let t = e.complete("p1", "codex", &root, 2).unwrap().unwrap();
    assert!(t.meta.low_precision);
    let turns = e.turns("p1", &root).unwrap();
    assert_eq!(turns.len(), 1);
    assert_eq!((turns[0].n, turns[0].low_precision), (1, true));
    assert_eq!(
        paths(&e.diff(Some("p1"), &root, &Base::LatestTurn, true).unwrap()),
        ["a.txt"]
    );
    write(&root, "b.txt", "b\n");
    e.complete("p1", "codex", &root, 3).unwrap();
    assert_eq!(
        paths(&e.diff(Some("p1"), &root, &Base::LatestTurn, true).unwrap()),
        ["b.txt"]
    );
}

#[test]
fn late_base_marks_low_precision() {
    let root = repo("e6");
    let mut e = engine();
    e.begin("p1", "claude", &root, 1).unwrap();
    e.mark_late("p1");
    let t = e.end("p1", &root, 2, false).unwrap().unwrap();
    assert!(t.meta.low_precision);
    e.begin("p1", "claude", &root, 3).unwrap();
    assert!(
        !e.end("p1", &root, 4, false)
            .unwrap()
            .unwrap()
            .meta
            .low_precision
    );
    e.begin("p1", "claude", &root, 5).unwrap();
    assert!(
        e.end("p1", &root, 6, true)
            .unwrap()
            .unwrap()
            .meta
            .low_precision
    );
}

#[test]
fn state_is_rebuilt_from_refs() {
    let root = repo("e7");
    let data = tmp("e7-data");
    let mut e = engine_at(&data);
    e.begin("p1", "claude", &root, 1).unwrap();
    write(&root, "a.txt", "a\n");
    drop(e);
    let mut e = engine_at(&data);
    let t = e.end("p1", &root, 2, false).unwrap().unwrap();
    assert_eq!(t.meta.n, 1);
    assert_eq!(e.begin("p1", "claude", &root, 3).unwrap().meta.n, 2);
    assert_eq!(
        paths(&e.diff(Some("p1"), &root, &Base::Turn(1), true).unwrap()),
        ["a.txt"]
    );
}

#[test]
fn subdirectory_cwd_maps_to_the_same_root() {
    let root = repo("e8");
    std::fs::create_dir_all(root.join("sub/deep")).unwrap();
    let elsewhere = tmp("e8-else");
    let mut e = engine();
    e.begin("p1", "claude", &root.join("sub/deep"), 1).unwrap();
    write(&root, "top.txt", "t\n");
    let t = e.end("p1", &elsewhere, 2, false).unwrap().unwrap();
    assert_eq!(Path::new(&t.meta.root), root);
    assert_eq!(
        paths(
            &e.diff(Some("p1"), &elsewhere, &Base::LatestTurn, true)
                .unwrap()
        ),
        ["top.txt"]
    );
}

#[test]
fn two_panes_overlap() {
    let root = repo("e9");
    let mut e = engine();
    e.begin("p1", "claude", &root, 10).unwrap();
    e.begin("p2", "claude", &root, 15).unwrap();
    write(&root, "x.txt", "x\n");
    e.end("p1", &root, 20, false).unwrap();
    e.end("p2", &root, 30, false).unwrap();
    for p in ["p1", "p2"] {
        let turns = e.turns(p, &root).unwrap();
        assert_eq!(turns.len(), 1, "{p}");
        assert_eq!(turns[0].n, 1);
        assert!(turns[0].overlaps, "{p}");
        assert!(
            e.diff(Some(p), &root, &Base::LatestTurn, true)
                .unwrap()
                .overlaps
        );
    }
}

#[test]
fn uncommitted_and_ref() {
    let root = repo("e10");
    git(&root, &["checkout", "-q", "-b", "feature"]);
    write(&root, "f.txt", "f\n");
    commit_all(&root, "feature");
    write(&root, "wip.txt", "w\n");
    let mut e = engine();
    assert_eq!(
        paths(&e.diff(None, &root, &Base::Uncommitted, true).unwrap()),
        ["wip.txt"]
    );
    assert_eq!(
        paths(
            &e.diff(None, &root, &Base::Ref("main".into()), true)
                .unwrap()
        ),
        ["f.txt", "wip.txt"]
    );
    assert!(matches!(
        e.diff(None, &root, &Base::LatestTurn, true),
        Err(TurnsError::NeedPane)
    ));
    assert!(matches!(
        e.diff(None, &root, &Base::Ref("nope".into()), true),
        Err(TurnsError::Git(_))
    ));
}

#[test]
fn uncaptured_paths_never_show() {
    let root = repo("e11");
    write(&root, ".env", "S=1\n");
    commit_all(&root, "oops");
    let mut e = engine();
    let d = e.diff(None, &root, &Base::Uncommitted, false).unwrap();
    assert!(paths(&d).is_empty(), "{:?}", d.files);
    assert!(!d.patch.contains("S=1"));
    assert_eq!(d.uncaptured.len(), 1);
    assert_eq!(
        (
            d.uncaptured[0].path.as_str(),
            d.uncaptured[0].reason.as_str()
        ),
        (".env", "secret")
    );
}

#[test]
fn stale_base_is_flagged() {
    let root = repo("e12");
    let data = tmp("e12-data");
    let mut e = engine_at(&data);
    e.begin("p1", "claude", &root, 1).unwrap();
    write(&root, "a.txt", "a\n");
    e.end("p1", &root, 2, false).unwrap();
    let shadow = std::fs::read_dir(data.join("shadow"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(shadow.join("objects/info/alternates"), "").unwrap();
    // 新引擎：不带着上一个引擎打开过的句柄（它会把 alternates 写回去）
    let d = e.diff(Some("p1"), &root, &Base::Turn(1), false);
    match d {
        Ok(d) => assert!(d.stale && d.files.is_empty() && d.patch.is_empty()),
        Err(err) => panic!("expected a stale reply, got {err}"),
    }
}

#[test]
fn not_a_repo_and_no_turn() {
    let plain_dir = tmp("e13");
    let mut e = engine();
    assert!(matches!(
        e.begin("p1", "claude", &plain_dir, 1),
        Err(TurnsError::NotARepo)
    ));
    let root = repo("e13b");
    assert!(matches!(
        e.diff(Some("p1"), &root, &Base::Turn(9), true),
        Err(TurnsError::NoSuchTurn)
    ));
    assert!(matches!(
        e.diff(Some("p1"), &root, &Base::LatestTurn, true),
        Err(TurnsError::NoSuchTurn)
    ));
    assert!(e.end("p1", &root, 1, false).unwrap().is_none());
}

#[test]
fn retention_prunes_old_turns() {
    let root = repo("e14");
    let mut e = engine();
    for i in 0..52u64 {
        e.begin("p1", "claude", &root, i * 2).unwrap();
        e.end("p1", &root, i * 2 + 1, false).unwrap();
    }
    let turns = e.turns("p1", &root).unwrap();
    assert_eq!(turns.len(), 50);
    assert_eq!((turns[0].n, turns[49].n), (3, 52));
}

#[test]
fn uncommitted_and_explicit_dir_ignore_the_pane_root() {
    // 审查 I1：pane 记住的工作区不能盖过「当前目录 / --dir」。
    let a = repo("r1a");
    let b = repo("r1b");
    let mut e = engine();
    e.begin("p1", "claude", &a, 1).unwrap();
    write(&a, "only_in_a.txt", "a\n");
    e.end("p1", &a, 2, false).unwrap();
    write(&b, "only_in_b.txt", "b\n");
    assert_eq!(
        paths(&e.diff(Some("p1"), &b, &Base::Uncommitted, true).unwrap()),
        ["only_in_b.txt"]
    );
    assert_eq!(
        paths(
            &e.diff(Some("p1"), &b, &Base::Ref("main".into()), true)
                .unwrap()
        ),
        ["only_in_b.txt"]
    );
    // 回合类：默认用记住的工作区；显式给目录时按目录（那里没有这个 pane 的回合）
    assert_eq!(
        e.diff(Some("p1"), &b, &Base::LatestTurn, true)
            .unwrap()
            .turn,
        1
    );
    assert!(matches!(
        e.diff_in(Some("p1"), &b, &Base::LatestTurn, true),
        Err(TurnsError::NoSuchTurn)
    ));
    assert!(e.turns_in("p1", &b).unwrap().is_empty());
    assert_eq!(e.turns_in("p1", &a).unwrap().len(), 1);
}

#[test]
fn switching_repos_closes_the_old_turn() {
    // 审查 I2：回合开着时 agent 换了仓库，旧的那一轮不能永远开着。
    let a = repo("r2a");
    let b = repo("r2b");
    let mut e = engine();
    e.begin("p1", "claude", &a, 10).unwrap();
    write(&a, "x.txt", "x\n");
    e.begin("p1", "claude", &b, 20).unwrap();
    let in_a = e.turns_in("p1", &a).unwrap();
    assert_eq!(in_a.len(), 1);
    assert!(!in_a[0].open && in_a[0].interrupted, "{in_a:?}");
    assert_eq!(in_a[0].ended_ms, 20);
    // 之后别的 pane 在 A 里的回合不会被标成重叠
    e.begin("p2", "claude", &a, 100).unwrap();
    e.end("p2", &a, 110, false).unwrap();
    assert!(!e.turns_in("p2", &a).unwrap()[0].overlaps);
}

#[test]
fn files_changed_is_recorded_at_end() {
    // 审查 I4：结束时把改动文件数记进回合，列回合时不用逐轮再算。
    let root = repo("r4");
    let mut e = engine();
    e.begin("p1", "claude", &root, 1).unwrap();
    write(&root, "a.txt", "a\n");
    write(&root, "b.txt", "b\n");
    let t = e.end("p1", &root, 2, false).unwrap().unwrap();
    assert_eq!(t.meta.files_changed, Some(2));
    assert_eq!(e.turns("p1", &root).unwrap()[0].files_changed, 2);
    // 结束后记进去的改动数不改变回合的内容
    assert_eq!(
        paths(&e.diff(Some("p1"), &root, &Base::LatestTurn, true).unwrap()),
        ["a.txt", "b.txt"]
    );
}

#[test]
fn relative_or_empty_dir_is_not_a_repo() {
    // 审查 I5：不能按 daemon 自己的当前目录去解析。
    let mut e = engine();
    for dir in ["", "rel/dir", "."] {
        assert!(
            matches!(
                e.diff(None, Path::new(dir), &Base::Uncommitted, true),
                Err(TurnsError::NotARepo)
            ),
            "{dir:?}"
        );
    }
}

// ---- S3b 计划 1 Task 4：审查操作 ----

use berthd::turns::{ReviewOp, ReviewOutcome};

fn review(
    e: &mut Engine,
    root: &Path,
    op: ReviewOp,
    working: bool,
) -> Result<ReviewOutcome, TurnsError> {
    e.review(Some("p1"), root, false, op, working, 1)
}

fn annotate(path: &str, line: u32, text: &str, base: Base) -> ReviewOp {
    ReviewOp::Annotate {
        path: path.into(),
        scope: berthd::review::Scope::Line(line),
        text: text.into(),
        base,
    }
}

#[test]
fn annotate_takes_snippet_from_the_right_side() {
    let root = repo("v1");
    write(&root, "f.txt", "a\nb\nc\n");
    commit_all(&root, "f");
    let mut e = engine();
    e.begin("p1", "claude", &root, 1).unwrap();
    write(&root, "f.txt", "a\nAGENT\nc\n");
    e.end("p1", &root, 2, false).unwrap();
    // 回合之后用户又改了那一行
    write(&root, "f.txt", "a\nUSER\nc\n");
    let out = review(
        &mut e,
        &root,
        annotate("f.txt", 2, "看这里", Base::LatestTurn),
        false,
    )
    .unwrap();
    assert!(out.changed);
    let a = &out.reply.annotations[0];
    assert_eq!((a.snippet.as_str(), a.text.as_str()), ("AGENT", "看这里"));
    assert_eq!(a.base_label, "第 1 轮");
    // 未提交的基准取工作区
    let out = review(
        &mut e,
        &root,
        annotate("f.txt", 2, "这行", Base::Uncommitted),
        false,
    )
    .unwrap();
    assert_eq!(out.reply.annotations[1].snippet, "USER");
    // 列出来还在；换个引擎（daemon 重启）也还在
    assert_eq!(
        review(&mut e, &root, ReviewOp::List, false)
            .unwrap()
            .reply
            .annotations
            .len(),
        2
    );
    let data = e.data_dir().to_path_buf();
    let mut e2 = engine_at(&data);
    assert_eq!(
        e2.review(None, &root, true, ReviewOp::List, false, 1)
            .unwrap()
            .reply
            .annotations
            .len(),
        2
    );
}

/// 一轮：把三行文件的第 2 行改掉。返回这一轮的改动块。
fn one_change(e: &mut Engine, root: &Path) -> term_proto::msg::HunkRef {
    write(root, "g.txt", "one\ntwo\nthree\n");
    commit_all(root, "g");
    e.begin("p1", "claude", root, 1).unwrap();
    write(root, "g.txt", "one\nTWO\nthree\n");
    e.end("p1", root, 2, false).unwrap();
    let d = e.diff(Some("p1"), root, &Base::LatestTurn, false).unwrap();
    let fp = berth_git::parse_file_patch(&d.patch).unwrap();
    let h = &fp.hunks[0];
    term_proto::msg::HunkRef {
        old_start: h.old_start,
        old_lines: h.old_lines,
        new_start: h.new_start,
        new_lines: h.new_lines,
    }
}

fn revert(path: &str, h: term_proto::msg::HunkRef, check: bool) -> ReviewOp {
    ReviewOp::Revert {
        base: Base::LatestTurn,
        path: path.into(),
        hunk: h,
        hunk_index: 0,
        check_only: check,
    }
}

#[test]
fn revert_then_undo() {
    let root = repo("v2");
    let mut e = engine();
    let h = one_change(&mut e, &root);
    let out = review(&mut e, &root, revert("g.txt", h, true), false).unwrap();
    assert!(!out.changed);
    assert_eq!(
        std::fs::read_to_string(root.join("g.txt")).unwrap(),
        "one\nTWO\nthree\n"
    );
    let out = review(&mut e, &root, revert("g.txt", h, false), false).unwrap();
    assert!(out.changed);
    assert_eq!(
        std::fs::read_to_string(root.join("g.txt")).unwrap(),
        "one\ntwo\nthree\n"
    );
    assert_eq!(out.reply.reverts.len(), 1);
    let out = review(&mut e, &root, ReviewOp::Undo, false).unwrap();
    assert!(out.changed);
    assert_eq!(
        std::fs::read_to_string(root.join("g.txt")).unwrap(),
        "one\nTWO\nthree\n"
    );
    // 没有报告过的回滚撤销后整条消失；再撤销没有东西了
    assert!(out.reply.reverts.is_empty());
    assert!(matches!(
        review(&mut e, &root, ReviewOp::Undo, false),
        Err(TurnsError::NotFound(_))
    ));
}

#[test]
fn revert_refused_while_agent_working() {
    let root = repo("v3");
    let mut e = engine();
    let h = one_change(&mut e, &root);
    assert!(matches!(
        review(&mut e, &root, revert("g.txt", h, false), true),
        Err(TurnsError::Conflict(_))
    ));
    assert_eq!(
        std::fs::read_to_string(root.join("g.txt")).unwrap(),
        "one\nTWO\nthree\n"
    );
}

#[test]
fn revert_conflicts_and_odd_kinds() {
    let root = repo("v4");
    let mut e = engine();
    let h = one_change(&mut e, &root);
    // 那几行又被改过
    write(&root, "g.txt", "one\nUSER\nthree\n");
    assert!(matches!(
        review(&mut e, &root, revert("g.txt", h, false), false),
        Err(TurnsError::Conflict(_))
    ));
    assert_eq!(
        std::fs::read_to_string(root.join("g.txt")).unwrap(),
        "one\nUSER\nthree\n"
    );
    // 不存在的块
    let bogus = term_proto::msg::HunkRef {
        old_start: 9,
        old_lines: 1,
        new_start: 9,
        new_lines: 1,
    };
    assert!(review(&mut e, &root, revert("g.txt", bogus, false), false).is_err());
    // 二进制
    e.begin("p1", "claude", &root, 3).unwrap();
    std::fs::write(root.join("b.bin"), [0u8, 1, 2]).unwrap();
    e.end("p1", &root, 4, false).unwrap();
    let any = term_proto::msg::HunkRef {
        old_start: 0,
        old_lines: 0,
        new_start: 0,
        new_lines: 0,
    };
    assert!(matches!(
        review(&mut e, &root, revert("b.bin", any, false), false),
        Err(TurnsError::Conflict(_))
    ));
}

#[test]
fn undo_refused_after_file_changed() {
    let root = repo("v5");
    let mut e = engine();
    let h = one_change(&mut e, &root);
    review(&mut e, &root, revert("g.txt", h, false), false).unwrap();
    write(&root, "g.txt", "one\nlater\nthree\n");
    assert!(matches!(
        review(&mut e, &root, ReviewOp::Undo, false),
        Err(TurnsError::Conflict(_))
    ));
    assert_eq!(
        std::fs::read_to_string(root.join("g.txt")).unwrap(),
        "one\nlater\nthree\n"
    );
}

#[test]
fn compose_and_mark_sent() {
    let root = repo("v6");
    let mut e = engine();
    assert!(
        review(&mut e, &root, ReviewOp::Compose, false)
            .unwrap()
            .batch
            .is_none()
    );
    review(
        &mut e,
        &root,
        annotate("README.md", 1, "改", Base::Uncommitted),
        false,
    )
    .unwrap();
    let batch = review(&mut e, &root, ReviewOp::Compose, false)
        .unwrap()
        .batch
        .unwrap();
    assert!(batch.text.contains("User comment: \"改\""));
    let out = review(
        &mut e,
        &root,
        ReviewOp::MarkSent { batch, at_ms: 77 },
        false,
    )
    .unwrap();
    assert!(out.changed);
    let a = &out.reply.annotations[0];
    assert_eq!(
        (a.state, a.sent_ms),
        (term_proto::msg::AnnotationState::Sent as i32, 77)
    );
}

#[test]
fn undo_is_per_worktree() {
    // 审查 C2：同一仓库的两个 worktree 不能互相撤销对方的回滚。
    let w1 = repo("v7");
    let w2 = tmp("v7b").join("w2");
    git(
        &w1,
        &["worktree", "add", "-q", w2.to_str().unwrap(), "-b", "b2"],
    );
    let mut e = engine();
    let h1 = one_change(&mut e, &w1);
    // w2：另一个 pane、另一个文件
    write(&w2, "README.md", "hello\n");
    e.begin("p2", "claude", &w2, 3).unwrap();
    write(&w2, "README.md", "W2 CONTENT\n");
    e.end("p2", &w2, 4, false).unwrap();
    let d = e.diff(Some("p2"), &w2, &Base::LatestTurn, false).unwrap();
    let fp = berth_git::parse_file_patch(&d.patch).unwrap();
    let h2 = term_proto::msg::HunkRef {
        old_start: fp.hunks[0].old_start,
        old_lines: fp.hunks[0].old_lines,
        new_start: fp.hunks[0].new_start,
        new_lines: fp.hunks[0].new_lines,
    };
    review(&mut e, &w1, revert("g.txt", h1, false), false).unwrap();
    e.review(
        Some("p2"),
        &w2,
        false,
        revert("README.md", h2, false),
        false,
        1,
    )
    .unwrap();
    review(&mut e, &w1, ReviewOp::Undo, false).unwrap();
    assert_eq!(
        std::fs::read_to_string(w1.join("g.txt")).unwrap(),
        "one\nTWO\nthree\n"
    );
    assert_eq!(
        std::fs::read_to_string(w2.join("README.md")).unwrap(),
        "hello\n"
    );
}

#[test]
fn revert_refused_for_files_the_snapshot_cannot_hold() {
    // 审查 C3：文件长过上限之后回滚再撤销会把它删掉——这种文件直接拒绝回滚。
    let root = repo("v8");
    let mut e = engine();
    let h = one_change(&mut e, &root);
    let big = format!("one\nTWO\nthree\n{}", "x".repeat(1024 * 1024 + 10));
    write(&root, "g.txt", &big);
    let r = review(&mut e, &root, revert("g.txt", h, false), false);
    assert!(matches!(r, Err(TurnsError::Conflict(_))), "{r:?}");
    assert_eq!(std::fs::read_to_string(root.join("g.txt")).unwrap(), big);
}

#[test]
fn paths_outside_the_worktree_are_refused() {
    // 审查 I1。
    let root = repo("v9");
    let outside = tmp("v9-out");
    write(&outside, "secret.txt", "OUTSIDE\n");
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("link.txt")).unwrap();
    let mut e = engine();
    let bad = vec![
        outside.join("secret.txt").display().to_string(),
        "../v9-out/secret.txt".to_string(),
        "".to_string(),
    ];
    for path in bad {
        let r = review(
            &mut e,
            &root,
            annotate(&path, 1, "x", Base::Uncommitted),
            false,
        );
        assert!(r.is_err(), "{path:?} accepted");
    }
    #[cfg(unix)]
    {
        let out = review(
            &mut e,
            &root,
            annotate("link.txt", 1, "x", Base::Uncommitted),
            false,
        );
        if let Ok(o) = out {
            assert!(
                !o.reply
                    .annotations
                    .iter()
                    .any(|a| a.snippet.contains("OUTSIDE"))
            );
        }
    }
}

#[test]
fn review_list_carries_default_branch() {
    let root = repo("v10");
    git(&root, &["branch", "-M", "main"]);
    let mut e = engine();
    let r = review(&mut e, &root, ReviewOp::List, false).unwrap();
    assert_eq!(r.reply.default_branch, "main");
    let r = review(
        &mut e,
        &root,
        annotate("README.md", 1, "x", Base::Uncommitted),
        false,
    )
    .unwrap();
    assert_eq!(r.reply.default_branch, "", "only List fills it");
}
