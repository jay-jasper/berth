//! `berth review`：批注、回传、按块回滚（S3b 规格 5.7）。

use std::time::Duration;

use berth_client::paths::Paths;
use term_proto::msg::{
    AnnotationState, DiffRequest, HunkRef, LineRange, ReviewAnnotate, ReviewCancelSend, ReviewEdit,
    ReviewList, ReviewRemove, ReviewReply, ReviewRequest, ReviewResolve, ReviewRevert, ReviewScope,
    ReviewSend, ReviewUndo, diff_request, request, response, review_request::Op, review_scope,
};

use crate::cli::ReviewCmd;
use crate::commands::{Fail, connect, exit};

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
        .map_err(|e| Fail::new(format!("当前目录：{e}")))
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
        _ => return Err(Fail::usage("--turn、--uncommitted、--base 只能给一个")),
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
        AnnotationState::Draft => "草稿",
        AnnotationState::Sent => "已发送",
        AnnotationState::Resolved => "已解决",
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
        _ => Err(Fail::new("意外的响应")),
    }
}

/// `--lines 3-7`
fn parse_range(s: &str) -> Result<(u32, u32), Fail> {
    let bad = || Fail::usage(format!("--lines 要写成 起-止：{s}"));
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

/// 统一 diff 里这个文件的那一段。
fn file_section<'a>(patch: &'a str, path: &str) -> Option<&'a str> {
    let header = format!("diff --git a/{path} b/{path}\n");
    let start = patch.find(&header)?;
    let rest = &patch[start..];
    let end = rest[1..]
        .find("\ndiff --git ")
        .map_or(rest.len(), |i| i + 2);
    Some(&rest[..end])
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
                    return Err(Fail::usage("--line、--lines、--whole-file 要且只能给一个"));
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
        ReviewCmd::Ls { json, pane, dir } => {
            let (pane, dir) = target(pane, dir)?;
            let r = call(paths, pane, dir, Op::List(ReviewList {}))?;
            if json {
                println!("{}", reply_json(&r));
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
                    println!("（有一批在排队，等 agent 空闲后发送）");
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
                return Err(Fail::usage("要指定 --pane（或在 Berth 的 pane 里运行）"));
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
                return Err(Fail::usage("--hunk 从 1 开始"));
            }
            let (pane, dir) = target(pane, dir)?;
            let mut req = base_of(
                &BaseArgs {
                    turn,
                    uncommitted,
                    base,
                },
                !pane.is_empty(),
            )?;
            // 先按同一个基准拿到这个文件的补丁，找出第 K 块的四个数。
            req.pane = pane.clone();
            req.dir = dir.clone();
            let mut c = connect(paths)?;
            let response::Resp::Diff(d) = c.request(request::Req::Diff(req.clone()), TIMEOUT)?
            else {
                return Err(Fail::new("意外的响应"));
            };
            let not_found = |msg: String| Fail {
                code: exit::NOT_FOUND,
                msg,
            };
            let section = file_section(&d.patch, &file)
                .ok_or_else(|| not_found(format!("{file} 在这个基准下没有改动")))?;
            let fp = berth_git::parse_file_patch(section)
                .ok_or_else(|| not_found(format!("{file} 在这个基准下没有改动")))?;
            let h = fp
                .hunks
                .get(hunk as usize - 1)
                .ok_or_else(|| not_found(format!("{file} 没有第 {hunk} 块")))?;
            let op = Op::Revert(ReviewRevert {
                base: Some(req),
                path: file,
                hunk: Some(HunkRef {
                    old_start: h.old_start,
                    old_lines: h.old_lines,
                    new_start: h.new_start,
                    new_lines: h.new_lines,
                }),
                check_only: check,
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
