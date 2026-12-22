//! S3a 计划 1 Task 4：回合记录、失效检查与保留。
mod common;

use berth_git::{GitError, Reason, Turn, TurnMeta, overlapping};
use common::*;

fn meta(pane: &str, n: u64, root: &std::path::Path, started: u64, ended: Option<u64>) -> TurnMeta {
    TurnMeta {
        pane: pane.into(),
        n,
        agent: "claude".into(),
        root: root.display().to_string(),
        started_ms: started,
        ended_ms: ended,
        low_precision: false,
        interrupted: false,
        files_changed: None,
    }
}

fn paths(s: &berth_git::Shadow, t: &Turn) -> Vec<String> {
    s.diff(&t.base, t.head.as_ref().unwrap(), &[], true)
        .unwrap()
        .files
        .into_iter()
        .map(|f| f.path)
        .collect()
}

#[test]
fn begin_and_end_record_a_turn() {
    let root = repo("t1");
    let s = shadow(&root);
    let before = fingerprint(&root.join(".git"));
    let open = s.begin_turn(&meta("p1", 1, &root, 100, None)).unwrap();
    assert!(open.head.is_none());
    write(&root, "agent.txt", "a\n");
    let mut m = meta("p1", 1, &root, 100, Some(200));
    m.low_precision = true;
    let done = s.end_turn(&m).unwrap();
    assert_eq!(done.base, open.base);
    let all = s.turns(Some("p1")).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].meta, m);
    assert_eq!(paths(&s, &all[0]), ["agent.txt"]);
    assert_eq!(fingerprint(&root.join(".git")), before);
}

#[test]
fn changes_between_turns_are_not_in_the_next_turn() {
    let root = repo("t2");
    let s = shadow(&root);
    s.begin_turn(&meta("p1", 1, &root, 1, None)).unwrap();
    s.end_turn(&meta("p1", 1, &root, 1, Some(2))).unwrap();
    write(&root, "user.txt", "mine\n");
    s.begin_turn(&meta("p1", 2, &root, 3, None)).unwrap();
    write(&root, "agent.txt", "its\n");
    let t2 = s.end_turn(&meta("p1", 2, &root, 3, Some(4))).unwrap();
    assert_eq!(paths(&s, &t2), ["agent.txt"]);
}

#[test]
fn begin_turn_at_reuses_a_commit() {
    let root = repo("t3");
    let s = shadow(&root);
    s.begin_turn(&meta("p1", 1, &root, 1, None)).unwrap();
    let t1 = s.end_turn(&meta("p1", 1, &root, 1, Some(2))).unwrap();
    write(&root, "between.txt", "b\n");
    let t2 = s
        .begin_turn_at(&meta("p1", 2, &root, 3, None), t1.head.as_ref().unwrap())
        .unwrap();
    // 元数据在 commit message 里，所以是同一个 tree 的新 commit。
    assert!(
        s.diff(t1.head.as_ref().unwrap(), &t2.base, &[], true)
            .unwrap()
            .files
            .is_empty()
    );
    write(&root, "during.txt", "d\n");
    let t2 = s.end_turn(&meta("p1", 2, &root, 3, Some(4))).unwrap();
    assert_eq!(paths(&s, &t2), ["between.txt", "during.txt"]);
    // 用同一张快照收尾上一轮并开始下一轮
    let t3 = s
        .begin_turn_at(&meta("p1", 3, &root, 5, None), t2.head.as_ref().unwrap())
        .unwrap();
    let closed = s
        .end_turn_at(&meta("p1", 3, &root, 5, Some(6)), &t3.base)
        .unwrap();
    assert!(paths(&s, &closed).is_empty());
}

#[test]
fn open_turn_has_no_head_and_turns_survive_reopen() {
    let root = repo("t4");
    let g = isolated();
    let wt = berth_git::locate(&g, &root).unwrap();
    let data = tmp("t4-data");
    let s = berth_git::Shadow::open(&g, &data, &wt).unwrap();
    s.begin_turn(&meta("p1", 1, &root, 1, None)).unwrap();
    s.end_turn(&meta("p1", 1, &root, 1, Some(2))).unwrap();
    s.begin_turn(&meta("p1", 2, &root, 3, None)).unwrap();
    let again = berth_git::Shadow::open(&g, &data, &wt).unwrap();
    let all = again.turns(None).unwrap();
    assert_eq!(all.len(), 2);
    assert!(all[0].head.is_some());
    assert!(all[1].head.is_none());
    assert_eq!(all[1].meta.n, 2);
}

