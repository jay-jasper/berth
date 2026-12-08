//! `berth skill install`（S2a 计划 2 Task 4）。
use std::process::Command;

fn home(name: &str) -> std::path::PathBuf {
    let h = std::env::temp_dir().join(format!("bsk{}{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&h);
    std::fs::create_dir_all(&h).unwrap();
    h
}

fn install(h: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_berth"))
        .args(["skill", "install"])
        .args(args)
        .env("HOME", h)
        .env("USERPROFILE", h)
        .output()
        .unwrap()
}

#[test]
fn skill_install_writes_claude_skill() {
    let h = home("c");
    let o = install(&h, &["--agent", "claude"]);
    assert!(o.status.success(), "{o:?}");
    let file = h
        .join(".claude")
        .join("skills")
        .join("berth")
        .join("SKILL.md");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("berth pane send"), "{text}");
    assert!(text.starts_with("---\nname: berth\n"), "{text}");
    assert!(install(&h, &["--agent", "claude"]).status.success());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    assert!(!h.join(".codex").exists(), "codex dir is not created");
}

#[test]
fn codex_skill_only_when_codex_is_set_up() {
    let h = home("x");
    std::fs::create_dir_all(h.join(".codex")).unwrap();
    assert!(install(&h, &[]).status.success());
    assert!(h.join(".codex/skills/berth/SKILL.md").is_file());
    assert!(h.join(".claude/skills/berth/SKILL.md").is_file());
}
