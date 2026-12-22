//! `berth browser`：外部浏览器（P4 L）。daemon 拉起浏览器、管标签页；这里只发请求、打印结果。

use berth_i18n::tr;
use std::time::Duration;

use berth_client::paths::Paths;
use term_proto::msg::{BrowserFill, BrowserRequest, browser_request::Op, request, response};

use crate::cli::BrowserCmd;
use crate::commands::{Fail, connect};

/// 等用户批准、等用户点元素（Design Mode）都在这一次请求里：给足时间。
const TIMEOUT: Duration = Duration::from_secs(330);

pub fn run(
    paths: &Paths,
    cmd: BrowserCmd,
    pane: Option<String>,
    snapshot_after: bool,
    json: bool,
) -> Result<(), Fail> {
    let op = match cmd {
        BrowserCmd::Open { url } => {
            // 本地文件给的是路径：换成 file:// 地址。
            let path = std::path::Path::new(&url);
            if !url.contains("://") && !url.starts_with("about:") && path.exists() {
                let abs =
                    std::fs::canonicalize(path).map_err(|e| Fail::new(format!("{url}: {e}")))?;
                Op::Open(format!("file://{}", abs.display()))
            } else {
                Op::Open(url)
            }
        }
        BrowserCmd::Snapshot => Op::Snapshot(true),
        BrowserCmd::Click { target } => Op::Click(target),
        BrowserCmd::Fill { target, text } => Op::Fill(BrowserFill {
            r#ref: target,
            text,
        }),
        BrowserCmd::Press { key } => Op::Press(key),
        BrowserCmd::Eval { js } => Op::Eval(js),
        BrowserCmd::Console => Op::Console(true),
        BrowserCmd::Screenshot { out } => {
            let out = match out {
                Some(p) => std::path::absolute(&p)
                    .map_err(|e| Fail::new(format!("{}: {e}", p.display())))?
                    .display()
                    .to_string(),
                None => String::new(),
            };
            Op::Screenshot(out)
        }
        BrowserCmd::Pick => Op::Pick(true),
    };
    let req = request::Req::Browser(BrowserRequest {
        pane: pane.unwrap_or_default(),
        snapshot_after,
        op: Some(op),
    });
    let r = match connect(paths)?.request(req, TIMEOUT)? {
        response::Resp::Browser(r) => r,
        _ => return Err(Fail::new(tr!("意外的响应"))),
    };
    if json {
        println!(
            "{}",
            serde_json::json!({
                "text": r.text,
                "snapshot": r.snapshot,
                "url": r.url,
                "title": r.title,
                "picked": r.picked,
                "picked_image": r.picked_image,
            })
        );
        return Ok(());
    }
    for part in [&r.text, &r.picked, &r.picked_image, &r.snapshot] {
        if !part.is_empty() {
            println!("{part}");
        }
    }
    Ok(())
}
