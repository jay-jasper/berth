//! `berth run`：参数化快捷命令（规格 E）。

use berth_i18n::tr;
use std::time::Duration;

use berth_client::paths::Paths;
use term_proto::msg::{
    CommandArg, CommandValue, CommandsReply, CommandsRequest, RunCommand, SavedCommand, request,
    response,
};

use crate::commands::{Fail, connect, exit};
use crate::worktree::{confirm, repo_dir, visible};

pub struct Args {
    /// 名字，后面跟着 `参数=值`。
    pub words: Vec<String>,
    pub list: bool,
    pub dir: Option<String>,
    pub yes: bool,
    pub json: bool,
}

fn call(paths: &Paths, dir: &str, run: Option<RunCommand>) -> Result<CommandsReply, Fail> {
    let req = request::Req::Commands(CommandsRequest {
        dir: dir.into(),
        // 如实上报自己是不是在 Berth 的 pane 里（pane 里不能批准仓库命令）。
        from_pane: std::env::var("BERTH_PANE_ID").unwrap_or_default(),
        run,
        ..Default::default()
    });
    match connect(paths)?.request(req, Duration::from_secs(30))? {
        response::Resp::Commands(r) => Ok(r),
        _ => Err(Fail::new(tr!("意外的响应"))),
    }
}

fn arg_text(a: &CommandArg) -> String {
    let mut out = a.name.clone();
    if !a.options.is_empty() {
        out.push_str(&format!("={}", a.options.join("|")));
    }
    match &a.default {
        Some(_) => format!("[{out}]"),
        None => out,
    }
}

fn print(c: &SavedCommand) {
    let args: Vec<String> = c.args.iter().map(arg_text).collect();
    let from = match c.source.as_str() {
        "repo" => tr!("  （仓库）"),
        _ => "",
    };
    println!("{}  {}{from}", c.name, args.join(" "));
    println!("    {}", c.run.replace('\n', "\n    "));
}

pub fn run(a: Args, paths: &Paths) -> Result<(), Fail> {
    let dir = repo_dir(a.dir)?;
    let Some((name, rest)) = a.words.split_first().filter(|_| !a.list) else {
        let r = call(paths, &dir, None)?;
        if a.json {
            let list: Vec<_> = r
                .commands
                .iter()
                .map(|c| {
                    let args: Vec<_> = c
                        .args
                        .iter()
                        .map(|a| {
                            serde_json::json!({
                                "name": a.name, "options": a.options, "default": a.default,
                            })
                        })
                        .collect();
                    serde_json::json!({
                        "name": c.name, "run": c.run, "source": c.source, "args": args,
                    })
                })
                .collect();
            println!(
                "{}",
                serde_json::json!({ "commands": list, "warnings": r.warnings })
            );
            return Ok(());
        }
        r.commands.iter().for_each(print);
        r.warnings.iter().for_each(|w| eprintln!("berth: {w}"));
        if r.commands.is_empty() {
            println!(
                "{}",
                tr!("还没有命令：在仓库的 berth.toml 或自己的 config.toml 里写 [[commands]]")
            );
        }
        return Ok(());
    };
    let args = rest
        .iter()
        .map(|w| {
            let (name, value) = w
                .split_once('=')
                .ok_or_else(|| Fail::usage(tr!("参数写成 名字=值：{w}", w = w)))?;
            let (name, value) = (name.into(), value.into());
            Ok(CommandValue { name, value })
        })
        .collect::<Result<Vec<_>, Fail>>()?;
    let mut want = RunCommand {
        name: name.clone(),
        args,
        ..Default::default()
    };
    let mut r = call(paths, &dir, Some(want.clone()))?;
    if let Some(ask) = r.pending {
        eprintln!(
            "{}",
            tr!("这条命令来自仓库的 berth.toml，第一次运行（或改过之后）要你同意：\n")
        );
        eprintln!("    {}\n", visible(&ask.text).replace('\n', "\n    "));
        if !a.yes && !confirm(tr!("批准，并让 Berth 以后可以直接运行它？[y/N] "))? {
            return Err(Fail {
                code: exit::ERROR,
                msg: tr!("没有批准").into(),
            });
        }
        want.approve = ask.hash;
        r = call(paths, &dir, Some(want))?;
        if r.pending.is_some() {
            return Err(Fail {
                code: exit::CONFLICT,
                msg: tr!("命令刚刚又变了：再运行一次，看过新的再批准").into(),
            });
        }
    }
    match a.json {
        true => println!("{}", serde_json::json!({ "pane": r.pane })),
        false => println!("{}", r.pane),
    }
    Ok(())
}