#[test]
fn prune_keeps_the_newest() {
    let root = repo("t5");
    let s = shadow(&root);
    for n in 1..=5 {
        s.begin_turn(&meta("p1", n, &root, n, None)).unwrap();
        s.end_turn(&meta("p1", n, &root, n, Some(n))).unwrap();
    }
    s.begin_turn(&meta("p2", 1, &root, 9, None)).unwrap();
    assert_eq!(s.prune("p1", 3).unwrap(), 2);
    let left: Vec<u64> = s
        .turns(Some("p1"))
        .unwrap()
        .iter()
        .map(|t| t.meta.n)
        .collect();
    assert_eq!(left, [3, 4, 5]);
    assert_eq!(s.turns(Some("p2")).unwrap().len(), 1);
    assert_eq!(s.prune("p1", 3).unwrap(), 0);
    s.drop_pane("p2").unwrap();
    assert!(s.turns(Some("p2")).unwrap().is_empty());
}

#[test]
fn turn_numbers_sort_numerically() {
    let root = repo("t5b");
    let s = shadow(&root);
    for n in [2, 10, 9] {
        s.begin_turn(&meta("p1", n, &root, n, None)).unwrap();
    }
    let order: Vec<u64> = s
        .turns(Some("p1"))
        .unwrap()
        .iter()
        .map(|t| t.meta.n)
        .collect();
    assert_eq!(order, [2, 9, 10]);
}

#[test]
fn uncaptured_union_is_reported() {
    let root = repo("t6");
    write(&root, ".env", "S=1\n");
    let s = shadow(&root);
    s.begin_turn(&meta("p1", 1, &root, 1, None)).unwrap();
    std::fs::write(root.join("big.bin"), vec![b'x'; 1024 * 1024 + 1]).unwrap();
    let t = s.end_turn(&meta("p1", 1, &root, 1, Some(2))).unwrap();
    let got: Vec<_> = t
        .uncaptured
        .iter()
        .map(|u| (u.path.as_str(), u.reason))
        .collect();
    assert_eq!(
        got,
        [(".env", Reason::Secret), ("big.bin", Reason::TooLarge)]
    );
    let listed = &s.turns(Some("p1")).unwrap()[0];
    assert_eq!(listed.uncaptured, t.uncaptured);
}

#[test]
fn overlap_is_detected() {
    let root = std::path::PathBuf::from("/r1");
    let other = std::path::PathBuf::from("/r2");
    let turn = |pane: &str, root: &std::path::Path, a: u64, b: Option<u64>| Turn {
        meta: meta(pane, 1, root, a, b),
        base: String::new(),
        head: None,
        uncaptured: vec![],
    };
    let t = turn("p1", &root, 10, Some(20));
    assert!(overlapping(&[turn("p2", &root, 15, Some(30))], &t));
    assert!(
        overlapping(&[turn("p2", &root, 5, None)], &t),
        "open turn runs to infinity"
    );
    assert!(!overlapping(&[turn("p2", &root, 21, Some(30))], &t));
    assert!(!overlapping(&[turn("p2", &other, 15, Some(30))], &t));
    assert!(
        !overlapping(&[turn("p1", &root, 15, Some(30))], &t),
        "same pane"
    );
}

#[test]
fn bad_pane_ids_are_rejected() {
    let root = repo("t8");
    let s = shadow(&root);
    for bad in ["a/../b", "x y", "", "-rf", "refs/heads/main"] {
        assert!(
            matches!(
                s.begin_turn(&meta(bad, 1, &root, 1, None)),
                Err(GitError::Failed { .. })
            ),
            "{bad:?}"
        );
    }
}

