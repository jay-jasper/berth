//! 回合引擎上的审查操作（S3b 规格 5.2–5.5）：批注、组装回传、按块回滚与撤销。在 git 线程上执行。

use berth_i18n::tr;
use std::path::Path;

use berth_git::{PatchKind, Shadow, parse_file_patch, single_hunk_patch};
use term_proto::msg::{
    AnnotationState, HunkRef, LineRange, ReviewAnnotation, ReviewReply, ReviewRevertRecord,
    ReviewScope, review_scope,
};

use crate::review::{AnnState, Batch, RevertRecord, Scope, Store, compose, mark_sent, store_path};
use crate::turns::{Base, Engine, TurnsError};

/// 一个审查操作（协议的 op 去掉投递相关的，加上组装与标记）。
#[derive(Clone, Debug)]
pub enum ReviewOp {
    List,
    Annotate {
        path: String,
        scope: Scope,
        text: String,
        base: Base,
    },
    Edit {
        id: u64,
        text: String,
    },
    Remove {
        id: u64,
    },
    Resolve {
        id: u64,
        resolved: bool,
    },
    Revert {
        base: Base,
        path: String,
        hunk: HunkRef,
        /// 第几块（从 1 开始）；0 表示按 `hunk` 的四个数找。
        hunk_index: u32,
        check_only: bool,
    },
    Undo,
    /// 组装要发的一批（不改任何东西）。
    Compose,
    /// 投递成功之后标记。
    MarkSent {
        batch: Batch,
        at_ms: u64,
    },
}

#[derive(Clone, Debug)]
pub struct ReviewOutcome {
    pub reply: ReviewReply,
    pub batch: Option<Batch>,
    /// 批注或回滚记录变了（要通知打开着的审查窗口）。
    pub changed: bool,
}

fn scope_proto(s: &Scope) -> ReviewScope {
    ReviewScope {
        kind: Some(match s {
            Scope::Line(n) => review_scope::Kind::Line(*n),
            Scope::Lines(a, b) => review_scope::Kind::Lines(LineRange { start: *a, end: *b }),
            Scope::File => review_scope::Kind::File(true),
        }),
    }
}

fn reply_of(store: &Store, root: &Path, message: String) -> ReviewReply {
    ReviewReply {
        annotations: store
            .annotations
            .iter()
            .map(|a| {
                let (state, sent_ms) = match a.state {
                    AnnState::Draft => (AnnotationState::Draft, 0),
                    AnnState::Sent { at_ms } => (AnnotationState::Sent, at_ms),
                    AnnState::Resolved => (AnnotationState::Resolved, a.last_sent_ms.unwrap_or(0)),
                };
                ReviewAnnotation {
                    id: a.id,
                    path: a.path.clone(),
                    scope: Some(scope_proto(&a.scope)),
                    text: a.text.clone(),
                    snippet: a.snippet.clone(),
                    base_label: a.base_label.clone(),
                    state: state as i32,
                    sent_ms,
                    created_ms: a.created_ms,
                    pane: a.pane.clone(),
                }
            })
            .collect(),
        reverts: store
            .reverts
            .iter()
            .map(|r| ReviewRevertRecord {
                id: r.id,
                path: r.path.clone(),
                hunk: Some(HunkRef {
                    old_start: r.old_start,
                    old_lines: r.old_lines,
                    new_start: r.new_start,
                    new_lines: r.new_lines,
                }),
                at_ms: r.at_ms,
                reported: r.reported,
                undone: r.undone,
            })
            .collect(),
        pending_send: false,
        message,
        root: root.display().to_string(),
        default_branch: String::new(),
    }
}

/// 第 `from..=to` 行（从 1 开始）。
fn pick_lines(text: &str, from: u32, to: u32) -> String {
    text.lines()
        .skip(from.saturating_sub(1) as usize)
        .take((to.saturating_sub(from) + 1) as usize)
        .collect::<Vec<_>>()
        .join("\n")
}

