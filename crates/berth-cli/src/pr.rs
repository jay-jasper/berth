//! `berth pr fix <pane>`：这个 pane 所在分支最近一次失败的 CI，取失败的日志（`gh run view --log-failed`），
//! 截短后交给 pane 里的 agent 去修（N20 的 CI 那一半）。用本机的 `gh`，不经过 daemon 取日志。

use std::path::Path;
use std::process::Command;

use berth_client::paths::Paths;
use berth_i18n::tr;
use term_proto::msg::{PromptRequest, request, response};

use crate::commands::{Fail, connect, exit};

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

fn gh(dir: &Path, args: &[&str]) -> Result<String, Fail> {
    let out = Command::new("gh")
        .args(args)
        .current_dir(dir)
        .output()
        .map_err(|e| Fail::new(tr!("运行 gh 失败（装了 GitHub CLI 吗？）：{e}", e = e)))?;
    if !out.status.success() {
        return Err(Fail::new(
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn fix(paths: &Paths, pane: &str, wait: bool) -> Result<(), Fail> {
    let mut c = connect(paths)?;
    let dir = c
        .snapshot()
        .panes
        .iter()
        .find(|p| p.id == pane || p.id.starts_with(pane))
        .map(|p| p.cwd.clone())
        .ok_or_else(|| Fail {
            code: exit::NOT_FOUND,
            msg: tr!("找不到 pane {p}", p = pane).into(),
        })?;
    let dir = Path::new(&dir);
    let branch = Command::new("git")
        .args(["branch", "--show-current"])
        .current_dir(dir)
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|b| !b.is_empty())
        .ok_or_else(|| Fail::new(tr!("这个 pane 不在 git 分支上")))?;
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
    let runs: serde_json::Value =
        serde_json::from_str(&list).map_err(|e| Fail::new(e.to_string()))?;
    let Some(run) = runs.as_array().and_then(|a| a.first()) else {
        println!("{}", tr!("分支 {b} 最近没有失败的 CI", b = branch));
        return Ok(());
    };
    let id = run["databaseId"].as_u64().unwrap_or_default().to_string();
    let title = format!(
        "{} {}",
        run["displayTitle"].as_str().unwrap_or(""),
        run["url"].as_str().unwrap_or("")
    );
    let log = gh(dir, &["run", "view", &id, "--log-failed"])?;
    let text = failure_prompt(title.trim(), &log);
    let req = request::Req::Prompt(PromptRequest {
        pane: pane.to_string(),
        text,
        no_submit: false,
        wait,
        timeout_ms: 0,
    });
    let limit = std::time::Duration::from_secs(if wait { 610 } else { 10 });
    match c.request(req, limit)? {
        response::Resp::Prompt(r) if wait => print!("{}", r.tail),
        response::Resp::Prompt(_) => println!("{}", tr!("已把失败日志交给 agent")),
        response::Resp::Error(e) => return Err(Fail::new(e.message)),
        _ => return Err(Fail::new(tr!("意外的响应"))),
    }
    Ok(())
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
