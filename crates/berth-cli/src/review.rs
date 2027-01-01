//! `berth review`：批注、回传、按块回滚（S3b 规格 5.7）。

use berth_i18n::tr;
use std::time::Duration;

use berth_client::paths::Paths;
use term_proto::msg::{
    AnnotationState, DiffRequest, LineRange, ReviewAnnotate, ReviewCancelSend, ReviewEdit,
    ReviewList, ReviewRemove, ReviewReply, ReviewRequest, ReviewResolve, ReviewRevert, ReviewScope,
    ReviewSend, ReviewUndo, diff_request, request, response, review_request::Op, review_scope,
};

use crate::cli::ReviewCmd;
use crate::commands::{Fail, connect};

/// 回滚要现拍快照、算 diff：给够时间。
const TIMEOUT: Duration = Duration::from_secs(120);

/// 基准参数（与 `berth diff` 相同）。
pub struct BaseArgs {
    pub turn: Option<u64>,
    pub uncommitted: bool,
    pub base: Option<String>,
}

fn pane_or_env(pane: Option<String>) -> Option<String> {
    pane.or_else(|| std::env::var("BERTH_PANE_ID").ok())
        .filter(|p| !p.is_empty())
}

fn here() -> Result<String, Fail> {
    std::env::current_dir()
        .map(|d| d.display().to_string())
        .map_err(|e| Fail::new(tr!("当前目录：{e}", e = e)))
}

fn absolute(dir: &str) -> Result<String, Fail> {
    std::path::absolute(dir)
        .map(|d| d.display().to_string())
        .map_err(|e| Fail::usage(format!("--dir {dir}: {e}")))
}

/// (pane, dir)：给了 --dir 用它；有 pane 时由 daemon 按 pane 的工作区找；都没有用当前目录。
fn target(pane: Option<String>, dir: Option<String>) -> Result<(String, String), Fail> {
    let pane = pane_or_env(pane);
    let dir = match (dir, &pane) {
        (Some(d), _) => absolute(&d)?,
        (None, Some(_)) => String::new(),
        (None, None) => here()?,
    };
    Ok((pane.unwrap_or_default(), dir))
}

fn base_of(b: &BaseArgs, has_pane: bool) -> Result<DiffRequest, Fail> {
    let base = match (b.turn, b.uncommitted, &b.base) {
        (Some(n), false, None) => diff_request::Base::Turn(n),
        (None, true, None) => diff_request::Base::Uncommitted(true),
        (None, false, Some(r)) => diff_request::Base::Reference(r.clone()),
        (None, false, None) if has_pane => diff_request::Base::LatestTurn(true),
        (None, false, None) => diff_request::Base::Uncommitted(true),
        _ => return Err(Fail::usage(tr!("--turn、--uncommitted、--base 只能给一个"))),
    };
    Ok(DiffRequest {
        base: Some(base),
        ..Default::default()
    })
}

fn state_name(state: i32) -> &'static str {
    match AnnotationState::try_from(state).unwrap_or(AnnotationState::Draft) {
        AnnotationState::Draft => "draft",
        AnnotationState::Sent => "sent",
        AnnotationState::Resolved => "resolved",
    }
}

fn state_text(state: i32) -> &'static str {
    match AnnotationState::try_from(state).unwrap_or(AnnotationState::Draft) {
        AnnotationState::Draft => tr!("草稿"),
        AnnotationState::Sent => tr!("已发送"),
        AnnotationState::Resolved => tr!("已解决"),
    }
}

fn scope_json(s: Option<&ReviewScope>) -> serde_json::Value {
    match s.and_then(|s| s.kind.as_ref()) {
        Some(review_scope::Kind::Line(n)) => serde_json::json!({ "line": n }),
        Some(review_scope::Kind::Lines(l)) => serde_json::json!({ "lines": [l.start, l.end] }),
        _ => serde_json::json!({ "file": true }),
    }
}

