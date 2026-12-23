//! 侧栏的树（S3c 规格 5.8）：仓库 → worktree → pane，不属于任何 worktree 的 pane 归「其他」。
//! 纯函数：把 daemon 给的仓库、worktree 与 pane 排成一列节点，外壳照着画。

use berth_i18n::tr;
use term_proto::msg::Workspace;
use term_proto::msg::{RepoState, WorktreeState};

use crate::model::PaneView;

/// 一条等批准的仓库命令。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cmd {
    /// `setup` / `archive` / `tab:<标题>`
    pub kind: String,
    pub text: String,
    pub hash: String,
}

/// worktree 行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeRow {
    pub id: String,
    pub repo: String,
    /// 「feat/x · 待审查 — 备注」；主 checkout 前面有「主 」。
    pub title: String,
    pub main: bool,
    /// 工作区状态（`todo` 等）与备注：状态弹层的初值。
    pub status: String,
    /// 分支名（分离时是「（分离）abc1234」）与给人看的状态。
    pub branch: String,
    pub status_label: &'static str,
    pub comment: String,
    /// 新建 / 目录的状况：(文字, 是不是错误)。
    pub progress: Option<(String, bool)>,
    pub notes: Vec<String>,
    /// 等批准的仓库命令（非空时挂审批卡片）。
    pub pending: Vec<Cmd>,
    /// 可以「重试」（新建停在某一步并且有错误）。
    pub can_retry: bool,
    /// 分支的 PR（S6d）：(「PR #12 · ✓3 ✗1 …2」, 地址, 有失败的 check)。
    pub pr: Option<(String, String, bool)>,
}

/// PR 那一行的文字（S6d）。
pub fn pr_label(p: &term_proto::msg::PrState) -> String {
    let mut s = format!("PR #{}", p.number);
    match p.state.as_str() {
        "MERGED" => return s + tr!(" 已合并"),
        "CLOSED" => return s + tr!(" 已关闭"),
        _ if p.draft => s.push_str(tr!(" 草稿")),
        _ => {}
    }
    for (n, mark) in [(p.passed, "✓"), (p.failed, "✗"), (p.pending, "…")] {
        if n > 0 {
            s.push_str(&format!(" {mark}{n}"));
        }
    }
    s
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Repo {
        root: String,
        /// 主 checkout 的目录名。
        name: String,
        /// `berth.toml` 的问题。
        warnings: Vec<String>,
    },
    Worktree(Box<WorktreeRow>),
    /// 一个 pane（id）；它属于上面最近的那个 worktree 行，或「其他」。
    Pane {
        id: String,
    },
    /// 目录工作区的标题（不是 worktree 的普通目录；下面是它标签里的 pane）。
    Folder {
        id: String,
        path: String,
        name: String,
    },
    /// 「其他」组的标题。
    Others,
}

/// 树里有没有这个 pane。
pub fn leaf_in(n: &term_proto::msg::LayoutNode, pane: &str) -> bool {
    if n.children.is_empty() {
        return n.pane == pane;
    }
    n.children.iter().any(|c| leaf_in(c, pane))
}

/// 树里的 pane，从左到右、从上到下。
pub fn leaves(n: &term_proto::msg::LayoutNode) -> Vec<String> {
    if n.children.is_empty() {
        return if n.pane.is_empty() {
            Vec::new()
        } else {
            vec![n.pane.clone()]
        };
    }
    n.children.iter().flat_map(leaves).collect()
}

/// 终端标签里的 pane，按工作区里标签的顺序。
pub fn panes_of(w: &Workspace) -> Vec<String> {
    w.tabs
        .iter()
        .filter_map(|t| match &t.kind {
            Some(term_proto::msg::tab::Kind::Terminal(l)) => l.root.as_ref(),
            _ => None,
        })
        .flat_map(leaves)
        .collect()
}

pub fn status_text(status: &str) -> &'static str {
    match status {
        "in-progress" => tr!("进行中"),
        "in-review" => tr!("待审查"),
        "completed" => tr!("已完成"),
        _ => tr!("待办"),
    }
}

fn dir_name(root: &str) -> String {
    root.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(root)
        .to_string()
}

