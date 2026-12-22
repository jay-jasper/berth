//! worktree 的弹层与请求（S3c 规格 5.8）：每个窗口一个。输入事件进、请求与重画出；不碰 IO。
//! 同一时刻最多一个弹层（添加仓库、新建 worktree、工作区状态、删除确认）。

use berth_i18n::tr;
use std::collections::HashMap;

use term_proto::msg::{
    RepoAdd, RepoForget, WorktreeApprove, WorktreeNew, WorktreeRemove, WorktreeRemoveCheck,
    WorktreeReply, WorktreeRequest, WorktreeRetry, WorktreeSet, WorktreeSkip, WorktreeState,
    worktree_request::Op,
};

/// 提示行最多留这么多条。
const MAX_NOTICES: usize = 3;

/// 删除会丢什么（`RemoveCheck` 的回复）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemoveInfo {
    /// 未提交的改动 / 未跟踪的文件。
    pub dirty: Vec<String>,
    /// 在这个 worktree 里改过 / 新加的本地文件（被 git 忽略的）。
    pub local: Vec<String>,
    /// 删除前要运行的 archive 命令：(种类, 文字)。
    pub commands: Vec<(String, String)>,
    /// 其中还没批准的条数。
    pub unapproved: u32,
    /// 分支已经合进默认分支。
    pub merged: bool,
    /// 会被关闭的 pane。
    pub panes: Vec<String>,
}

impl RemoveInfo {
    /// 普通的删除会被拒绝（有未提交的改动，或 archive 没批准）：只能强制。
    pub fn needs_force(&self) -> bool {
        !self.dirty.is_empty() || self.unapproved > 0
    }

