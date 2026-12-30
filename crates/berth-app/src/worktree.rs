//! worktree 界面的接线（S3c）：弹层 → 表单、表单的按钮 → 模型的输入、请求线程。
//!
//! 请求走一条短连接，用 `ClientKind::App` 握手：daemon 只接受窗口、或用户自己在终端里运行的命令行
//! 批准仓库命令，而窗口进程没有控制终端。

use crate::conn::DaemonAt;
use berth_i18n::tr;
use std::time::Duration;

use berth_client::client::ClientError;
use berth_shell::form::{Button, CANCEL, Form, Item, Submit};
use berth_ui_model::wtree::status_text;
use berth_ui_model::wtui::{Input, Popup, RemoveInfo, WtUi};
use term_proto::msg::{
    ClientKind, WorktreeReply, WorktreeRequest, WorktreeState, request, response,
};

/// 删除可能要等 archive（最多 5 分钟）与 pane 退出。
const TIMEOUT: Duration = Duration::from_secs(330);

const STATUSES: [&str; 4] = ["todo", "in-progress", "in-review", "completed"];

fn dir_name(root: &str) -> &str {
    root.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(root)
}

fn cancel() -> Button {
    Button::new(tr!("取消"), CANCEL)
}

fn list(items: &mut Vec<Item>, title: &str, lines: &[String], danger: bool) {
    if lines.is_empty() {
        return;
    }
    items.push(if danger {
        Item::Danger(title.to_string())
    } else {
        Item::Text(title.to_string())
    });
    items.extend(lines.iter().map(|l| Item::Muted(format!("  {l}"))));
}

fn remove_form(branch: &str, info: Option<&RemoveInfo>, busy: bool) -> (Vec<Item>, Vec<Button>) {
    let Some(info) = info else {
        return (vec![Item::Muted(tr!("检查中…").into())], vec![cancel()]);
    };
    // 删除已经发出去了：这时关掉弹层并不会取消它。
    let close = if busy {
        Button::new(tr!("关闭（删除继续进行）"), CANCEL)
    } else {
        cancel()
    };
    let mut items = Vec::new();
    list(&mut items, tr!("会被关闭的 pane："), &info.panes, false);
    list(
        &mut items,
        tr!("未提交的改动 / 未跟踪的文件（删除会丢掉）："),
        &info.dirty,
        true,
    );
    list(
        &mut items,
        tr!("改过或新加的本地文件（被 git 忽略的，删除会丢掉）："),
        &info.local,
        true,
    );
    if !info.commands.is_empty() {
        let title = if info.unapproved > 0 {
            tr!(
                "删除前要运行的 archive 命令（{unapproved} 条还没批准，强制删除会跳过它们）：",
                unapproved = info.unapproved
            )
        } else {
            tr!("删除前会运行这些 archive 命令：").to_string()
        };
        let lines: Vec<String> = info.commands.iter().map(|(_, t)| t.clone()).collect();
        list(&mut items, &title, &lines, info.unapproved > 0);
    }
    items.push(Item::Muted(if info.merged {
        tr!("分支 {branch} 已经合进默认分支。", branch = branch)
    } else {
        tr!(
            "分支 {branch} 还没合进默认分支：删除 worktree 后分支会保留。",
            branch = branch
        )
    }));
    let mut buttons = Vec::new();
    if info.needs_force() {
        buttons.push(
            Button::new(tr!("强制删除"), "remove:force")
                .danger()
                .enabled(!busy),
        );
    } else if info.needs_discard() {
        buttons.push(
            Button::new(tr!("放弃本地文件并删除"), "remove:discard")
                .danger()
                .enabled(!busy),
        );
    } else {
        buttons.push(Button::new(tr!("删除（保留分支）"), "remove").enabled(!busy));
        buttons
            .push(Button::new(tr!("删除并删分支"), "remove:branch").enabled(!busy && info.merged));
    }
    buttons.push(close);
    (items, buttons)
}