fn row(w: &WorktreeState) -> WorktreeRow {
    let branch = if w.branch.is_empty() {
        tr!(
            "（分离）{v}",
            v = w.head.chars().take(7).collect::<String>()
        )
    } else {
        w.branch.clone()
    };
    let mut title = String::new();
    if w.main {
        title.push_str(tr!("主 "));
    }
    title.push_str(&format!("{branch} · {}", status_text(&w.status)));
    if !w.comment.is_empty() {
        title.push_str(&format!(" — {}", w.comment));
    }
    let progress = w.progress.as_ref().map(|p| {
        if p.error.is_empty() {
            (format!("… {}", p.step), false)
        } else {
            (
                tr!("✗ {step}：{error}", step = p.step, error = p.error),
                true,
            )
        }
    });
    WorktreeRow {
        branch: branch.clone(),
        status_label: status_text(&w.status),
        id: w.id.clone(),
        repo: w.repo.clone(),
        title,
        main: w.main,
        status: w.status.clone(),
        comment: w.comment.clone(),
        can_retry: w.progress.as_ref().is_some_and(|p| !p.error.is_empty()) && !w.main,
        pr: w.pr.as_ref().map(|p| {
            (
                pr_label(p),
                p.url.clone(),
                p.failed > 0 && p.state == "OPEN",
            )
        }),
        progress,
        notes: w.notes.clone(),
        pending: w
            .pending
            .iter()
            .map(|c| Cmd {
                kind: c.kind.clone(),
                text: c.text.clone(),
                hash: c.hash.clone(),
            })
            .collect(),
    }
}