#[test]
fn missing_objects_are_reported_stale() {
    let root = repo("t9");
    let s = shadow(&root);
    let t = s.begin_turn(&meta("p1", 1, &root, 1, None)).unwrap();
    assert!(s.is_complete(&t.base).unwrap());
    // 用户的对象库没了（改写历史后 gc、仓库被删）：README 的 blob 只在那里。
    std::fs::write(s.dir().join("objects/info/alternates"), "").unwrap();
    assert!(!s.is_complete(&t.base).unwrap());
}

#[test]
fn gc_keeps_referenced_snapshots() {
    let root = repo("t10");
    let s = shadow(&root);
    for n in 1..=3 {
        s.begin_turn(&meta("p1", n, &root, n, None)).unwrap();
        write(&root, &format!("f{n}.txt"), "x\n");
        s.end_turn(&meta("p1", n, &root, n, Some(n))).unwrap();
    }
    s.prune("p1", 1).unwrap();
    s.gc().unwrap();
    let left = s.turns(Some("p1")).unwrap();
    assert_eq!(left.len(), 1);
    assert!(s.is_complete(&left[0].base).unwrap());
    assert_eq!(paths(&s, &left[0]), ["f3.txt"]);
}

#[test]
fn gc_does_not_break_other_worktrees() {
    // 审查 C1：gc 只保护当前工作区的 index；别的 worktree 的专用 index 引用的对象不能被删。
    let root = repo("t11");
    let other = tmp("t11-other").join("w2");
    git(
        &root,
        &["worktree", "add", "-q", other.to_str().unwrap(), "-b", "b2"],
    );
    let g = isolated();
    let data = tmp("t11-data");
    let a = berth_git::Shadow::open(&g, &data, &berth_git::locate(&g, &root).unwrap()).unwrap();
    let b = berth_git::Shadow::open(&g, &data, &berth_git::locate(&g, &other).unwrap()).unwrap();
    write(&other, "new.txt", "only in b's index\n");
    b.begin_turn(&meta("pb", 1, &other, 1, None)).unwrap();
    b.drop_pane("pb").unwrap();
    a.gc().unwrap();
    // b 没改任何文件：它的下一张快照必须还能拍。
    let snap = b.snapshot("m").unwrap();
    assert!(
        b.tree_files(&snap.tree)
            .unwrap()
            .contains(&"new.txt".to_string())
    );
}

#[test]
fn gc_and_snapshots_can_run_concurrently() {
    let root = repo("t12");
    let s = shadow(&root);
    let (s1, root1) = (s.clone(), root.clone());
    let snapper = std::thread::spawn(move || {
        for i in 0..12 {
            write(&root1, &format!("c{i}.txt"), "x\n");
            let m = meta("p1", i + 1, &root1, i, None);
            s1.begin_turn(&m).unwrap();
            s1.end_turn(&m).unwrap();
        }
    });
    for _ in 0..12 {
        s.gc().unwrap();
    }
    snapper.join().unwrap();
    for t in s.turns(Some("p1")).unwrap() {
        assert!(s.is_complete(&t.base).unwrap());
        assert!(s.is_complete(t.head.as_ref().unwrap()).unwrap());
    }
}

#[test]
fn many_uncaptured_paths_fit_in_the_message() {
    // 审查 I4：commit message 不走命令行参数。
    let root = repo("t13");
    for i in 0..600 {
        write(
            &root,
            &format!("certs/a-rather-long-certificate-file-name-{i:04}.pem"),
            "x\n",
        );
    }
    let s = shadow(&root);
    let t = s.begin_turn(&meta("p1", 1, &root, 1, None)).unwrap();
    assert_eq!(t.uncaptured.len(), 600);
    assert_eq!(s.turns(Some("p1")).unwrap()[0].uncaptured.len(), 600);
}