/// 窗口现在该显示的表单（没有弹层为 None）。
pub fn form_of(ui: &WtUi, worktrees: &[WorktreeState]) -> Option<Form> {
    let busy = ui.busy();
    let (id, title, items, buttons, submit) = match ui.popup()? {
        Popup::AddRepo => (
            "add-repo".to_string(),
            tr!("添加仓库").to_string(),
            vec![Item::Input {
                key: "path".into(),
                label: tr!("仓库的路径（里面任意目录都行）").into(),
                initial: String::new(),
            }],
            vec![Button::new(tr!("添加"), "submit").enabled(!busy), cancel()],
            "submit",
        ),
        Popup::NewWorktree { repo } => (
            format!("new:{repo}"),
            tr!("新建 worktree — {v}", v = dir_name(repo)),
            vec![
                Item::Input {
                    key: "branch".into(),
                    label: tr!("分支名（新分支）").into(),
                    initial: String::new(),
                },
                Item::Input {
                    key: "base".into(),
                    label: tr!("起点（留空 = 默认分支）").into(),
                    initial: String::new(),
                },
                Item::Toggle {
                    key: "setup".into(),
                    label: tr!("运行 berth.toml 的 setup").into(),
                    on: true,
                },
            ],
            vec![Button::new(tr!("新建"), "submit").enabled(!busy), cancel()],
            "submit",
        ),
        Popup::Status {
            id,
            status,
            comment,
        } => {
            let name = worktrees
                .iter()
                .find(|w| &w.id == id)
                .map(|w| w.branch.clone())
                .unwrap_or_default();
            (
                format!("status:{id}"),
                tr!("工作区状态 — {name}", name = name),
                vec![
                    Item::Choice {
                        key: "status".into(),
                        options: STATUSES
                            .iter()
                            .map(|s| (s.to_string(), status_text(s).to_string()))
                            .collect(),
                        selected: status.clone(),
                    },
                    Item::Input {
                        key: "comment".into(),
                        label: tr!("备注（最多 200 字）").into(),
                        initial: comment.clone(),
                    },
                ],
                vec![Button::new(tr!("保存"), "submit").enabled(!busy), cancel()],
                "submit",
            )
        }
        Popup::Remove { id, branch, info } => {
            let (items, buttons) = remove_form(branch, info.as_ref(), busy);
            (
                format!("remove:{id}"),
                tr!("删除 worktree — {branch}", branch = branch),
                items,
                buttons,
                "",
            )
        }
    };
    let status = if !ui.error().is_empty() {
        Some((ui.error().to_string(), true))
    } else if busy {
        Some((tr!("处理中…").to_string(), false))
    } else {
        None
    };
    Some(Form {
        id,
        title,
        items,
        status,
        buttons,
        submit: submit.to_string(),
        submit_shift: String::new(),
        change: String::new(),
        keys: Vec::new(),
        bottom: false,
    })
}

/// 表单的一次提交 → 模型的输入。
pub fn input_of(s: &Submit, popup: Option<&Popup>) -> Option<Input> {
    if s.action == CANCEL {
        return Some(Input::Close);
    }
    let remove = |delete_branch, force, discard_local| Input::Remove {
        delete_branch,
        force,
        discard_local,
    };
    match (popup?, s.action.as_str()) {
        (Popup::AddRepo, "submit") => Some(Input::SubmitAddRepo {
            path: s.text("path"),
        }),
        (Popup::NewWorktree { .. }, "submit") => Some(Input::SubmitNew {
            branch: s.text("branch"),
            base: s.text("base"),
            setup: s.on("setup"),
        }),
        (Popup::Status { .. }, "submit") => Some(Input::SubmitStatus {
            status: s.text("status"),
            comment: s.text("comment"),
        }),
        (Popup::Remove { .. }, "remove") => Some(remove(false, false, false)),
        (Popup::Remove { .. }, "remove:branch") => Some(remove(true, false, false)),
        (Popup::Remove { .. }, "remove:force") => Some(remove(false, true, false)),
        (Popup::Remove { .. }, "remove:discard") => Some(remove(false, false, true)),
        _ => None,
    }
}

pub fn error_text(e: &ClientError) -> String {
    match e {
        ClientError::Rejected { message, .. } => message.clone(),
        ClientError::Timeout => tr!("daemon 没有回应").into(),
        other => tr!("连不上 daemon：{other}", other = other),
    }
}

fn request_once(at: &DaemonAt, req: WorktreeRequest) -> Result<WorktreeReply, String> {
    let mut c = at.client(ClientKind::App).map_err(|e| error_text(&e))?;
    match c.request(request::Req::Worktree(req), TIMEOUT) {
        Ok(response::Resp::Worktree(r)) => Ok(r),
        Ok(_) => Err(tr!("意外的响应").into()),
        Err(e) => Err(error_text(&e)),
    }
}

