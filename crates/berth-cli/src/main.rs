//! `berth`：Berth 的命令行（S1）。

mod attach;
mod cli;
mod commands;
mod launch;
mod tty;

use std::process::ExitCode;

use berthd::paths::Paths;
use clap::Parser;

fn main() -> ExitCode {
    let cli = cli::Cli::parse();
    let paths = Paths::from_env();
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
