//! 审查窗口的接线（S3b）：把模型的页面照搬给外壳、把外壳的动作变成模型的输入、在后台线程里发请求。
//! 请求走一条短连接（与 `berth` 命令行一样），不动窗口与 daemon 之间的长连接。

use crate::conn::DaemonAt;
use berth_i18n::tr;
use std::time::Duration;

use berth_client::client::ClientError;
use berth_shell::review_page as rp;
use berth_ui_model::diffview::LineKind;
use berth_ui_model::review as rm;
use term_proto::msg::{ClientKind, request, response};

/// 一个审查请求最多等这么久。
const TIMEOUT: Duration = Duration::from_secs(10);

/// 窗口标题：「审查 — <pane 短 id> <命令名>」。
/// 工作区里已经有的、看这个 pane 改动的标签。
pub fn existing_tab(ws: &term_proto::msg::Workspace, pane: &str) -> Option<String> {
    ws.tabs.iter().find_map(|t| match &t.kind {
        Some(term_proto::msg::tab::Kind::Review(r)) if r.pane == pane => Some(t.id.clone()),
        _ => None,
    })
}

pub fn title(pane: &str, name: &str) -> String {
    let short: String = pane.chars().take(6).collect();
    if name.is_empty() {
        tr!("审查 — {short}", short = short)
    } else {
        tr!("审查 — {short} {name}", short = short, name = name)
    }
}

fn send_button(s: &rm::SendButton) -> rp::SendButton {
    match s {
        rm::SendButton::Send(k) => rp::SendButton::Send(*k),
        rm::SendButton::Pending => rp::SendButton::Pending,
        rm::SendButton::Nothing => rp::SendButton::Nothing,
    }
}

fn tone(k: LineKind) -> rp::Tone {
    match k {
        LineKind::Add => rp::Tone::Add,
        LineKind::Del => rp::Tone::Del,
        LineKind::Ctx => rp::Tone::Ctx,
        LineKind::NoNewline => rp::Tone::Meta,
    }
}

fn body_row(r: &rm::BodyRow) -> rp::BodyRow {
    match r {
        rm::BodyRow::FileTitle { path } => rp::BodyRow::FileTitle { path: path.clone() },
        rm::BodyRow::HunkTitle {
            index,
            header,
            reverted,
        } => rp::BodyRow::HunkTitle {
            index: *index,
            header: header.clone(),
            reverted: *reverted,
        },
        rm::BodyRow::Line {
            key,
            old,
            new,
            sign,
            text,
            kind,
            new_line,
            turn,
        } => rp::BodyRow::Line {
            key: key.clone(),
            old: old.clone(),
            new: new.clone(),
            sign: *sign,
            text: text.clone(),
            tone: tone(*kind),
            new_line: *new_line,
            turn: turn.clone(),
        },
        rm::BodyRow::Input { key, seed } => rp::BodyRow::Input {
            key: key.clone(),
            seed: seed.clone(),
        },
        rm::BodyRow::Card {
            id,
            place,
            text,
            state,
            resolved,
        } => rp::BodyRow::Card {
            id: *id,
            place: place.clone(),
            text: text.clone(),
            state: state.clone(),
            resolved: *resolved,
        },
        rm::BodyRow::Others => rp::BodyRow::Others,
        rm::BodyRow::Snippet(s) => rp::BodyRow::Snippet(s.clone()),
        rm::BodyRow::Note(s) => rp::BodyRow::Note(s.clone()),
    }
}

/// 模型的页面 → 外壳的页面（同形照搬）。
pub fn to_page(p: &rm::Page) -> rp::Page {
    let h = &p.header;
    rp::Page {
        header: rp::Header {
            base: h.base.clone(),
            can_prev: h.can_prev,
            can_next: h.can_next,
            branch: h.branch.clone(),
            send: send_button(&h.send),
            can_undo: h.can_undo,
            notes: h.notes.clone(),
        },
        files: p
            .files
            .iter()
            .map(|f| rp::FileRow {
                path: f.path.clone(),
                label: f.label.clone(),
                selected: f.selected,
                uncaptured: f.uncaptured,
            })
            .collect(),
        body: p.body.iter().map(body_row).collect(),
    }
}

/// 外壳的动作 → 模型的输入。
pub fn to_input(a: rp::ReviewAction) -> rm::Input {
    use rp::ReviewAction as A;
    match a {
        // 「打开」在 app 里就截下来开成文件标签了；万一到这里就当选中它。
        A::SelectFile(p) | A::OpenFile(p) => rm::Input::SelectFile(p),
        A::SetBase(b) => rm::Input::SetBase(match b {
            rp::ReviewBase::Latest => rm::BaseChoice::Latest,
            rp::ReviewBase::Uncommitted => rm::BaseChoice::Uncommitted,
            rp::ReviewBase::Branch => rm::BaseChoice::Branch,
        }),
        A::PrevTurn => rm::Input::PrevTurn,
        A::NextTurn => rm::Input::NextTurn,
        A::Refresh => rm::Input::Refresh,
        A::ClickLine { path, new_line } => rm::Input::ClickLine { path, new_line },
        A::AnnotateFile(p) => rm::Input::AnnotateFile(p),
        A::EditAnnotation(id) => rm::Input::EditAnnotation(id),
        A::Save(t) => rm::Input::Save(t),
        A::Cancel => rm::Input::Cancel,
        A::Remove(id) => rm::Input::Remove(id),
        A::Resolve(id, r) => rm::Input::Resolve(id, r),
        A::Send => rm::Input::Send,
        A::CancelSend => rm::Input::CancelSend,
        A::Revert { path, hunk } => rm::Input::Revert { path, hunk },
        A::Undo => rm::Input::Undo,
    }
}