/// 交文字、取文件名单最多等多久。
const PROMPT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// 把一段文字交给 pane 里的 agent（S5d）；Err 是给用户看的原因。
pub fn send_prompt(at: &DaemonAt, pane: String, text: String) -> Result<(), String> {
    let mut c = at.client(ClientKind::App).map_err(|e| error_text(&e))?;
    let req = request::Req::Prompt(term_proto::msg::PromptRequest {
        pane,
        text,
        no_submit: false,
        ..Default::default()
    });
    match c.request(req, PROMPT_TIMEOUT) {
        Ok(response::Resp::Prompt(_)) => Ok(()),
        Ok(_) => Err(tr!("意外的响应").into()),
        Err(e) => Err(error_text(&e)),
    }
}

/// pane 的当前目录底下的文件；取不到（不在仓库里、没有 git）时是空的。
pub fn list_files(at: &DaemonAt, pane: String) -> Vec<String> {
    let req = request::Req::Files(term_proto::msg::FilesRequest { pane });
    let reply = at
        .client(ClientKind::App)
        .and_then(|mut c| c.request(req, PROMPT_TIMEOUT));
    match reply {
        Ok(response::Resp::Files(f)) => f.paths,
        Ok(_) => Vec::new(),
        Err(e) => {
            log::info!("file list: {}", error_text(&e));
            Vec::new()
        }
    }
}

/// 快捷命令：列出 `pane` 的当前目录能用的（没有 pane 时是 daemon 那边的主目录），带 `run` 时跑一条。
pub fn commands(
    at: &DaemonAt,
    pane: String,
    run: Option<term_proto::msg::RunCommand>,
) -> Result<term_proto::msg::CommandsReply, String> {
    let req = request::Req::Commands(term_proto::msg::CommandsRequest {
        pane,
        run,
        ..Default::default()
    });
    let mut c = at.client(ClientKind::App).map_err(|e| error_text(&e))?;
    match c.request(req, COMMAND_TIMEOUT) {
        Ok(response::Resp::Commands(r)) => Ok(r),
        Ok(_) => Err(tr!("意外的响应").into()),
        Err(e) => Err(error_text(&e)),
    }
}

/// 要等 git 列出 worktree。
const COMMAND_TIMEOUT: Duration = Duration::from_secs(30);

/// 在后台线程里发请求，结果交给 `deliver`（由调用方送回 UI 线程）。
pub fn spawn_request(
    at: DaemonAt,
    req: WorktreeRequest,
    deliver: impl FnOnce(Result<WorktreeReply, String>) + Send + 'static,
) {
    std::thread::spawn(move || deliver(request_once(&at, req)));
}

/// 提示词库（全局与这个 pane 所在仓库的）；取不到是 None。
pub fn list_prompts(
    at: &DaemonAt,
    pane: String,
) -> Option<Vec<berth_ui_model::compose::PromptPick>> {
    let req = request::Req::Prompts(term_proto::msg::PromptsRequest {
        pane,
        dir: String::new(),
    });
    let reply = at
        .client(ClientKind::App)
        .ok()
        .and_then(|mut c| c.request(req, PROMPT_TIMEOUT).ok());
    match reply {
        Some(response::Resp::Prompts(r)) => Some(
            r.items
                .into_iter()
                .map(|p| berth_ui_model::compose::PromptPick {
                    name: p.name,
                    description: p.description,
                    body: p.body,
                })
                .collect(),
        ),
        _ => None,
    }
}