/// 请求里的路径必须是工作区里的相对路径（审查 I1）：不能是空、绝对路径或含 `..`。
fn check_rel(path: &str) -> Result<(), TurnsError> {
    use std::path::Component;
    let p = Path::new(path);
    let ok = !path.is_empty()
        && p.components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    if ok {
        Ok(())
    } else {
        Err(TurnsError::NotFound(tr!(
            "路径不在工作区里：{path}",
            path = path
        )))
    }
}

/// 读工作区里的文件，但不跟着符号链接跑到工作区外面去。
fn read_inside(root: &Path, path: &str) -> Option<String> {
    let full = root.join(path).canonicalize().ok()?;
    let root = root.canonicalize().ok()?;
    if !full.starts_with(&root) {
        return None;
    }
    std::fs::read_to_string(full).ok()
}

fn io_err(e: std::io::Error) -> TurnsError {
    TurnsError::Git(tr!("保存审查记录失败：{e}", e = e))
}

impl Engine {
    /// 审查操作所在的工作区：明确给的目录，否则 pane 记住的工作区，否则 `dir`。
    fn review_shadow(
        &mut self,
        pane: Option<&str>,
        dir: &Path,
        explicit_dir: bool,
    ) -> Result<Shadow, TurnsError> {
        match pane {
            Some(p) if !explicit_dir => self.shadow_of(p, dir),
            _ => self.shadow(dir),
        }
    }

    fn store_for(&mut self, s: &Shadow) -> &mut Store {
        let wt = s.worktree();
        let path = store_path(self.data_dir(), &wt.repo_id, &wt.tree_key);
        self.stores
            .entry(wt.root.clone())
            .or_insert_with(|| Store::load(&path))
    }

    /// 这个基准下 diff 的两端：(基准, 结束, 结束是不是一张固定的快照)。
    fn endpoints(
        &mut self,
        s: &Shadow,
        pane: Option<&str>,
        base: &Base,
    ) -> Result<(String, String, bool, String), TurnsError> {
        match base {
            Base::Uncommitted => {
                let head = s
                    .user_head_tree()?
                    .unwrap_or_else(|| berth_git::EMPTY_TREE.to_string());
                let live = s.snapshot("live")?;
                Ok((head, live.commit, false, tr!("未提交").into()))
            }
            Base::Ref(name) => {
                let tree = s.merge_base_tree(name)?;
                let live = s.snapshot("live")?;
                Ok((tree, live.commit, false, tr!("相对 {name}", name = name)))
            }
            Base::Turn(_) | Base::LatestTurn | Base::SinceTurn(_) => {
                let pane = pane.ok_or(TurnsError::NeedPane)?;
                let all = s.turns(Some(pane))?;
                let mine = || all.iter().filter(|t| t.meta.n > 0);
                let turn = match base {
                    Base::Turn(n) | Base::SinceTurn(n) => mine().find(|t| t.meta.n == *n),
                    _ => mine().next_back(),
                }
                .ok_or(TurnsError::NoSuchTurn)?;
                let label = tr!("第 {n} 轮", n = turn.meta.n);
                match turn
                    .head
                    .clone()
                    .filter(|_| !matches!(base, Base::SinceTurn(_)))
                {
                    Some(head) => Ok((turn.base.clone(), head, true, label)),
                    None => {
                        let live = s.snapshot("live")?;
                        Ok((turn.base.clone(), live.commit, false, label))
                    }
                }
            }
        }
    }