/// 按轮标注：哪一行是哪一轮改的；两轮之间用户改的算回合之外；还开着的这一轮算到现在。
#[test]
fn every_line_knows_its_turn() {
    use berth_git::Origin::{Outside, Turn as T, Unknown};
    let root = repo("bl1");
    let s = shadow(&root);
    write(&root, "f.txt", "a\nb\nc\nd\n");
    s.begin_turn(&meta("p1", 1, &root, 1, None)).unwrap();
    write(&root, "f.txt", "a\nB\nc\nd\n");
    s.end_turn(&meta("p1", 1, &root, 1, Some(2))).unwrap();
    // 用户自己在两轮之间改的。
    write(&root, "f.txt", "a\nB\nc\nD\n");
    s.begin_turn(&meta("p1", 2, &root, 3, None)).unwrap();
    write(&root, "f.txt", "new\na\nB\nD\n");
    s.end_turn(&meta("p1", 2, &root, 3, Some(4))).unwrap();
    let got = s.blame("p1", "f.txt", None, None).unwrap();
    assert_eq!(got, [T(2), Outside, T(1), Outside]);
    // 看第 1 轮结束时的样子。
    assert_eq!(
        s.blame("p1", "f.txt", Some(1), None).unwrap(),
        [Outside, T(1), Outside, Outside]
    );
    // 开着的一轮：现在的改动算它的。
    s.begin_turn(&meta("p1", 3, &root, 5, None)).unwrap();
    write(&root, "f.txt", "new\na\nB\nD\nlast\n");
    let got = s.blame("p1", "f.txt", None, None).unwrap();
    assert_eq!(got, [T(2), Outside, T(1), Outside, T(3)]);
    // 别的 pane 的轮次不算；早的轮次清掉了：最早那一版的行不知道来历。
    assert!(s.blame("p2", "f.txt", None, None).unwrap().is_empty());
    s.end_turn(&meta("p1", 3, &root, 5, Some(6))).unwrap();
    s.prune("p1", 1).unwrap();
    let got = s.blame("p1", "f.txt", None, None).unwrap();
    assert_eq!(got, [Unknown, Unknown, Unknown, Unknown, T(3)]);
    // 删掉的行；两轮之间用户新建的文件。
    write(&root, "g.txt", "x\n");
    s.begin_turn(&meta("p1", 4, &root, 7, None)).unwrap();
    write(&root, "f.txt", "new\nlast\n");
    s.end_turn(&meta("p1", 4, &root, 7, Some(8))).unwrap();
    assert_eq!(s.blame("p1", "f.txt", None, None).unwrap(), [Unknown, T(3)]);
    assert_eq!(s.blame("p1", "g.txt", None, None).unwrap(), [Outside]);
    // 文件名里的 `[` `*` 按字面认；用户的 git 配置不改变分块；目录不是文件。
    write(&root, "app/[id]/p", "1\n2\n3\n4\n5\n6\n");
    write(&root, "app/i/p", "x\n");
    s.begin_turn(&meta("p1", 5, &root, 9, None)).unwrap();
    write(&root, "app/[id]/p", "1\nB\n3\n4\nE\n6\n");
    write(&root, "app/i/p", "1\n2\n3\n4\n5\n6\n7\n8\nI\n");
    s.end_turn(&meta("p1", 5, &root, 9, Some(10))).unwrap();
    let got = s.blame("p1", "app/[id]/p", None, None).unwrap();
    assert_eq!(got, [Outside, T(5), Outside, Outside, T(5), Outside]);
    assert!(s.blame("p1", "app", None, None).is_err());
    // 路径里有空格、这个文件在早先的版本里还没有。
    s.begin_turn(&meta("p1", 6, &root, 11, None)).unwrap();
    write(&root, "a b.txt", "x\ny\n");
    let t6 = s.end_turn(&meta("p1", 6, &root, 11, Some(12))).unwrap();
    assert_eq!(s.blame("p1", "a b.txt", None, None).unwrap(), [T(6), T(6)]);
    // 别人给的版本：只认影子仓库里真的 commit。
    let head = t6.head.unwrap();
    assert_eq!(
        s.blame("p1", "a b.txt", None, Some(&head)).unwrap(),
        [T(6), T(6)]
    );
    for bad in ["--output=/tmp/x", "HEAD", &"0".repeat(40)] {
        assert!(s.blame("p1", "a b.txt", None, Some(bad)).is_err(), "{bad}");
    }
}
