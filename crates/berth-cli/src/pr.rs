//! `berth pr fix <pane>`：这个 pane 所在分支最近一次失败的 CI，取失败日志的末尾交给 pane 里的 agent 去修
//!（N20 的 CI 那一半；取日志的部分在 `berth_client::ci`，窗口侧栏的菜单也用它）。

use std::path::Path;

use berth_client::paths::Paths;
use berth_i18n::tr;
use term_proto::msg::{PromptRequest, request, response};

use crate::commands::{Fail, connect, exit};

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
            msg: tr!("找不到 pane {p}", p = pane),
        })?;
    let Some(text) = berth_client::ci::latest_failure(Path::new(&dir)).map_err(Fail::new)? else {
        println!("{}", tr!("这个分支最近没有失败的 CI"));
        return Ok(());
    };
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