    /// 只差放弃本地文件。
    pub fn needs_discard(&self) -> bool {
        !self.needs_force() && !self.local.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Popup {
    AddRepo,
    NewWorktree {
        /// 主 checkout 根。
        repo: String,
    },
    Status {
        id: String,
        status: String,
        comment: String,
    },
    Remove {
        id: String,
        branch: String,
        /// None：检查中。
        info: Option<RemoveInfo>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    OpenAddRepo,
    OpenNew {
        repo: String,
    },
    OpenStatus {
        id: String,
    },
    OpenRemove {
        id: String,
    },
    Close,
    SubmitAddRepo {
        path: String,
    },
    SubmitNew {
        branch: String,
        base: String,
        setup: bool,
    },
    SubmitStatus {
        status: String,
        comment: String,
    },
    Remove {
        delete_branch: bool,
        force: bool,
        discard_local: bool,
    },
    ForgetRepo {
        root: String,
    },
    /// 批准这个 worktree 的卡片上画着的那几条命令（`hashes`：外壳画卡片时的哈希，原样带回来）。
    Approve {
        id: String,
        hashes: Vec<String>,
    },
    Skip {
        id: String,
    },
    Retry {
        id: String,
    },
    Reply {
        req_id: u64,
        result: Result<WorktreeReply, String>,
    },
    /// 断线重连之后：在途的请求不会有回复了。
    Reconnected,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    Request { req_id: u64, req: WorktreeRequest },
    Render,
}

/// 一个在途的请求回来之后做什么。
#[derive(Clone, Debug, PartialEq, Eq)]
enum Pending {
    /// 删除前的检查：填进第 `popup` 个弹层（那时还开着的话）。
    Check { popup: u64 },
    /// 弹层里的提交：成功关掉那个弹层，失败把原因留在里面。
    Submit { popup: u64 },
    /// 批准：一条都没批准上时把原因告诉用户。
    Approve,
    /// 其他：失败进提示行。
    Plain,
}

#[derive(Default)]
pub struct WtUi {
    popup: Option<Popup>,
    /// 弹层的序号：回复只作用于发请求时的那个弹层。
    popup_seq: u64,
    /// 弹层里的错误。
    error: String,
    /// 弹层里的提交在途（按钮不可再点）。
    busy: bool,
    /// 弹层关着时的失败，新的在后。
    notices: Vec<String>,
    pending: HashMap<u64, Pending>,
    next_id: u64,
}

fn request(op: Op) -> WorktreeRequest {
    WorktreeRequest {
        op: Some(op),
        // 窗口不在任何 pane 里。
        from_pane: String::new(),
    }
}

impl WtUi {
    pub fn new() -> WtUi {
        WtUi::default()
    }

    pub fn popup(&self) -> Option<&Popup> {
        self.popup.as_ref()
    }

    pub fn error(&self) -> &str {
        &self.error
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    pub fn notices(&self) -> &[String] {
        &self.notices
    }

    fn send(&mut self, op: Op, then: Pending, out: &mut Vec<Output>) {
        self.next_id += 1;
        let req_id = self.next_id;
        self.pending.insert(req_id, then);
        out.push(Output::Request {
            req_id,
            req: request(op),
        });
    }

    fn open(&mut self, p: Popup) {
        self.popup = Some(p);
        self.popup_seq += 1;
        self.error.clear();
        self.busy = false;
    }

    fn close(&mut self) {
        self.popup = None;
        self.popup_seq += 1;
        self.error.clear();
        self.busy = false;
    }

    fn notice(&mut self, text: String) {
        self.notices.push(text);
        if self.notices.len() > MAX_NOTICES {
            self.notices.remove(0);
        }
    }

    /// 弹层里的提交。
    fn submit(&mut self, op: Op, out: &mut Vec<Output>) {
        self.error.clear();
        self.busy = true;
        let popup = self.popup_seq;
        self.send(op, Pending::Submit { popup }, out);
    }

    fn check(&mut self, id: &str, out: &mut Vec<Output>) {
        let popup = self.popup_seq;
        self.send(
            Op::RemoveCheck(WorktreeRemoveCheck { id: id.to_string() }),
            Pending::Check { popup },
            out,
        );
    }

    pub fn handle(&mut self, input: Input, worktrees: &[WorktreeState]) -> Vec<Output> {
        let mut out = Vec::new();
        // 用户做下一个动作：上一批提示不用再留着。
        if !matches!(input, Input::Reply { .. } | Input::Reconnected) {
            self.notices.clear();
        }
        match input {
            Input::OpenAddRepo => self.open(Popup::AddRepo),
            Input::OpenNew { repo } => self.open(Popup::NewWorktree { repo }),
            Input::OpenStatus { id } => {
                let Some(w) = worktrees.iter().find(|w| w.id == id) else {
                    return out;
                };
                self.open(Popup::Status {
                    id,
                    status: w.status.clone(),
                    comment: w.comment.clone(),
                });
            }
            Input::OpenRemove { id } => {
                let Some(w) = worktrees.iter().find(|w| w.id == id && !w.main) else {
                    return out;
                };
                self.open(Popup::Remove {
                    id: id.clone(),
                    branch: w.branch.clone(),
                    info: None,
                });
                self.check(&id, &mut out);
            }
            Input::Close => self.close(),
            Input::SubmitAddRepo { path } => {
                if self.popup != Some(Popup::AddRepo) || self.busy {
                    return out;
                }
                let path = path.trim().to_string();
                if path.is_empty() {
                    self.error = tr!("要填仓库的路径").into();
                } else {
                    self.submit(Op::RepoAdd(RepoAdd { path }), &mut out);
                }
            }
            Input::SubmitNew {
                branch,
                base,
                setup,
            } => {
                let Some(Popup::NewWorktree { repo }) = self.popup.clone() else {
                    return out;
                };
                if self.busy {
                    return out;
                }
                let branch = branch.trim().to_string();
                if branch.is_empty() {
                    self.error = tr!("要填分支名").into();
                } else {
                    self.submit(
                        Op::New(WorktreeNew {
                            repo,
                            branch,
                            base: base.trim().to_string(),
                            no_setup: !setup,
                        }),
                        &mut out,
                    );
                }
            }
            Input::SubmitStatus { status, comment } => {
                let Some(Popup::Status { id, .. }) = self.popup.clone() else {
                    return out;
                };
                if self.busy {
                    return out;
                }
                self.submit(
                    Op::Set(WorktreeSet {
                        id,
                        status: Some(status),
                        comment: Some(comment.trim().to_string()),
                    }),
                    &mut out,
                );
            }
            Input::Remove {
                delete_branch,
                force,
                discard_local,
            } => {
                // 检查结果还没回来时不能删；强制 / 放弃只在检查结果说需要时才发得出去。
                let Some(Popup::Remove {
                    id,
                    info: Some(info),
                    ..
                }) = self.popup.clone()
                else {
                    return out;
                };
                if self.busy
                    || (force && !info.needs_force())
                    || (discard_local && !info.needs_discard())
                    || (delete_branch && !info.merged)
                {
                    return out;
                }
                // 带上用户看到的清单：之后又多出来的改动，daemon 不会按这次确认带走。
                self.submit(
                    Op::Remove(WorktreeRemove {
                        id,
                        force,
                        delete_branch,
                        force_delete_branch: false,
                        discard_local,
                        confirmed: true,
                        seen_dirty: info.dirty,
                        seen_local: info.local,
                        seen_unapproved: info.unapproved,
                    }),
                    &mut out,
                );
            }
            Input::ForgetRepo { root } => {
                self.send(
                    Op::RepoForget(RepoForget { root }),
                    Pending::Plain,
                    &mut out,
                );
            }
            Input::Approve { id, hashes } => {
                let Some(w) = worktrees.iter().find(|w| w.id == id) else {
                    return out;
                };
                if hashes.is_empty() {
                    return out;
                }
                // 只批准卡片上画着的这几条（按哈希，外壳原样带回来的）：模型里的命令在画出来之前
                // 就变了的话，新的命令用户没见过，不会被批准。
                self.send(
                    Op::Approve(WorktreeApprove {
                        repo: w.repo.clone(),
                        hashes,
                        ..Default::default()
                    }),
                    Pending::Approve,
                    &mut out,
                );
            }
            Input::Skip { id } => {
                self.send(Op::Skip(WorktreeSkip { id }), Pending::Plain, &mut out);
            }
            Input::Retry { id } => {
                self.send(Op::Retry(WorktreeRetry { id }), Pending::Plain, &mut out);
            }
            Input::Reply { req_id, result } => {
                let Some(then) = self.pending.remove(&req_id) else {
                    return out;
                };
                self.on_reply(then, result, &mut out);
            }
            Input::Reconnected => {
                // 请求走的是各自的短连接：提交的结果（成功或连不上）仍然会回来，留着等。
                // 检查是只读的，重新问一遍更准。
                self.pending
                    .retain(|_, p| !matches!(p, Pending::Check { .. }));
                if let Some(Popup::Remove { id, info: None, .. }) = self.popup.clone() {
                    self.check(&id, &mut out);
                }
            }
        }
        out.push(Output::Render);
        out
    }

    fn on_reply(
        &mut self,
        then: Pending,
        result: Result<WorktreeReply, String>,
        out: &mut Vec<Output>,
    ) {
        match then {
            Pending::Check { popup } => {
                // 弹层已经换了（或关了）：这份检查结果没用了。
                if popup != self.popup_seq {
                    return;
                }
                let Some(Popup::Remove { info, .. }) = self.popup.as_mut() else {
                    return;
                };
                match result {
                    Ok(r) => {
                        *info = Some(RemoveInfo {
                            dirty: r.dirty,
                            local: r.local,
                            commands: r.commands.into_iter().map(|c| (c.kind, c.text)).collect(),
                            unapproved: r.unapproved,
                            merged: r.merged,
                            panes: r.panes,
                        });
                    }
                    Err(e) => self.error = e,
                }
            }
            Pending::Submit { popup } => {
                let same = popup == self.popup_seq && self.popup.is_some();
                match result {
                    Ok(r) => {
                        if same {
                            self.close();
                        }
                        // 做成了但有一部分没做到（worktree 删了、分支没删）：弹层关了也要让用户看到。
                        if !r.warning.is_empty() {
                            self.notice(r.warning);
                        }
                    }
                    Err(e) if same => {
                        self.error = e;
                        self.busy = false;
                        // 删除被拒：情况多半变了，重新检查一遍，按钮跟着新的结果走。
                        if let Some(Popup::Remove { id, info, .. }) = self.popup.as_mut() {
                            *info = None;
                            let id = id.clone();
                            self.check(&id, out);
                        }
                    }
                    Err(e) => self.notice(e),
                }
            }
            Pending::Approve => match result {
                Ok(r) if r.commands.is_empty() => self.notice(r.message),
                Ok(_) => {}
                Err(e) => self.notice(e),
            },
            Pending::Plain => {
                if let Err(e) = result {
                    self.notice(e);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use term_proto::msg::RepoCommand;

    fn wt(id: &str, main: bool) -> WorktreeState {
        WorktreeState {
            id: id.into(),
            repo: "/r".into(),
            branch: id.into(),
            main,
            status: "in-review".into(),
            comment: "c".into(),
            ..Default::default()
        }
    }

    fn reqs(out: &[Output]) -> Vec<(u64, Op)> {
        out.iter()
            .filter_map(|o| match o {
                Output::Request { req_id, req } => Some((*req_id, req.op.clone().unwrap())),
                Output::Render => None,
            })
            .collect()
    }

    fn ok() -> Result<WorktreeReply, String> {
        Ok(WorktreeReply::default())
    }

    #[test]
    fn new_worktree_submits_and_closes_on_success() {
        let mut u = WtUi::new();
        u.handle(Input::OpenNew { repo: "/r".into() }, &[]);
        // 空分支名：不发请求，原因留在弹层里
        let out = u.handle(
            Input::SubmitNew {
                branch: "  ".into(),
                base: String::new(),
                setup: true,
            },
            &[],
        );
        assert!(reqs(&out).is_empty());
        assert_eq!(u.error(), "要填分支名");
        let out = u.handle(
            Input::SubmitNew {
                branch: " feat/x ".into(),
                base: " main ".into(),
                setup: false,
            },
            &[],
        );
        let r = reqs(&out);
        match &r[0].1 {
            Op::New(n) => {
                assert_eq!(
                    (
                        n.repo.as_str(),
                        n.branch.as_str(),
                        n.base.as_str(),
                        n.no_setup
                    ),
                    ("/r", "feat/x", "main", true)
                );
            }
            other => panic!("{other:?}"),
        }
        assert!(u.busy());
        // 在途时再点一次：不重复发
        assert!(
            reqs(&u.handle(
                Input::SubmitNew {
                    branch: "feat/x".into(),
                    base: String::new(),
                    setup: true
                },
                &[]
            ))
            .is_empty()
        );
        u.handle(
            Input::Reply {
                req_id: r[0].0,
                result: ok(),
            },
            &[],
        );
        assert!(u.popup().is_none());
    }

    #[test]
    fn a_failed_submit_keeps_the_popup_with_the_reason() {
        let mut u = WtUi::new();
        u.handle(Input::OpenAddRepo, &[]);
        let r = reqs(&u.handle(Input::SubmitAddRepo { path: "/x".into() }, &[]));
        assert!(matches!(&r[0].1, Op::RepoAdd(a) if a.path == "/x"));
        u.handle(
            Input::Reply {
                req_id: r[0].0,
                result: Err("不在 git 仓库里".into()),
            },
            &[],
        );
        assert_eq!(u.popup(), Some(&Popup::AddRepo));
        assert_eq!(u.error(), "不在 git 仓库里");
        assert!(!u.busy());
        assert!(u.notices().is_empty());
    }

    #[test]
    fn a_late_reply_does_not_touch_another_popup() {
        let mut u = WtUi::new();
        u.handle(Input::OpenAddRepo, &[]);
        let r = reqs(&u.handle(Input::SubmitAddRepo { path: "/x".into() }, &[]));
        u.handle(Input::Close, &[]);
        u.handle(Input::OpenNew { repo: "/r".into() }, &[]);
        // 旧弹层的失败：进提示行，不关、不改新弹层
        u.handle(
            Input::Reply {
                req_id: r[0].0,
                result: Err("boom".into()),
            },
            &[],
        );
        assert_eq!(u.popup(), Some(&Popup::NewWorktree { repo: "/r".into() }));
        assert_eq!(u.error(), "");
        assert_eq!(u.notices(), ["boom"]);
    }

    #[test]
    fn status_popup_is_prefilled_and_sends_both_fields() {
        let all = [wt("a", false)];
        let mut u = WtUi::new();
        u.handle(Input::OpenStatus { id: "a".into() }, &all);
        assert_eq!(
            u.popup(),
            Some(&Popup::Status {
                id: "a".into(),
                status: "in-review".into(),
                comment: "c".into()
            })
        );
        let r = reqs(&u.handle(
            Input::SubmitStatus {
                status: "completed".into(),
                comment: " done ".into(),
            },
            &all,
        ));
        assert!(matches!(&r[0].1, Op::Set(s)
            if s.id == "a" && s.status.as_deref() == Some("completed") && s.comment.as_deref() == Some("done")));
        // 不认识的 worktree：不开弹层
        let mut u = WtUi::new();
        assert!(
            u.handle(Input::OpenStatus { id: "zz".into() }, &all)
                .is_empty()
        );
    }

    #[test]
    fn remove_checks_first_and_fills_the_popup() {
        let all = [wt("a", false), wt("m", true)];
        let mut u = WtUi::new();
        // 主 checkout 不能删
        assert!(
            u.handle(Input::OpenRemove { id: "m".into() }, &all)
                .is_empty()
        );
        let r = reqs(&u.handle(Input::OpenRemove { id: "a".into() }, &all));
        assert!(matches!(&r[0].1, Op::RemoveCheck(c) if c.id == "a"));
        assert!(matches!(u.popup(), Some(Popup::Remove { info: None, .. })));
        u.handle(
            Input::Reply {
                req_id: r[0].0,
                result: Ok(WorktreeReply {
                    dirty: vec!["wip.txt".into()],
                    local: vec![".env".into()],
                    commands: vec![RepoCommand {
                        kind: "archive".into(),
                        text: "make clean".into(),
                        hash: "h".into(),
                    }],
                    unapproved: 1,
                    merged: true,
                    panes: vec!["p1".into()],
                    ..Default::default()
                }),
            },
            &all,
        );
        let Some(Popup::Remove {
            info: Some(info), ..
        }) = u.popup()
        else {
            panic!("{:?}", u.popup());
        };
        assert!(info.needs_force() && !info.needs_discard());
        assert_eq!(info.commands, [("archive".into(), "make clean".into())]);
        let r = reqs(&u.handle(
            Input::Remove {
                delete_branch: true,
                force: true,
                discard_local: false,
            },
            &all,
        ));
        assert!(matches!(&r[0].1, Op::Remove(x)
            if x.id == "a" && x.force && x.delete_branch && !x.force_delete_branch && !x.discard_local));
        // daemon 仍然拒绝（状态又变了）：原因留在弹层里
        u.handle(
            Input::Reply {
                req_id: r[0].0,
                result: Err("这个 worktree 的 pane 还没退出".into()),
            },
            &all,
        );
        assert!(u.popup().is_some());
        assert!(u.error().contains("pane"));
    }

    #[test]
    fn a_stale_check_reply_is_dropped() {
        let all = [wt("a", false), wt("b", false)];
        let mut u = WtUi::new();
        let first = reqs(&u.handle(Input::OpenRemove { id: "a".into() }, &all));
        u.handle(Input::Close, &all);
        let second = reqs(&u.handle(Input::OpenRemove { id: "b".into() }, &all));
        u.handle(
            Input::Reply {
                req_id: first[0].0,
                result: Ok(WorktreeReply {
                    dirty: vec!["from-a".into()],
                    ..Default::default()
                }),
            },
            &all,
        );
        assert!(matches!(u.popup(), Some(Popup::Remove { id, info: None, .. }) if id == "b"));
        u.handle(
            Input::Reply {
                req_id: second[0].0,
                result: ok(),
            },
            &all,
        );
        assert!(
            matches!(u.popup(), Some(Popup::Remove { info: Some(i), .. }) if i == &RemoveInfo::default())
        );
    }

    #[test]
    fn remove_info_decides_which_buttons() {
        let clean = RemoveInfo::default();
        assert!(!clean.needs_force() && !clean.needs_discard());
        let local = RemoveInfo {
            local: vec![".env".into()],
            ..Default::default()
        };
        assert!(!local.needs_force() && local.needs_discard());
        let dirty = RemoveInfo {
            dirty: vec!["a".into()],
            local: vec![".env".into()],
            ..Default::default()
        };
        assert!(dirty.needs_force() && !dirty.needs_discard());
    }

    #[test]
    fn approve_names_the_hashes_on_the_card() {
        let mut w = wt("a", false);
        w.pending = vec![
            RepoCommand {
                kind: "setup".into(),
                text: "make".into(),
                hash: "h1".into(),
            },
            RepoCommand {
                kind: "tab:dev".into(),
                text: "run".into(),
                hash: "h2".into(),
            },
        ];
        let all = [w, wt("b", false)];
        let mut u = WtUi::new();
        // 卡片上画的是 h1（模型里已经多了 h2）：只批准画出来的
        let r = reqs(&u.handle(
            Input::Approve {
                id: "a".into(),
                hashes: vec!["h1".into()],
            },
            &all,
        ));
        assert!(matches!(&r[0].1, Op::Approve(a)
            if a.repo == "/r" && a.hashes == ["h1"] && !a.list && !a.revoke));
        // 卡片上没有命令：不发
        assert!(
            reqs(&u.handle(
                Input::Approve {
                    id: "b".into(),
                    hashes: vec![]
                },
                &all
            ))
            .is_empty()
        );
        // 一条都没批准上（看过之后变了）：告诉用户
        u.handle(
            Input::Reply {
                req_id: r[0].0,
                result: Ok(WorktreeReply {
                    message: "已批准 0 条命令；另有 2 条已经变了".into(),
                    ..Default::default()
                }),
            },
            &all,
        );
        assert_eq!(u.notices().len(), 1);
    }

    #[test]
    fn plain_actions_and_notices() {
        let all = [wt("a", false)];
        let mut u = WtUi::new();
        let r = reqs(&u.handle(Input::Retry { id: "a".into() }, &all));
        assert!(matches!(&r[0].1, Op::Retry(x) if x.id == "a"));
        u.handle(
            Input::Reply {
                req_id: r[0].0,
                result: Err("这一步还在进行中".into()),
            },
            &all,
        );
        assert_eq!(u.notices(), ["这一步还在进行中"]);
        // 提示行最多三条
        for i in 0..4 {
            let r = reqs(&u.handle(Input::Skip { id: "a".into() }, &all));
            u.handle(
                Input::Reply {
                    req_id: r[0].0,
                    result: Err(format!("e{i}")),
                },
                &all,
            );
        }
        // 每个新动作先清掉旧提示，所以只剩最后一条
        assert_eq!(u.notices(), ["e3"]);
        let r = reqs(&u.handle(Input::ForgetRepo { root: "/r".into() }, &all));
        assert!(matches!(&r[0].1, Op::RepoForget(x) if x.root == "/r"));
        assert!(u.notices().is_empty(), "the next action clears old notices");
        // 不认识的回复：忽略
        assert!(
            u.handle(
                Input::Reply {
                    req_id: 999,
                    result: ok()
                },
                &all
            )
            .is_empty()
        );
    }

    #[test]
    fn reconnect_drops_in_flight_requests_and_rechecks() {
        let all = [wt("a", false)];
        let mut u = WtUi::new();
        let first = reqs(&u.handle(Input::OpenRemove { id: "a".into() }, &all));
        let again = reqs(&u.handle(Input::Reconnected, &all));
        assert!(matches!(&again[0].1, Op::RemoveCheck(c) if c.id == "a"));
        // 旧请求的回复（不会来了，来了也不认）
        assert!(
            u.handle(
                Input::Reply {
                    req_id: first[0].0,
                    result: ok()
                },
                &all
            )
            .is_empty()
        );
        // 提交在途时主连接断线重连：提交走的是自己的短连接，结果仍然会回来——留着等
        let mut u = WtUi::new();
        u.handle(Input::OpenAddRepo, &all);
        let r = reqs(&u.handle(Input::SubmitAddRepo { path: "/x".into() }, &all));
        u.handle(Input::Reconnected, &all);
        assert!(u.busy() && u.popup().is_some());
        u.handle(
            Input::Reply {
                req_id: r[0].0,
                result: ok(),
            },
            &all,
        );
        assert!(u.popup().is_none());
    }

    fn checked(u: &mut WtUi, all: &[WorktreeState], info: WorktreeReply) {
        let r = reqs(&u.handle(Input::OpenRemove { id: "a".into() }, all));
        u.handle(
            Input::Reply {
                req_id: r[0].0,
                result: Ok(info),
            },
            all,
        );
    }

    #[test]
    fn force_needs_a_check_that_asked_for_it_and_carries_what_was_seen() {
        // 审查 I3：强制 / 放弃只在检查结果说需要时发得出去，并带上用户看到的清单。
        let all = [wt("a", false)];
        let rm = |force, discard_local, delete_branch| Input::Remove {
            delete_branch,
            force,
            discard_local,
        };
        // 检查还没回来：什么都发不出去
        let mut u = WtUi::new();
        u.handle(Input::OpenRemove { id: "a".into() }, &all);
        assert!(reqs(&u.handle(rm(false, false, false), &all)).is_empty());
        // 干净的 worktree：不能强制、不能放弃；没合并不能连同删分支
        let mut u = WtUi::new();
        checked(&mut u, &all, WorktreeReply::default());
        assert!(reqs(&u.handle(rm(true, false, false), &all)).is_empty());
        assert!(reqs(&u.handle(rm(false, true, false), &all)).is_empty());
        assert!(reqs(&u.handle(rm(false, false, true), &all)).is_empty());
        let r = reqs(&u.handle(rm(false, false, false), &all));
        assert!(
            matches!(&r[0].1, Op::Remove(x) if x.confirmed && !x.force && x.seen_dirty.is_empty())
        );
        // 有未提交的改动：强制，带着看到的清单
        let mut u = WtUi::new();
        checked(
            &mut u,
            &all,
            WorktreeReply {
                dirty: vec!["a.txt".into()],
                local: vec![".env".into()],
                unapproved: 2,
                ..Default::default()
            },
        );
        let r = reqs(&u.handle(rm(true, false, false), &all));
        assert!(matches!(&r[0].1, Op::Remove(x)
            if x.confirmed && x.force && x.seen_dirty == ["a.txt"] && x.seen_local == [".env"] && x.seen_unapproved == 2));
    }

    #[test]
    fn a_refused_removal_rechecks_and_a_partial_one_is_reported() {
        let all = [wt("a", false)];
        let mut u = WtUi::new();
        checked(&mut u, &all, WorktreeReply::default());
        let r = reqs(&u.handle(
            Input::Remove {
                delete_branch: false,
                force: false,
                discard_local: false,
            },
            &all,
        ));
        // daemon 拒绝（确认之后又有新的改动）：留着原因，重新检查
        let out = u.handle(
            Input::Reply {
                req_id: r[0].0,
                result: Err("有未提交的改动".into()),
            },
            &all,
        );
        let again = reqs(&out);
        assert!(matches!(&again[0].1, Op::RemoveCheck(c) if c.id == "a"));
        assert!(matches!(u.popup(), Some(Popup::Remove { info: None, .. })));
        assert_eq!(u.error(), "有未提交的改动");
        // 审查 I4：删成了但分支没删——弹层关掉，提示留在提示行里
        let mut u = WtUi::new();
        checked(
            &mut u,
            &all,
            WorktreeReply {
                merged: true,
                ..Default::default()
            },
        );
        let r = reqs(&u.handle(
            Input::Remove {
                delete_branch: true,
                force: false,
                discard_local: false,
            },
            &all,
        ));
        u.handle(
            Input::Reply {
                req_id: r[0].0,
                result: Ok(WorktreeReply {
                    warning: "worktree 删了，但分支 a 没删：not fully merged".into(),
                    ..Default::default()
                }),
            },
            &all,
        );
        assert!(u.popup().is_none());
        assert_eq!(u.notices().len(), 1);
    }
}
