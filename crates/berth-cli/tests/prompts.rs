//! `berth prompt`（ADE F1）：全局与仓库的提示词，同名仓库的优先；送出时没填的 `{{…}}` 拒绝，`--set` 填上。
#![cfg(unix)]

mod common;

use common::*;

#[test]
fn prompts_are_listed_shown_and_filled() {
    let d = start_daemon("prompts");
    let p = d.paths.clone();
    // 全局：BERTH_CONFIG（测试里在数据目录下）旁边的 prompts/。
    let global = p.data_dir.join("prompts");
    std::fs::create_dir_all(&global).unwrap();
    std::fs::write(
        global.join("review.md"),
        "---\ndescription: Review a change\n---\nReview {{what}} carefully.\n",
    )
    .unwrap();
    std::fs::write(global.join("hello.md"), "Say hello.\n").unwrap();
    let out = ok(berth(&p, &["prompt", "ls"]));
    assert!(
        out.contains("review") && out.contains("Review a change") && out.contains("hello"),
        "{out}"
    );
    assert_eq!(
        ok(berth(&p, &["prompt", "show", "hello"])).trim(),
        "Say hello."
    );
    // 没填的参数：不送，说出是哪个。
    let o = berth(&p, &["prompt", "show", "review", "--set", "what=the diff"]);
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        "Review the diff carefully."
    );
    let pane = ok(berth(&p, &["pane", "new", "--", "sleep", "30"]))
        .trim()
        .to_string();
    let o = berth(&p, &["prompt", "send", "review", "--pane", &pane]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("what"), "{o:?}");
    assert!(!berth(&p, &["prompt", "show", "missing"]).status.success());
    // 仓库里同名的盖掉全局的（按 pane 的目录找仓库）。
    let repo = p.data_dir.parent().unwrap().join("repo");
    std::fs::create_dir_all(repo.join(".berth/prompts")).unwrap();
    assert!(
        std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status()
            .unwrap()
            .success()
    );
    std::fs::write(repo.join(".berth/prompts/hello.md"), "Repo hello.\n").unwrap();
    let inside = ok(berth(
        &p,
        &[
            "pane",
            "new",
            "--cwd",
            repo.to_str().unwrap(),
            "--",
            "sleep",
            "30",
        ],
    ))
    .trim()
    .to_string();
    assert_eq!(
        ok(berth(&p, &["prompt", "show", "hello", "--pane", &inside])).trim(),
        "Repo hello."
    );
}
