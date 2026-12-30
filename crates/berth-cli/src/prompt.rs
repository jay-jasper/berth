//! `berth prompt ls|show|send`（ADE F1）：提示词库。

use berth_client::paths::Paths;
use berth_i18n::tr;
use term_proto::msg::{PromptItem, PromptRequest, PromptsRequest, request, response};

use crate::cli::PromptCmd;
use crate::commands::{Fail, connect};

const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

fn list(paths: &Paths, pane: &str) -> Result<Vec<PromptItem>, Fail> {
    let req = request::Req::Prompts(PromptsRequest {
        dir: String::new(),
        pane: pane.to_string(),
    });
    match connect(paths)?.request(req, TIMEOUT)? {
        response::Resp::Prompts(r) => Ok(r.items),
        _ => Err(Fail::new(tr!("意外的响应"))),
    }
}

/// 找到这个名字的提示词，按 `name=value` 填上参数；还有没填的：错误里说出是哪些。
fn filled(paths: &Paths, pane: &str, name: &str, set: &[String]) -> Result<String, Fail> {
    let item = list(paths, pane)?
        .into_iter()
        .find(|p| p.name == name)
        .ok_or_else(|| Fail::new(tr!("没有叫 {name} 的提示词", name = name)))?;
    let mut pairs = Vec::new();
    for s in set {
        let (k, v) = s
            .split_once('=')
            .ok_or_else(|| Fail::usage(tr!("--set 要写成 名字=值：{s}", s = s)))?;
        pairs.push((k.trim().to_string(), v.to_string()));
    }
    let text = berth_client::prompts::fill(&item.body, &pairs);
    let left = berth_client::prompts::unfilled(&text);
    if !left.is_empty() {
        return Err(Fail::usage(tr!(
            "还有参数没填：{names}（用 --set 名字=值）",
            names = left.join(", ")
        )));
    }
    Ok(text)
}

pub fn run(paths: &Paths, cmd: PromptCmd) -> Result<(), Fail> {
    match cmd {
        PromptCmd::Ls { pane } => {
            for p in list(paths, pane.as_deref().unwrap_or(""))? {
                match p.description.is_empty() {
                    true => println!("{}", p.name),
                    false => println!("{}\t{}", p.name, p.description),
                }
            }
        }
        PromptCmd::Show { name, pane, set } => {
            // 只看的时候没填的照样打出来（看得到有哪些参数）。
            match filled(paths, pane.as_deref().unwrap_or(""), &name, &set) {
                Ok(text) => println!("{text}"),
                Err(e) if set.is_empty() => {
                    let item = list(paths, pane.as_deref().unwrap_or(""))?
                        .into_iter()
                        .find(|p| p.name == name)
                        .ok_or(e)?;
                    println!("{}", item.body);
                }
                Err(e) => return Err(e),
            }
        }
        PromptCmd::Send { name, pane, set } => {
            let text = filled(paths, &pane, &name, &set)?;
            let req = request::Req::Prompt(PromptRequest {
                pane,
                text,
                no_submit: false,
                ..Default::default()
            });
            match connect(paths)?.request(req, TIMEOUT)? {
                response::Resp::Prompt(_) => {}
                _ => return Err(Fail::new(tr!("意外的响应"))),
            }
        }
    }
    Ok(())
}
