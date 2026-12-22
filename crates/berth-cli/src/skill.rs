//! `berth skill install`：给 agent 放一份教它用 `berth` 的 SKILL.md（S2 规格目标 4；docs/15 第 4 节）。
//! 用户主动执行这个命令，视为同意写 `~/.claude/skills`（Codex 已配置时还有 `~/.codex/skills`）。

use berth_i18n::tr;
use std::path::PathBuf;

use crate::commands::Fail;

const SKILL: &str = "---
name: berth
description: Use when running inside a Berth terminal pane (BERTH_PANE_ID is set) and you need to start, watch or talk to other terminal panes or agents.
---

# Using Berth from an agent

You are running in a pane of Berth, a terminal workspace for agents. The `berth` command
talks to the Berth daemon on this machine.

- `berth pane ls` / `berth ls --json`: list panes with their command, size and agent status.
- `berth pane new -- <command>`: start a command in a new pane; prints the pane id.
- `berth pane send <id> --text '<text>' --enter`: type into another pane.
- `berth pane capture <id>`: read the current screen of a pane.
- `berth pane close <id>`: stop a pane.
- `berth inbox read <id>`: mark a pane's latest turn as seen.
- `berth diff`: what changed in the working tree during your latest turn (`--uncommitted`, `--base <ref>`, `--stat`, `--json`).
- `berth review annotate --file F --line N --text T`: leave a note for the human reviewer (it is not sent anywhere automatically).
- `berth worktree set . --status in-review --comment 'what is left'`: tell the human where this worktree's task stands (`todo`, `in-progress`, `in-review`, `completed`). You can only set the worktree you are running in.

Your own pane id is in `$BERTH_PANE_ID`. Prefer `--json` output when you parse results.
";

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// 安装到 `agent`（None：claude，以及已配置的 codex）。返回写入的文件。
pub fn install(agent: Option<&str>) -> Result<Vec<PathBuf>, Fail> {
    let home = home().ok_or_else(|| Fail::new(tr!("找不到用户主目录（HOME）")))?;
    let mut dirs = Vec::new();
    match agent {
        Some("claude") => dirs.push(home.join(".claude")),
        Some("codex") => dirs.push(home.join(".codex")),
        Some(other) => {
            return Err(Fail::usage(tr!(
                "不认识的 agent：{other}（claude 或 codex）",
                other = other
            )));
        }
        None => {
            dirs.push(home.join(".claude"));
            // Codex 没有配置目录时不替用户建（不当它装了 Codex）。
            if home.join(".codex").is_dir() {
                dirs.push(home.join(".codex"));
            }
        }
    }
    let mut written = Vec::new();
    for base in dirs {
        let dir = base.join("skills").join("berth");
        std::fs::create_dir_all(&dir).map_err(|e| Fail::new(format!("{}: {e}", dir.display())))?;
        let file = dir.join("SKILL.md");
        std::fs::write(&file, SKILL).map_err(|e| Fail::new(format!("{}: {e}", file.display())))?;
        written.push(file);
    }
    Ok(written)
}
