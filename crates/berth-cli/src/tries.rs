//! `berth try start | ls | check | adopt`（ADE F3）：一题多做。

use berth_client::paths::Paths;
use berth_client::tries;
use berth_i18n::tr;

use crate::cli::TryCmd;
use crate::commands::{Fail, connect};

fn from() -> String {
    std::env::var("BERTH_PANE_ID").unwrap_or_default()
}

/// `--agent` 的一个：JSON 数组，或者用空格分开的一行。
fn parse_agent(s: &str) -> Result<Vec<String>, Fail> {
    let argv = match s.trim_start().starts_with('[') {
        true => serde_json::from_str::<Vec<String>>(s)
            .map_err(|e| Fail::usage(tr!("--agent 的 JSON 写错了：{e}", e = e)))?,
        false => s.split_whitespace().map(str::to_string).collect(),
    };
    match argv.first().is_some_and(|p| !p.is_empty()) {
        true => Ok(argv),
        false => Err(Fail::usage(tr!("--agent 是空的"))),
    }
}

fn state_word(s: term_proto::msg::DispatchState) -> &'static str {
    use term_proto::msg::DispatchState as D;
    match s {
        D::Queued => tr!("等着"),
        D::Sent => tr!("在做"),
        D::Done => tr!("交了"),
        D::Ended => tr!("做完一轮"),
        D::Failed => tr!("没送进去"),
        _ => tr!("没派"),
    }
}

pub fn run(paths: &Paths, cmd: TryCmd) -> Result<(), Fail> {
    match cmd {
        TryCmd::Start {
            name,
            text,
            agents,
            repo,
        } => {
            let dir = crate::worktree::repo_dir(repo)?;
            let agents = match agents.is_empty() {
                true => berth_client::config::default_path()
                    .and_then(|p| berth_client::config::load(&p).0)
                    .map(|c| c.try_agents)
                    .unwrap_or_default(),
                false => agents
                    .iter()
                    .map(|a| parse_agent(a))
                    .collect::<Result<_, _>>()?,
            };
            let made = tries::start(&mut connect(paths)?, &dir, &name, &text, agents, &from())
                .map_err(Fail::new)?;
            for (who, path, pane) in made {
                println!("{who}\t{path}\t{pane}");
            }
        }
        TryCmd::Ls { name, repo } => {
            let dir = crate::worktree::repo_dir(repo)?;
            let all =
                tries::status(&mut connect(paths)?, &dir, &name, &from()).map_err(Fail::new)?;
            if all.is_empty() {
                return Err(Fail::new(tr!("没有叫 {name} 的一组", name = name)));
            }
            for s in all {
                let diff = match s.diff {
                    Some((files, ins, del)) => {
                        format!("{}\t+{ins} -{del}", tr!("{n} 个文件", n = files))
                    }
                    None => "?\t?".into(),
                };
                println!("{}\t{}\t{diff}\t{}", s.agent, state_word(s.state), s.branch);
            }
        }
        TryCmd::Check {
            name,
            repo,
            timeout,
            argv,
        } => {
            let dir = crate::worktree::repo_dir(repo)?;
            let wait = std::time::Duration::from_secs(timeout);
            let all = tries::check(&mut connect(paths)?, &dir, &name, argv, wait, &from())
                .map_err(Fail::new)?;
            for (who, code) in all {
                let word = match code {
                    Some(0) => "ok".to_string(),
                    Some(n) => tr!("失败（{n}）", n = n),
                    None => tr!("没跑完").into(),
                };
                println!("{who}\t{word}");
            }
        }
        TryCmd::Adopt {
            name,
            agent,
            force,
            repo,
        } => {
            // daemon 不让 pane 里的程序删别的 worktree：先说清楚，别删到一半。
            if !from().is_empty() {
                return Err(Fail::new(tr!(
                    "在 Berth 的 pane 外面运行它（pane 里的程序不能删别的 worktree）"
                )));
            }
            let dir = crate::worktree::repo_dir(repo)?;
            let branch = tries::adopt(&mut connect(paths)?, &dir, &name, &agent, force, &from())
                .map_err(Fail::new)?;
            println!("{branch}");
            println!(
                "{}",
                tr!("合并到你的分支：git merge {branch}", branch = branch)
            );
        }
    }
    Ok(())
}