fn where_(path: &str, s: Option<&ReviewScope>) -> String {
    match s.and_then(|s| s.kind.as_ref()) {
        Some(review_scope::Kind::Line(n)) => format!("{path}:{n}"),
        Some(review_scope::Kind::Lines(l)) => format!("{path}:{}-{}", l.start, l.end),
        _ => path.to_string(),
    }
}

fn reply_json(r: &ReviewReply) -> serde_json::Value {
    let annotations: Vec<serde_json::Value> = r
        .annotations
        .iter()
        .map(|a| {
            serde_json::json!({
                "id": a.id, "path": a.path, "scope": scope_json(a.scope.as_ref()), "text": a.text,
                "snippet": a.snippet, "base_label": a.base_label, "state": state_name(a.state),
                "sent_ms": a.sent_ms, "created_ms": a.created_ms, "pane": a.pane,
            })
        })
        .collect();
    let reverts: Vec<serde_json::Value> = r
        .reverts
        .iter()
        .map(|x| {
            let h = x.hunk.unwrap_or_default();
            serde_json::json!({
                "id": x.id, "path": x.path, "old_start": h.old_start, "old_lines": h.old_lines,
                "new_start": h.new_start, "new_lines": h.new_lines, "at_ms": x.at_ms,
                "reported": x.reported, "undone": x.undone,
            })
        })
        .collect();
    serde_json::json!({
        "annotations": annotations, "reverts": reverts, "pending_send": r.pending_send,
        "message": r.message, "root": r.root,
    })
}

fn call(paths: &Paths, pane: String, dir: String, op: Op) -> Result<ReviewReply, Fail> {
    let mut c = connect(paths)?;
    match c.request(
        request::Req::Review(ReviewRequest {
            pane,
            dir,
            op: Some(op),
        }),
        TIMEOUT,
    )? {
        response::Resp::Review(r) => Ok(r),
        _ => Err(Fail::new(tr!("意外的响应"))),
    }
}

/// `--lines 3-7`
fn parse_range(s: &str) -> Result<(u32, u32), Fail> {
    let bad = || Fail::usage(tr!("--lines 要写成 起-止：{s}", s = s));
    let (a, b) = s.split_once('-').ok_or_else(bad)?;
    let (a, b): (u32, u32) = (
        a.trim().parse().map_err(|_| bad())?,
        b.trim().parse().map_err(|_| bad())?,
    );
    if a == 0 || b < a {
        return Err(bad());
    }
    Ok((a, b))
}