/// 侧栏的节点，自上而下：仓库 → worktree → pane，再是目录工作区 → pane，最后「其他」。
/// 没有仓库、也没有目录工作区时只有 pane（与分组之前一样）。
pub fn tree(
    repos: &[RepoState],
    worktrees: &[WorktreeState],
    panes: &[PaneView],
    workspaces: &[Workspace],
) -> Vec<Node> {
    let mut out = Vec::new();
    let folders: Vec<&Workspace> = workspaces
        .iter()
        .filter(|w| w.worktree.is_empty())
        .collect();
    if repos.is_empty() && folders.is_empty() {
        out.extend(panes.iter().map(|p| Node::Pane { id: p.id.clone() }));
        return out;
    }
    let mut placed: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for r in repos {
        out.push(Node::Repo {
            root: r.root.clone(),
            name: dir_name(&r.root),
            warnings: r.warnings.clone(),
        });
        let mut mine: Vec<&WorktreeState> = worktrees.iter().filter(|w| w.repo == r.root).collect();
        // 主 checkout 在前，其余按分支名（没有分支的按路径）。
        mine.sort_by(|a, b| {
            b.main
                .cmp(&a.main)
                .then_with(|| a.branch.cmp(&b.branch))
                .then_with(|| a.path.cmp(&b.path))
        });
        for w in mine {
            out.push(Node::Worktree(Box::new(row(w))));
            for p in panes.iter().filter(|p| p.worktree == w.id) {
                placed.insert(p.id.as_str());
                out.push(Node::Pane { id: p.id.clone() });
            }
        }
    }
    for w in folders {
        let mine: Vec<&PaneView> = panes_of(w)
            .iter()
            .filter_map(|id| panes.iter().find(|p| &p.id == id))
            .filter(|p| !placed.contains(p.id.as_str()))
            .collect();
        if mine.is_empty() {
            continue;
        }
        out.push(Node::Folder {
            id: w.id.clone(),
            path: w.path.clone(),
            name: dir_name(&w.path),
        });
        for p in mine {
            placed.insert(p.id.as_str());
            out.push(Node::Pane { id: p.id.clone() });
        }
    }
    let others: Vec<&PaneView> = panes
        .iter()
        .filter(|p| !placed.contains(p.id.as_str()))
        .collect();
    if !others.is_empty() {
        out.push(Node::Others);
        out.extend(others.into_iter().map(|p| Node::Pane { id: p.id.clone() }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use term_proto::msg::{PaneState, RepoCommand, WorktreeProgress};

    fn repo(root: &str) -> RepoState {
        RepoState {
            root: root.into(),
            id: "r".into(),
            warnings: vec![],
        }
    }

    fn wt(id: &str, repo: &str, branch: &str, main: bool) -> WorktreeState {
        WorktreeState {
            id: id.into(),
            repo: repo.into(),
            path: format!("{repo}.worktrees/{branch}"),
            branch: branch.into(),
            main,
            status: "todo".into(),
            ..Default::default()
        }
    }

    #[test]
    fn rows_carry_branch_and_status_apart() {
        let mut w = wt("w1", "/r", "feat/x", false);
        w.status = "in-review".into();
        w.comment = "almost".into();
        let r = row(&w);
        assert_eq!(
            (r.branch.as_str(), r.status_label),
            ("feat/x", status_text("in-review"))
        );
        assert_eq!(r.comment, "almost");
    }

    fn pane(id: &str, worktree: &str) -> PaneView {
        let mut m = crate::model::AppModel::new();
        m.handle(crate::model::Event::Connected(term_proto::msg::Snapshot {
            instance: "i".into(),
            panes: vec![PaneState {
                id: id.into(),
                worktree: worktree.into(),
                alive: true,
                ..Default::default()
            }],
            ..Default::default()
        }));
        m.panes()[0].clone()
    }

    fn shape(nodes: &[Node]) -> Vec<String> {
        nodes
            .iter()
            .map(|n| match n {
                Node::Repo { name, .. } => format!("R {name}"),
                Node::Worktree(w) => format!("W {}", w.title),
                Node::Pane { id } => format!("P {id}"),
                Node::Folder { name, .. } => format!("F {name}"),
                Node::Others => "O".into(),
            })
            .collect()
    }

    #[test]
    fn groups_and_order() {
        let repos = [repo("/src/berth"), repo("/src/other")];
        let wts = [
            wt("b", "/src/berth", "zeta", false),
            wt("a", "/src/berth", "main", true),
            wt("c", "/src/berth", "alpha", false),
            wt("d", "/src/other", "main", true),
        ];
        let panes = [
            pane("p1", "c"),
            pane("p2", "a"),
            pane("p3", ""),
            pane("p4", "c"),
        ];
        let t = tree(&repos, &wts, &panes, &[]);
        assert_eq!(
            shape(&t),
            [
                "R berth",
                "W 主 main · 待办",
                "P p2",
                "W alpha · 待办",
                "P p1",
                "P p4",
                "W zeta · 待办",
                "R other",
                "W 主 main · 待办",
                "O",
                "P p3",
            ]
        );
    }

    #[test]
    fn no_repos_means_a_flat_list_and_no_others_without_strays() {
        let panes = [pane("p1", ""), pane("p2", "")];
        assert_eq!(shape(&tree(&[], &[], &panes, &[])), ["P p1", "P p2"]);
        let repos = [repo("/r")];
        let wts = [wt("a", "/r", "main", true)];
        let t = tree(&repos, &wts, &[pane("p1", "a")], &[]);
        assert!(!t.contains(&Node::Others));
        // 归属的 worktree 已经不在列表里的 pane 也进「其他」
        let t = tree(&repos, &wts, &[pane("p9", "gone")], &[]);
        assert_eq!(shape(&t)[2..], ["O", "P p9"]);
    }

    #[test]
    fn rows_show_status_progress_and_pending() {
        let mut w = wt("a", "/r", "feat/x", false);
        w.status = "in-review".into();
        w.comment = "看一下".into();
        w.notes = vec!["共享目录没有链接".into()];
        w.pending = vec![RepoCommand {
            kind: "setup".into(),
            text: "make".into(),
            hash: "h".into(),
        }];
        w.progress = Some(WorktreeProgress {
            step: "等你批准仓库命令".into(),
            ..Default::default()
        });
        let r = row(&w);
        assert_eq!(r.title, "feat/x · 待审查 — 看一下");
        assert_eq!(r.progress, Some(("… 等你批准仓库命令".into(), false)));
        assert!(!r.can_retry);
        assert_eq!(r.pending.len(), 1);
        assert_eq!(r.notes.len(), 1);
        w.progress = Some(WorktreeProgress {
            step: "运行 setup".into(),
            error: "退出码 1".into(),
            ..Default::default()
        });
        let r = row(&w);
        assert_eq!(r.progress, Some(("✗ 运行 setup：退出码 1".into(), true)));
        assert!(r.can_retry);
        // 分离头指针
        let mut d = wt("d", "/r", "", false);
        d.head = "0123456789ab".into();
        assert_eq!(row(&d).title, "（分离）0123456 · 待办");
    }

    #[test]
    fn repo_names() {
        assert_eq!(dir_name("/src/berth"), "berth");
        assert_eq!(dir_name("/src/berth/"), "berth");
        assert_eq!(dir_name(r"C:\src\berth"), "berth");
        assert_eq!(dir_name("/"), "/");
    }

    #[test]
    fn model_tracks_repos_and_worktrees() {
        use crate::model::{AppModel, Event};
        use term_proto::msg::{
            RemoveRepo, RemoveWorktree, Snapshot, StateOp, StatePatch, state_op,
        };
        let mut m = AppModel::new();
        m.handle(Event::Connected(Snapshot {
            instance: "i".into(),
            repos: vec![repo("/r")],
            worktrees: vec![wt("a", "/r", "main", true)],
            ..Default::default()
        }));
        assert_eq!((m.repos().len(), m.worktrees().len()), (1, 1));
        let patch = |ops: Vec<state_op::Op>| {
            Event::Patch(StatePatch {
                epoch: 0,
                ops: ops.into_iter().map(|op| StateOp { op: Some(op) }).collect(),
            })
        };
        let mut changed = wt("a", "/r", "main", true);
        changed.status = "completed".into();
        m.handle(patch(vec![
            state_op::Op::UpsertWorktree(changed),
            state_op::Op::UpsertWorktree(wt("b", "/r", "x", false)),
            state_op::Op::UpsertRepo(repo("/q")),
        ]));
        assert_eq!((m.repos().len(), m.worktrees().len()), (2, 2));
        assert_eq!(m.worktrees()[0].status, "completed");
        m.handle(patch(vec![
            state_op::Op::RemoveWorktree(RemoveWorktree { id: "b".into() }),
            state_op::Op::RemoveRepo(RemoveRepo { root: "/q".into() }),
        ]));
        assert_eq!((m.repos().len(), m.worktrees().len()), (1, 1));
        // 重连换快照
        m.handle(Event::Connected(Snapshot {
            instance: "i2".into(),
            ..Default::default()
        }));
        assert!(m.repos().is_empty() && m.worktrees().is_empty());
    }

    fn folder(id: &str, path: &str, panes: &[&str]) -> Workspace {
        use term_proto::msg::{LayoutNode, Tab, WindowLayout, tab::Kind};
        Workspace {
            id: id.into(),
            path: path.into(),
            tabs: panes
                .iter()
                .map(|p| Tab {
                    id: format!("t{p}"),
                    kind: Some(Kind::Terminal(WindowLayout {
                        root: Some(LayoutNode {
                            pane: (*p).into(),
                            ..Default::default()
                        }),
                        focused: (*p).into(),
                    })),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn folder_workspaces_group_their_panes() {
        let repos = [repo("/src/berth")];
        let wts = [wt("a", "/src/berth", "main", true)];
        let panes = [
            pane("p1", "a"),
            pane("p2", ""),
            pane("p3", ""),
            pane("p4", ""),
        ];
        let ws = [
            folder("dir:1", "/tmp/notes", &["p3", "p2"]),
            folder("wt:a", "/src/berth", &["p1"]),
        ];
        let t = tree(&repos, &wts, &panes, &ws);
        // 目录工作区在仓库后面，按工作区里的顺序；不在任何工作区的进「其他」。
        let s = shape(&t);
        assert_eq!(
            (&s[..1], &s[2..]),
            (
                &["R berth".to_string()][..],
                &["P p1", "F notes", "P p3", "P p2", "O", "P p4"].map(String::from)[..]
            )
        );
        // 没有仓库也分组。
        let t = tree(&[], &[], &panes[1..], &ws[..1]);
        assert_eq!(shape(&t), ["F notes", "P p3", "P p2", "O", "P p4"]);
    }
}
