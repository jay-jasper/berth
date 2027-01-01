//! CI 没过时交给 agent 的那段话（`berth pr fix`、窗口侧栏的菜单共用）：`dir` 所在分支最近一次失败的 CI，
//! 取失败日志（`gh run view --log-failed`）的末尾。用本机的 `gh`。

use std::path::Path;
use std::process::Command;

use berth_i18n::tr;

/// 交给 agent 的日志最多多少行、多少字节（取末尾：错误一般在最后）。
const MAX_LINES: usize = 200;
const MAX_BYTES: usize = 12 * 1024;

/// 交给 agent 的那段话：哪次 CI、失败日志的末尾。
pub fn failure_prompt(run: &str, log: &str) -> String {
    let lines: Vec<&str> = log.lines().collect();
    let mut tail = lines[lines.len().saturating_sub(MAX_LINES)..].join("\n");
    if tail.len() > MAX_BYTES {
        let mut cut = tail.len() - MAX_BYTES;
        while !tail.is_char_boundary(cut) {
            cut += 1;
        }
        tail = tail[cut..].to_string();
    }
    format!(
        "{}\n\n```\n{}\n```",
        tr!(
            "CI 没过（{run}）。下面是失败日志的末尾，请找出原因并修好：",
            run = run
        ),
        tail.trim_end()
    )
}

fn gh(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("gh")
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|e| tr!("运行 gh 失败（装了 GitHub CLI 吗？）：{e}", e = e).to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `dir` 所在分支最近一次失败的 CI 要交给 agent 的那段话；没有失败的是 `Ok(None)`。
pub fn latest_failure(dir: &Path) -> Result<Option<String>, String> {
    let branch = Command::new("git")
        .args(["branch", "--show-current"])
        .current_dir(dir)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|b| !b.is_empty())
        .ok_or_else(|| tr!("这个 pane 不在 git 分支上").to_string())?;
    let list = gh(
        dir,
        &[
            "run",
            "list",
            "--branch",
            &branch,
            "--status",
            "failure",
            "--limit",
            "1",
            "--json",
            "databaseId,displayTitle,url",
        ],
    )?;
    let runs: serde_json::Value = serde_json::from_str(&list).map_err(|e| e.to_string())?;
    let Some(run) = runs.as_array().and_then(|a| a.first()) else {
        return Ok(None);
    };
    let id = run["databaseId"].as_u64().unwrap_or_default().to_string();
    let title = format!(
        "{} {}",
        run["displayTitle"].as_str().unwrap_or(""),
        run["url"].as_str().unwrap_or("")
    );
    let log = gh(dir, &["run", "view", &id, "--log-failed"])?;
    Ok(Some(failure_prompt(title.trim(), &log)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_keeps_the_tail() {
        let log: String = (0..500).map(|i| format!("line {i}\n")).collect();
        let p = failure_prompt("ci #12", &log);
        assert!(p.contains("ci #12"));
        assert!(
            p.contains("line 499") && !p.contains("line 299\n"),
            "last 200 lines only"
        );
        let huge = "x".repeat(50_000);
        assert!(failure_prompt("r", &huge).len() < MAX_BYTES + 500);
    }
}