pub fn run(cmd: ReviewCmd, paths: &Paths) -> Result<(), Fail> {
    match cmd {
        ReviewCmd::Annotate {
            file,
            line,
            lines,
            whole_file,
            text,
            pane,
            dir,
            turn,
            uncommitted,
            base,
        } => {
            let kind = match (line, lines, whole_file) {
                (Some(n), None, false) if n > 0 => review_scope::Kind::Line(n),
                (None, Some(r), false) => {
                    let (a, b) = parse_range(&r)?;
                    review_scope::Kind::Lines(LineRange { start: a, end: b })
                }
                (None, None, true) => review_scope::Kind::File(true),
                _ => {
                    return Err(Fail::usage(tr!(
                        "--line、--lines、--whole-file 要且只能给一个"
                    )));
                }
            };
            let (pane, dir) = target(pane, dir)?;
            let base = base_of(
                &BaseArgs {
                    turn,
                    uncommitted,
                    base,
                },
                !pane.is_empty(),
            )?;
            let r = call(
                paths,
                pane,
                dir,
                Op::Annotate(ReviewAnnotate {
                    path: file,
                    scope: Some(ReviewScope { kind: Some(kind) }),
                    text,
                    base: Some(base),
                }),
            )?;
            if let Some(a) = r.annotations.last() {
                println!("#{}", a.id);
            }
        }
        ReviewCmd::Blame {
            file,
            pane,
            dir,
            turn,
            json,
        } => {
            let (pane, dir) = target(pane, dir)?;
            if pane.is_empty() {
                return Err(Fail::usage(tr!(
                    "要指定 --pane（或者在 Berth 的 pane 里运行）"
                )));
            }
            let path = absolute(&file)?;
            let req = request::Req::Blame(term_proto::msg::BlameRequest {
                pane,
                dir,
                path: path.clone(),
                turn: turn.unwrap_or(0),
                head: String::new(),
            });
            let lines = match connect(paths)?.request(req, TIMEOUT)? {
                response::Resp::Blame(r) => r.lines,
                _ => return Err(Fail::new(tr!("意外的响应"))),
            };
            if json {
                crate::json::emit(serde_json::json!({ "lines": lines }));
                return Ok(());
            }
            // 现在的文件才能对上行；看早先某一轮时只给标注。
            let text = match turn {
                None => std::fs::read_to_string(&path).unwrap_or_default(),
                Some(_) => String::new(),
            };
            let mut text = text.lines();
            for (i, n) in lines.iter().enumerate() {
                let who = match n {
                    0 => String::new(),
                    -1 => "?".into(),
                    n => format!("#{n}"),
                };
                println!("{who:>5} {:>5}  {}", i + 1, text.next().unwrap_or_default());
            }
        }
        ReviewCmd::Ls { json, pane, dir } => {
            let (pane, dir) = target(pane, dir)?;
            let r = call(paths, pane, dir, Op::List(ReviewList {}))?;
            if json {
                crate::json::emit(reply_json(&r));
            } else {
                for a in &r.annotations {
                    let text: String = a.text.chars().take(60).collect();
                    println!(
                        "#{}  {}  {}  {}",
                        a.id,
                        state_text(a.state),
                        where_(&a.path, a.scope.as_ref()),
                        text.replace('\n', " ")
                    );
                }
                if r.pending_send {
                    println!("{}", tr!("（有一批在排队，等 agent 空闲后发送）"));
                }
            }
        }
        ReviewCmd::Edit {
            id,
            text,
            pane,
            dir,
        } => {
            let (pane, dir) = target(pane, dir)?;
            println!(
                "{}",
                call(paths, pane, dir, Op::Edit(ReviewEdit { id, text }))?.message
            );
        }
        ReviewCmd::Rm { id, pane, dir } => {
            let (pane, dir) = target(pane, dir)?;
            println!(
                "{}",
                call(paths, pane, dir, Op::Remove(ReviewRemove { id }))?.message
            );
        }
        ReviewCmd::Resolve {
            id,
            undo,
            pane,
            dir,
        } => {
            let (pane, dir) = target(pane, dir)?;
            let op = Op::Resolve(ReviewResolve {
                id,
                resolved: !undo,
            });
            println!("{}", call(paths, pane, dir, op)?.message);
        }
        ReviewCmd::Send {
            no_submit,
            cancel,
            pane,
        } => {
            let Some(pane) = pane_or_env(pane) else {
                return Err(Fail::usage(tr!(
                    "要指定 --pane（或在 Berth 的 pane 里运行）"
                )));
            };
            let op = if cancel {
                Op::CancelSend(ReviewCancelSend {})
            } else {
                Op::Send(ReviewSend { no_submit })
            };
            println!("{}", call(paths, pane, String::new(), op)?.message);
        }
        ReviewCmd::Revert {
            file,
            hunk,
            check,
            pane,
            dir,
            turn,
            uncommitted,
            base,
        } => {
            if hunk == 0 {
                return Err(Fail::usage(tr!("--hunk 从 1 开始")));
            }
            let (pane, dir) = target(pane, dir)?;
            let req = base_of(
                &BaseArgs {
                    turn,
                    uncommitted,
                    base,
                },
                !pane.is_empty(),
            )?;
            // 第 K 块由 daemon 按它自己算的这个文件的 diff 找（文件名怎么写都不用在这里解析）。
            let op = Op::Revert(ReviewRevert {
                base: Some(req),
                path: file,
                hunk: None,
                check_only: check,
                hunk_index: hunk,
            });
            println!("{}", call(paths, pane, dir, op)?.message);
        }
        ReviewCmd::Undo { pane, dir } => {
            let (pane, dir) = target(pane, dir)?;
            println!(
                "{}",
                call(paths, pane, dir, Op::Undo(ReviewUndo {}))?.message
            );
        }
    }
    Ok(())
}
