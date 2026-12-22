//! `berth`：Berth 的命令行（S1）。

mod agent;
mod attach;
mod browser;
mod chat;
mod cli;
mod commands;
mod cp;
mod diff;
mod feed;
mod hook;
mod inbox;
mod layout;
mod open;
mod remote;
mod review;
mod run;
mod shim;
mod skill;
mod task;
mod tmux;
mod tty;
mod worktree;

use std::process::ExitCode;

use berth_client::paths::Paths;
use clap::Parser;

fn main() -> ExitCode {
    let cli = cli::Cli::parse();
    if let cli::Cmd::Shim { agent, args } = cli.cmd {
        let code = shim::run(&agent, args);
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    berth_client::config::init_language();
    let paths = Paths::from_env();
    if let cli::Cmd::Hook {
        event,
        agent,
        payload,
        wait,
    } = cli.cmd
    {
        hook::run(&paths, event, agent, payload, wait);
        return ExitCode::SUCCESS;
    }
    if let cli::Cmd::Attach {
        pane,
        force,
        detach_key,
    } = &cli.cmd
    {
        let result = attach::parse_detach_key(detach_key)
            .and_then(|key| attach::run(&paths, pane, *force, key));
        return match result {
            Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
            Err(f) => {
                eprintln!("berth: {}", f.msg);
                ExitCode::from(u8::try_from(f.code).unwrap_or(1))
            }
        };
    }
    match commands::run(cli.cmd, &paths) {
        Ok(()) => ExitCode::SUCCESS,
        Err(f) => {
            eprintln!("berth: {}", f.msg);
            ExitCode::from(u8::try_from(f.code).unwrap_or(1))
        }
    }
}