/// 请求失败时给用户看的一句话。
fn error_text(e: &ClientError) -> String {
    match e {
        ClientError::Rejected { message, .. } => message.clone(),
        ClientError::Timeout => tr!("daemon 没有回应").into(),
        other => tr!("连不上 daemon：{other}", other = other),
    }
}

/// 发一个请求（阻塞）；`Error` 响应也当作失败。
pub fn request_once(at: &DaemonAt, req: request::Req) -> Result<response::Resp, String> {
    request_within(at, req, TIMEOUT)
}

/// 同 `request_once`，自己定等多久（让 agent 写命令、跑 gh 这种要几十秒的）。
pub fn request_within(
    at: &DaemonAt,
    req: request::Req,
    timeout: Duration,
) -> Result<response::Resp, String> {
    let mut c = at.client(ClientKind::Cli).map_err(|e| error_text(&e))?;
    match c.request(req, timeout) {
        Ok(response::Resp::Error(e)) => Err(e.message),
        Ok(r) => Ok(r),
        Err(e) => Err(error_text(&e)),
    }
}

/// 在后台线程里发请求，结果交给 `deliver`（由调用方送回 UI 线程）。
pub fn spawn_request(
    at: DaemonAt,
    req: request::Req,
    deliver: impl FnOnce(Result<response::Resp, String>) + Send + 'static,
) {
    std::thread::spawn(move || deliver(request_once(&at, req)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles() {
        assert_eq!(title("abcdefgh", "claude"), "审查 — abcdef claude");
        assert_eq!(title("ab", ""), "审查 — ab");
    }

    #[test]
    fn page_is_copied_row_for_row() {
        let p = rm::Page {
            header: rm::Header {
                base: "未提交".into(),
                can_prev: false,
                can_next: true,
                branch: "main".into(),
                send: rm::SendButton::Send(2),
                can_undo: true,
                notes: vec!["n".into()],
            },
            files: vec![rm::FileRow {
                path: "a".into(),
                label: "M a +1 −0".into(),
                selected: true,
                uncaptured: false,
            }],
            body: vec![
                rm::BodyRow::FileTitle { path: "a".into() },
                rm::BodyRow::Line {
                    key: "a#0:0".into(),
                    old: String::new(),
                    new: "1".into(),
                    sign: '+',
                    text: "x".into(),
                    kind: LineKind::Add,
                    new_line: Some(1),
                    turn: "本轮".into(),
                },
                rm::BodyRow::Note("二进制文件".into()),
            ],
        };
        let q = to_page(&p);
        assert_eq!(q.header.send, rp::SendButton::Send(2));
        assert!(q.header.can_next && q.header.can_undo);
        assert_eq!(q.files[0].label, "M a +1 −0");
        assert_eq!(q.body.len(), 3);
        assert!(matches!(
            &q.body[1],
            rp::BodyRow::Line {
                tone: rp::Tone::Add,
                new_line: Some(1),
                ..
            }
        ));
    }

    #[test]
    fn actions_map_to_inputs() {
        assert_eq!(
            to_input(rp::ReviewAction::SetBase(rp::ReviewBase::Branch)),
            rm::Input::SetBase(rm::BaseChoice::Branch)
        );
        assert_eq!(
            to_input(rp::ReviewAction::Revert {
                path: "a".into(),
                hunk: 2
            }),
            rm::Input::Revert {
                path: "a".into(),
                hunk: 2
            }
        );
        assert_eq!(
            to_input(rp::ReviewAction::Save("t".into())),
            rm::Input::Save("t".into())
        );
    }

    #[test]
    fn opening_review_reuses_the_tab() {
        use term_proto::msg::{ReviewTab, Tab, Workspace, tab::Kind};
        let review = |id: &str, pane: &str| Tab {
            id: id.into(),
            kind: Some(Kind::Review(ReviewTab { pane: pane.into() })),
            ..Default::default()
        };
        let ws = Workspace {
            tabs: vec![review("t1", "p1"), review("t2", "p2")],
            ..Default::default()
        };
        assert_eq!(super::existing_tab(&ws, "p2").as_deref(), Some("t2"));
        assert_eq!(super::existing_tab(&ws, "p3"), None);
    }
}
