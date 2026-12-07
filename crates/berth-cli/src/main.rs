//! `berth`：Berth 的命令行（S1）。

mod cli;
mod commands;
mod launch;
mod tty;

use std::process::ExitCode;

use berthd::paths::Paths;
use clap::Parser;

fn main() -> ExitCode {
    let cli = cli::Cli::parse();
    match commands::run(cli.cmd, &Paths::from_env()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(f) => {
            eprintln!("berth: {}", f.msg);
            ExitCode::from(u8::try_from(f.code).unwrap_or(1))
        }
    }
}
