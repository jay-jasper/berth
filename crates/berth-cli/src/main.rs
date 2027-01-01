//! `berth`：Berth 的命令行（S1）。

mod acp_api;
mod agent;
mod ai;
mod attach;
mod browser;
mod chat;
mod cli;
mod commands;
mod cp;
mod diff;
mod doctor;
mod events;
mod feed;
mod help;
mod hook;
mod inbox;
mod issue;
mod json;
mod layout;
mod mcp;
mod open;
mod pr;
mod prompt;
mod remote;
mod remote_control;
mod review;
mod run;
mod schema;
mod shim;
mod skill;
mod style;
mod tab;
mod task;
mod theme;
mod tmux;
mod tries;
mod tty;
mod worktree;

use std::process::ExitCode;

use berth_client::paths::Paths;

fn main() -> ExitCode {
    // 子命令多了以后，clap 在调试版里建解析器要的栈超过 Windows 主线程的 1 MiB：放到栈大一点的线程里跑。
    std::thread::Builder::new()
        .name("berth".into())
        .stack_size(8 << 20)
        .spawn(real_main)
        .expect("spawn main thread")
        .join()
        .unwrap_or(ExitCode::FAILURE)
}

fn real_main() -> ExitCode {
    // 帮助与报错用哪种语言：先定下来，再让 clap 解析（它要用翻译过的说明）。
    berth_client::config::init_language();
    let matches = help::translate(<cli::Cli as clap::CommandFactory>::command()).get_matches();
    let cli = match <cli::Cli as clap::FromArgMatches>::from_arg_matches(&matches) {
        Ok(c) => c,
        Err(e) => e.exit(),
    };
    if let cli::Cmd::Shim { agent, args } = cli.cmd {
        let code = shim::run(&agent, args);
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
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
        remote,
    } = &cli.cmd
    {
        let result = attach::parse_detach_key(detach_key)
            .and_then(|key| attach::run(&paths, remote.as_deref(), pane, *force, key));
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
            // 设了 BERTH_JSON=v1：标准输出上也给一份带外壳的错误（脚本按 ok 字段分支）。
            json::emit_error(f.code, &f.msg);
            eprintln!("berth: {}", f.msg);
            ExitCode::from(u8::try_from(f.code).unwrap_or(1))
        }
    }
}
