//! `berth issue ls | start`（ADE F2）：从 GitHub issue 开工。

use berth_client::paths::Paths;
use berth_i18n::tr;

use crate::cli::IssueCmd;
use crate::commands::{Fail, connect};

pub fn run(paths: &Paths, cmd: IssueCmd) -> Result<(), Fail> {
    match cmd {
        IssueCmd::Ls { repo } => {
            let dir = crate::worktree::repo_dir(repo)?;
            let issues =
                berth_client::issue::list(&mut connect(paths)?, &dir).map_err(Fail::new)?;
            if issues.is_empty() {
                println!("{}", tr!("没有开着的 issue"));
            }
            for i in issues {
                let labels = match i.labels.is_empty() {
                    true => String::new(),
                    false => format!("  [{}]", i.labels.join(", ")),
                };
                println!("#{}\t{}{labels}", i.number, i.title);
            }
        }
        IssueCmd::Start { number, repo, argv } => {
            let dir = crate::worktree::repo_dir(repo)?;
            // 不写命令就用配置的 [issue] agent（缺省 claude）。
            let argv = match argv.is_empty() {
                true => {
                    let path = berth_client::config::default_path();
                    path.and_then(|p| berth_client::config::load(&p).0)
                        .map(|c| c.issue_agent)
                        .unwrap_or_else(|| vec!["claude".to_string()])
                }
                false => argv,
            };
            let from = std::env::var("BERTH_PANE_ID").unwrap_or_default();
            let (path, pane) =
                berth_client::issue::start(&mut connect(paths)?, &dir, number, argv, &from)
                    .map_err(Fail::new)?;
            println!("{path}\n{pane}");
        }
    }
    Ok(())
}