    /// 执行一个审查操作。`agent_working`：这个 pane 的 agent 正在跑（回滚 / 撤销据此拒绝）。
    pub fn review(
        &mut self,
        pane: Option<&str>,
        dir: &Path,
        explicit_dir: bool,
        op: ReviewOp,
        agent_working: bool,
        now_ms: u64,
    ) -> Result<ReviewOutcome, TurnsError> {
        let s = self.review_shadow(pane, dir, explicit_dir)?;
        let root = s.worktree().root.clone();
        let mut batch = None;
        let mut changed = true;
        let message: String;
        let listing = matches!(op, ReviewOp::List);
        match op {
            ReviewOp::List => {
                changed = false;
                message = String::new();
            }
            ReviewOp::Annotate {
                path,
                scope,
                text,
                base,
            } => {
                check_rel(&path)?;
                let (from_to, label) = match self.endpoints(&s, pane, &base) {
                    Ok((_, head, frozen, label)) => (Some((head, frozen)), label),
                    Err(_) => (None, String::new()),
                };
                let content = match &from_to {
                    Some((head, true)) => s
                        .read_file(head, &path)
                        .ok()
                        .flatten()
                        .map(|b| String::from_utf8_lossy(&b).into_owned()),
                    _ => read_inside(&root, &path),
                }
                .unwrap_or_default();
                let snippet = match scope {
                    Scope::Line(n) => pick_lines(&content, n, n),
                    Scope::Lines(a, b) => pick_lines(&content, a, b.max(a)),
                    Scope::File => String::new(),
                };
                let pane_id = pane.unwrap_or_default().to_string();
                let store = self.store_for(&s);
                store
                    .annotate(&pane_id, &path, scope, &text, &snippet, &label, now_ms)
                    .map_err(TurnsError::Conflict)?;
                store.save().map_err(io_err)?;
                message = tr!("已添加批注").into();
            }
            ReviewOp::Edit { id, text } => {
                let store = self.store_for(&s);
                store.edit(id, &text).map_err(TurnsError::NotFound)?;
                store.save().map_err(io_err)?;
                message = tr!("已修改").into();
            }
            ReviewOp::Remove { id } => {
                let store = self.store_for(&s);
                store.remove(id).map_err(TurnsError::NotFound)?;
                store.save().map_err(io_err)?;
                message = tr!("已删除").into();
            }
            ReviewOp::Resolve { id, resolved } => {
                let store = self.store_for(&s);
                store.resolve(id, resolved).map_err(TurnsError::NotFound)?;
                store.save().map_err(io_err)?;
                message = if resolved {
                    tr!("已解决")
                } else {
                    tr!("已重新打开")
                }
                .into();
            }
            ReviewOp::Compose => {
                changed = false;
                batch = compose(self.store_for(&s));
                message = String::new();
            }
            ReviewOp::MarkSent { batch: b, at_ms } => {
                let store = self.store_for(&s);
                mark_sent(store, &b, at_ms);
                store.save().map_err(io_err)?;
                message = tr!("已发送").into();
            }
            ReviewOp::Revert {
                base,
                path,
                hunk,
                hunk_index,
                check_only,
            } => {
                check_rel(&path)?;
                if agent_working {
                    return Err(TurnsError::Conflict(
                        tr!("agent 还在跑，等这一轮结束再回滚").into(),
                    ));
                }
                let (from, to, _, _) = self.endpoints(&s, pane, &base)?;
                let fp =
                    parse_file_patch(&s.file_diff(&from, &to, &path)?.patch).ok_or_else(|| {
                        TurnsError::NotFound(tr!("{path} 在这个基准下没有改动", path = path))
                    })?;
                if fp.kind == PatchKind::Other {
                    return Err(TurnsError::Conflict(tr!("这类改动不能按块回滚").into()));
                }
                let index = if hunk_index > 0 {
                    let i = hunk_index as usize - 1;
                    if i >= fp.hunks.len() {
                        return Err(TurnsError::NotFound(tr!(
                            "{path} 没有第 {hunk_index} 块",
                            path = path,
                            hunk_index = hunk_index
                        )));
                    }
                    i
                } else {
                    fp.hunks
                        .iter()
                        .position(|h| {
                            (h.old_start, h.old_lines, h.new_start, h.new_lines)
                                == (
                                    hunk.old_start,
                                    hunk.old_lines,
                                    hunk.new_start,
                                    hunk.new_lines,
                                )
                        })
                        .ok_or_else(|| {
                            TurnsError::Conflict(tr!("这一块已经变了，刷新后再试").into())
                        })?
                };
                let chosen = &fp.hunks[index];
                let hunk = HunkRef {
                    old_start: chosen.old_start,
                    old_lines: chosen.old_lines,
                    new_start: chosen.new_start,
                    new_lines: chosen.new_lines,
                };
                let patch = single_hunk_patch(&fp, index).expect("index is valid");
                if s.apply_to_worktree(&patch, true, true).is_err() {
                    return Err(TurnsError::Conflict(
                        tr!("这一块和工作区里的内容对不上了").into(),
                    ));
                }
                if check_only {
                    changed = false;
                    message = tr!("可以干净地回滚").into();
                } else {
                    let undo = s.snapshot("undo")?;
                    // 快照收不下这个文件（太大、密钥类、嵌套仓库）就没法撤销：不回滚（审查 C3）。
                    let exists = std::fs::symlink_metadata(root.join(&path)).is_ok();
                    if exists && s.read_file(&undo.commit, &path)?.is_none() {
                        return Err(TurnsError::Conflict(
                            tr!("这个文件没有被快照收录（太大、密钥类或嵌套仓库），不能回滚")
                                .into(),
                        ));
                    }
                    s.apply_to_worktree(&patch, true, false).map_err(|_| {
                        TurnsError::Conflict(tr!("这一块和工作区里的内容对不上了").into())
                    })?;
                    // 应用成功之后才换掉撤销用的快照。
                    s.pin_undo(&undo.commit)?;
                    let after_hash = s.worktree_hash(&path)?;
                    let store = self.store_for(&s);
                    store.record_revert(RevertRecord {
                        id: 0,
                        path,
                        old_start: hunk.old_start,
                        old_lines: hunk.old_lines,
                        new_start: hunk.new_start,
                        new_lines: hunk.new_lines,
                        at_ms: now_ms,
                        after_hash,
                        reported: false,
                        undone: false,
                        undo_commit: undo.commit.clone(),
                    });
                    store.save().map_err(io_err)?;
                    message = tr!("已回滚").into();
                }
            }
            ReviewOp::Undo => {
                if agent_working {
                    return Err(TurnsError::Conflict(
                        tr!("agent 还在跑，等这一轮结束再撤销").into(),
                    ));
                }
                let store = self.store_for(&s);
                let rec = store
                    .latest_revert_mut()
                    .ok_or_else(|| TurnsError::NotFound(tr!("没有可以撤销的回滚").into()))?
                    .clone();
                // 用这条记录自己的快照；旧记录没有就用这个工作区钉住的那一张（审查 C2）。
                let undo = if rec.undo_commit.is_empty() {
                    s.undo_commit()
                } else {
                    Some(rec.undo_commit.clone())
                };
                let Some(undo) = undo.filter(|c| s.is_complete(c).unwrap_or(false)) else {
                    return Err(TurnsError::NotFound(tr!("撤销用的快照不在了").into()));
                };
                if s.worktree_hash(&rec.path)? != rec.after_hash {
                    return Err(TurnsError::Conflict(
                        tr!("回滚之后这个文件又改过了，不能撤销").into(),
                    ));
                }
                s.restore_file(&undo, &rec.path)?;
                s.drop_undo()?;
                let store = self.store_for(&s);
                if rec.reported {
                    if let Some(r) = store.reverts.iter_mut().find(|r| r.id == rec.id) {
                        r.undone = true;
                    }
                } else {
                    // 还没告诉过 agent：这次回滚就当没发生过。
                    store.reverts.retain(|r| r.id != rec.id);
                }
                store.save().map_err(io_err)?;
                message = tr!("已撤销").into();
            }
        }
        let default_branch = if listing {
            s.default_branch()
        } else {
            String::new()
        };
        let store = self.store_for(&s);
        let mut reply = reply_of(store, &root, message);
        reply.default_branch = default_branch;
        Ok(ReviewOutcome {
            reply,
            batch,
            changed,
        })
    }
}