/// 这个 pane 上一轮的改动（统一 diff）；没有改动、取不到：Err 是给用户看的原因。
pub fn last_turn_diff(at: &DaemonAt, pane: String) -> Result<String, String> {
    use term_proto::msg::{DiffRequest, diff_request};
    let mut c = at.client(ClientKind::App).map_err(|e| error_text(&e))?;
    let req = request::Req::Diff(DiffRequest {
        pane,
        base: Some(diff_request::Base::LatestTurn(true)),
        ..Default::default()
    });
    match c.request(req, std::time::Duration::from_secs(30)) {
        Ok(response::Resp::Diff(d)) if d.patch.trim().is_empty() => {
            Err(tr!("上一轮没有改动").into())
        }
        Ok(response::Resp::Diff(d)) => Ok(d.patch),
        Ok(_) => Err(tr!("意外的响应").into()),
        Err(e) => Err(error_text(&e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn wt(id: &str) -> WorktreeState {
        WorktreeState {
            id: id.into(),
            repo: "/src/berth".into(),
            branch: id.into(),
            status: "in-review".into(),
            comment: "c".into(),
            ..Default::default()
        }
    }

    fn submit(action: &str, values: &[(&str, &str)]) -> Submit {
        Submit {
            action: action.into(),
            values: values
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<_, _>>(),
        }
    }

    #[test]
    fn popups_become_forms() {
        let all = [wt("a")];
        let mut ui = WtUi::new();
        assert!(form_of(&ui, &all).is_none());
        ui.handle(
            Input::OpenNew {
                repo: "/src/berth".into(),
            },
            &all,
        );
        let f = form_of(&ui, &all).unwrap();
        assert_eq!(f.title, "新建 worktree — berth");
        assert_eq!(f.submit, "submit");
        assert_eq!(f.defaults()["setup"], "1");
        // 提交失败：原因在表单里
        ui.handle(
            Input::SubmitNew {
                branch: String::new(),
                base: String::new(),
                setup: true,
            },
            &all,
        );
        assert_eq!(
            form_of(&ui, &all).unwrap().status,
            Some(("要填分支名".into(), true))
        );
        // 状态弹层预填
        ui.handle(Input::OpenStatus { id: "a".into() }, &all);
        let f = form_of(&ui, &all).unwrap();
        assert_eq!(f.id, "status:a");
        assert_eq!(f.defaults()["status"], "in-review");
        assert_eq!(f.defaults()["comment"], "c");
    }

    #[test]
    fn remove_form_buttons_follow_the_check() {
        let (items, buttons) = remove_form("x", None, false);
        assert_eq!(items, [Item::Muted("检查中…".into())]);
        assert_eq!(buttons.len(), 1);
        let clean = RemoveInfo {
            merged: true,
            ..Default::default()
        };
        let (_, b) = remove_form("x", Some(&clean), false);
        let actions: Vec<&str> = b.iter().map(|b| b.action.as_str()).collect();
        assert_eq!(actions, ["remove", "remove:branch", CANCEL]);
        assert!(b[1].enabled);
        // 没合并：不能连同删分支
        let (_, b) = remove_form("x", Some(&RemoveInfo::default()), false);
        assert!(!b[1].enabled);
        let dirty = RemoveInfo {
            dirty: vec!["wip.txt".into()],
            ..Default::default()
        };
        let (items, b) = remove_form("x", Some(&dirty), false);
        assert_eq!(b[0].action, "remove:force");
        assert!(b[0].danger);
        assert!(items.contains(&Item::Muted("  wip.txt".into())));
        let local = RemoveInfo {
            local: vec![".env".into()],
            ..Default::default()
        };
        let (_, b) = remove_form("x", Some(&local), true);
        assert_eq!(b[0].action, "remove:discard");
        assert!(!b[0].enabled, "disabled while a request is in flight");
        // 删除在途时「取消」不再叫取消
        assert_eq!(b[1].action, CANCEL);
        assert!(b[1].label.contains("删除继续"), "{}", b[1].label);
    }

    #[test]
    fn form_actions_become_inputs() {
        let new = Popup::NewWorktree { repo: "/r".into() };
        assert_eq!(
            input_of(
                &submit(
                    "submit",
                    &[("branch", "feat/x"), ("base", ""), ("setup", "0")]
                ),
                Some(&new)
            ),
            Some(Input::SubmitNew {
                branch: "feat/x".into(),
                base: String::new(),
                setup: false
            })
        );
        assert_eq!(
            input_of(&submit(CANCEL, &[]), Some(&new)),
            Some(Input::Close)
        );
        let rm = Popup::Remove {
            id: "a".into(),
            branch: "a".into(),
            info: None,
        };
        assert_eq!(
            input_of(&submit("remove:discard", &[]), Some(&rm)),
            Some(Input::Remove {
                delete_branch: false,
                force: false,
                discard_local: true
            })
        );
        assert_eq!(
            input_of(&submit("remove:branch", &[]), Some(&rm)),
            Some(Input::Remove {
                delete_branch: true,
                force: false,
                discard_local: false
            })
        );
        // 弹层已经关了、或动作对不上：不产生输入
        assert_eq!(input_of(&submit("submit", &[]), None), None);
        assert_eq!(input_of(&submit("remove", &[]), Some(&new)), None);
    }
}
