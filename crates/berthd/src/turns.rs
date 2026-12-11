//! 回合引擎（S3a 规格 5.4、5.5）：给 pane、目录与时间，用 `berth-git` 拍快照、记录回合、算 diff。
//! 同步阻塞；回合的编号与开闭状态每次都从影子仓库的 ref 读出，所以 daemon 重启不丢。
//! daemon 把它放在专用的 git 线程上，所有操作排队执行。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use berth_git::{
    EMPTY_TREE, Git, GitError, KEEP_TURNS, Shadow, Turn, TurnMeta, Uncaptured, locate, overlapping,
};
use term_proto::msg::{DiffFile, DiffFileStatus, DiffReply, TurnInfo, UncapturedFile};

/// 回合边界的 hook 最多等快照这么久（之后先回复，这一轮标精度低）。
pub const SNAPSHOT_WAIT: Duration = Duration::from_secs(1);
/// 影子仓库的清理间隔。
const GC_EVERY: Duration = Duration::from_secs(3600);
/// pane 不在了之后，它的回合保留这么久。
const KEEP_CLOSED_MS: u64 = 7 * 24 * 3600 * 1000;

#[derive(Debug)]
pub enum TurnsError {
    /// 没有 git 或版本太旧。
    Unavailable(String),
    NotARepo,
    NoSuchTurn,
    /// 回合类的请求要指定 pane。
    NeedPane,
    Git(String),
}

impl std::fmt::Display for TurnsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TurnsError::Unavailable(why) => write!(f, "git 不可用：{why}"),
            TurnsError::NotARepo => write!(f, "不在 git 仓库里"),
            TurnsError::NoSuchTurn => write!(f, "没有这一轮的记录"),
            TurnsError::NeedPane => write!(f, "要指定 --pane"),
            TurnsError::Git(msg) => write!(f, "{msg}"),
        }
    }
}

impl From<GitError> for TurnsError {
    fn from(e: GitError) -> Self {
        match e {
            GitError::Unavailable(why) => TurnsError::Unavailable(why),
            GitError::NotARepo => TurnsError::NotARepo,
            other => TurnsError::Git(other.to_string()),
        }
    }
}

/// diff 的基准。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Base {
    Turn(u64),
    SinceTurn(u64),
    LatestTurn,
    Uncommitted,
    Ref(String),
}

struct Opened {
    shadow: Shadow,
    last_gc: Instant,
}

pub struct Engine {
    git: Result<Git, String>,
    data_dir: PathBuf,
    /// pane → 它的回合所在的工作区根（agent 中途 cd 走也还记在这里）。
    roots: HashMap<String, PathBuf>,
    /// 基准快照没赶上 hook 回复的 pane：结束时标精度低。
    late: HashSet<String>,
    /// 本次运行打开过的影子仓库（按工作区根）。不重复打开：打开会重写 alternates。
    opened: HashMap<PathBuf, Opened>,
}

fn uncaptured_files(list: &[Uncaptured]) -> Vec<UncapturedFile> {
    list.iter()
        .map(|u| UncapturedFile {
            path: u.path.clone(),
            reason: u.reason.as_str().to_string(),
            size: u.size,
        })
        .collect()
}

fn merge(a: &[Uncaptured], b: &[Uncaptured]) -> Vec<Uncaptured> {
    let mut out: Vec<Uncaptured> = a.to_vec();
    for u in b {
        if !out.iter().any(|x| x.path == u.path) {
            out.push(u.clone());
        }
    }
    out.sort_by(|x, y| x.path.cmp(&y.path));
    out
}

impl Engine {
    pub fn new(data_dir: PathBuf) -> Engine {
        let git = Git::probe().map_err(|e| match e {
            GitError::Unavailable(why) => why,
            other => other.to_string(),
        });
        Engine {
            git,
            data_dir,
            roots: HashMap::new(),
            late: HashSet::new(),
            opened: HashMap::new(),
        }
    }

    pub fn with_git(data_dir: PathBuf, git: Git) -> Engine {
        Engine {
            git: Ok(git),
            data_dir,
            roots: HashMap::new(),
            late: HashSet::new(),
            opened: HashMap::new(),
        }
    }

    /// `dir` 所在工作区的影子仓库。
    fn shadow(&mut self, dir: &Path) -> Result<Shadow, TurnsError> {
        let git = self.git.clone().map_err(TurnsError::Unavailable)?;
        let wt = locate(&git, dir)?;
        if let Some(o) = self.opened.get(&wt.root) {
            return Ok(o.shadow.clone());
        }
        let shadow = Shadow::open(&git, &self.data_dir, &wt)?;
        self.opened.insert(
            wt.root.clone(),
            Opened {
                shadow: shadow.clone(),
                last_gc: Instant::now(),
            },
        );
        Ok(shadow)
    }

    /// pane 的回合所在的影子仓库：记住的工作区根优先，否则按 `dir`。
    fn shadow_of(&mut self, pane: &str, dir: &Path) -> Result<Shadow, TurnsError> {
        match self.roots.get(pane).cloned() {
            Some(root) => self.shadow(&root),
            None => self.shadow(dir),
        }
    }

    fn remember(&mut self, pane: &str, shadow: &Shadow) {
        self.roots
            .insert(pane.to_string(), shadow.worktree().root.clone());
    }

    /// 一轮开始：拍基准。上一轮还开着（被打断）就用同一张快照把它收尾。
    pub fn begin(
        &mut self,
        pane: &str,
        agent: &str,
        dir: &Path,
        now_ms: u64,
    ) -> Result<Turn, TurnsError> {
        let s = self.shadow(dir)?;
        self.remember(pane, &s);
        let turns = s.turns(Some(pane))?;
        let next = turns.iter().map(|t| t.meta.n).max().unwrap_or(0) + 1;
        let meta = TurnMeta {
            pane: pane.to_string(),
            n: next,
            agent: agent.to_string(),
            root: s.worktree().root.display().to_string(),
            started_ms: now_ms,
            ended_ms: None,
            low_precision: false,
            interrupted: false,
        };
        let new = s.begin_turn(&meta)?;
        let was_late = self.late.remove(pane);
        if let Some(open) = turns.iter().rev().find(|t| t.head.is_none()) {
            let mut m = open.meta.clone();
            m.ended_ms = Some(now_ms);
            m.interrupted = true;
            m.low_precision |= was_late;
            s.end_turn_at(&m, &new.base)?;
        }
        Ok(new)
    }

    /// 一轮结束：拍结束快照。没有开着的回合返回 None。`late`：这次的快照没赶上 hook 回复。
    pub fn end(
        &mut self,
        pane: &str,
        dir: &Path,
        now_ms: u64,
        late: bool,
    ) -> Result<Option<Turn>, TurnsError> {
        let s = self.shadow_of(pane, dir)?;
        let turns = s.turns(Some(pane))?;
        let Some(open) = turns.iter().rev().find(|t| t.head.is_none()) else {
            return Ok(None);
        };
        let mut m = open.meta.clone();
        m.ended_ms = Some(now_ms);
        m.low_precision |= late | self.late.remove(pane);
        let done = s.end_turn(&m)?;
        s.prune(pane, KEEP_TURNS)?;
        Ok(Some(done))
    }

    /// 只有「完成」信号的 agent（Codex）：这次完成算一轮结束，基准是上一轮的结束快照。
    /// 这个 pane 还没有任何记录时，只把这张快照记成第 0 轮的结束（之后的基准），返回 None。
    pub fn complete(
        &mut self,
        pane: &str,
        agent: &str,
        dir: &Path,
        now_ms: u64,
    ) -> Result<Option<Turn>, TurnsError> {
        let s = self.shadow(dir)?;
        self.remember(pane, &s);
        let turns = s.turns(Some(pane))?;
        let mut meta = TurnMeta {
            pane: pane.to_string(),
            n: 0,
            agent: agent.to_string(),
            root: s.worktree().root.display().to_string(),
            started_ms: now_ms,
            ended_ms: Some(now_ms),
            low_precision: true,
            interrupted: false,
        };
        let prev = turns.iter().rev().find_map(|t| {
            t.head
                .clone()
                .map(|h| (h, t.meta.ended_ms.unwrap_or(now_ms)))
        });
        let Some((prev_head, prev_end)) = prev else {
            let base = s.begin_turn(&meta)?;
            s.end_turn_at(&meta, &base.base)?;
            return Ok(None);
        };
        meta.n = turns.iter().map(|t| t.meta.n).max().unwrap_or(0) + 1;
        meta.started_ms = prev_end;
        s.begin_turn_at(&meta, &prev_head)?;
        let done = s.end_turn(&meta)?;
        s.prune(pane, KEEP_TURNS)?;
        Ok(Some(done))
    }

    /// 这个 pane 开着的回合的基准没赶上 hook 回复。
    pub fn mark_late(&mut self, pane: &str) {
        self.late.insert(pane.to_string());
    }

    pub fn forget_pane(&mut self, pane: &str) {
        self.roots.remove(pane);
        self.late.remove(pane);
    }

    fn exclude(list: &[Uncaptured]) -> Vec<String> {
        list.iter().map(|u| u.path.clone()).collect()
    }

    /// 一个 pane 的回合（不含第 0 轮）。
    pub fn turns(&mut self, pane: &str, dir: &Path) -> Result<Vec<TurnInfo>, TurnsError> {
        let s = self.shadow_of(pane, dir)?;
        let all = s.turns(None)?;
        let mut out = Vec::new();
        for t in all.iter().filter(|t| t.meta.pane == pane && t.meta.n > 0) {
            let files_changed = match &t.head {
                Some(head) => s
                    .diff(&t.base, head, &Engine::exclude(&t.uncaptured), true)
                    .map_or(0, |d| u32::try_from(d.files.len()).unwrap_or(u32::MAX)),
                None => 0,
            };
            out.push(TurnInfo {
                n: t.meta.n,
                agent: t.meta.agent.clone(),
                root: t.meta.root.clone(),
                started_ms: t.meta.started_ms,
                ended_ms: t.meta.ended_ms.unwrap_or(0),
                open: t.head.is_none(),
                low_precision: t.meta.low_precision,
                interrupted: t.meta.interrupted,
                overlaps: overlapping(&all, t),
                files_changed,
            });
        }
        Ok(out)
    }

    /// 按基准算 diff（规格 5.5）。`pane` 为 None 时只支持未提交与相对分支。
    pub fn diff(
        &mut self,
        pane: Option<&str>,
        dir: &Path,
        base: &Base,
        stat_only: bool,
    ) -> Result<DiffReply, TurnsError> {
        let s = match pane {
            Some(p) => self.shadow_of(p, dir)?,
            None => self.shadow(dir)?,
        };
        let mut reply = DiffReply::default();
        // (基准, 结束, 两端没捕获的路径, 要检查完整性的 commit)
        let (from, to, uncaptured, check): (String, String, Vec<Uncaptured>, Vec<String>) =
            match base {
                Base::Turn(_) | Base::LatestTurn | Base::SinceTurn(_) => {
                    let pane = pane.ok_or(TurnsError::NeedPane)?;
                    let all = s.turns(None)?;
                    let mine = || all.iter().filter(|t| t.meta.pane == pane && t.meta.n > 0);
                    let turn = match base {
                        Base::Turn(n) | Base::SinceTurn(n) => mine().find(|t| t.meta.n == *n),
                        _ => mine().next_back(),
                    }
                    .ok_or(TurnsError::NoSuchTurn)?;
                    reply.turn = turn.meta.n;
                    reply.base_label = format!("第 {} 轮开始", turn.meta.n);
                    let closed = turn
                        .head
                        .clone()
                        .filter(|_| !matches!(base, Base::SinceTurn(_)));
                    match closed {
                        Some(head) => {
                            reply.head_label = format!("第 {} 轮结束", turn.meta.n);
                            reply.low_precision = turn.meta.low_precision;
                            reply.interrupted = turn.meta.interrupted;
                            reply.overlaps = overlapping(&all, turn);
                            (
                                turn.base.clone(),
                                head.clone(),
                                turn.uncaptured.clone(),
                                vec![turn.base.clone(), head],
                            )
                        }
                        None => {
                            let live = s.snapshot("live")?;
                            reply.head_label = "当前工作区".into();
                            reply.low_precision = turn.meta.low_precision;
                            reply.overlaps = overlapping(&all, turn);
                            (
                                turn.base.clone(),
                                live.commit,
                                merge(&turn.uncaptured, &live.uncaptured),
                                vec![turn.base.clone()],
                            )
                        }
                    }
                }
                Base::Uncommitted => {
                    let head_tree = s
                        .user_head_tree()?
                        .unwrap_or_else(|| EMPTY_TREE.to_string());
                    let live = s.snapshot("live")?;
                    reply.base_label = "HEAD".into();
                    reply.head_label = "当前工作区".into();
                    (head_tree, live.commit, live.uncaptured, Vec::new())
                }
                Base::Ref(name) => {
                    let tree = s.merge_base_tree(name)?;
                    let live = s.snapshot("live")?;
                    reply.base_label = name.clone();
                    reply.head_label = "当前工作区".into();
                    (tree, live.commit, live.uncaptured, Vec::new())
                }
            };
        reply.uncaptured = uncaptured_files(&uncaptured);
        // 基准的对象已经不在了（用户改写历史后 gc）：如实说，不给一个错的 diff。
        for commit in &check {
            if !s.is_complete(commit)? {
                reply.stale = true;
                return Ok(reply);
            }
        }
        let d = s.diff(&from, &to, &Engine::exclude(&uncaptured), stat_only)?;
        reply.truncated = d.truncated;
        reply.patch = d.patch;
        reply.files = d
            .files
            .into_iter()
            .map(|f| DiffFile {
                path: f.path,
                old_path: f.old_path.unwrap_or_default(),
                status: match f.status {
                    berth_git::FileStatus::Added => DiffFileStatus::Added,
                    berth_git::FileStatus::Modified => DiffFileStatus::Modified,
                    berth_git::FileStatus::Deleted => DiffFileStatus::Deleted,
                    berth_git::FileStatus::Renamed => DiffFileStatus::Renamed,
                    berth_git::FileStatus::TypeChanged => DiffFileStatus::TypeChanged,
                } as i32,
                insertions: f.insertions,
                deletions: f.deletions,
                binary: f.binary,
            })
            .collect();
        Ok(reply)
    }

    /// 定期维护：每个打开过的影子仓库至多每小时一次——删掉早已关闭的 pane 的回合，再 gc。
    pub fn maintain(&mut self, alive: &[String], now_ms: u64) {
        let now = Instant::now();
        for o in self.opened.values_mut() {
            if now.duration_since(o.last_gc) < GC_EVERY {
                continue;
            }
            o.last_gc = now;
            let Ok(all) = o.shadow.turns(None) else {
                continue;
            };
            let mut last_seen: HashMap<&str, u64> = HashMap::new();
            for t in &all {
                let at = t.meta.ended_ms.unwrap_or(t.meta.started_ms);
                let slot = last_seen.entry(t.meta.pane.as_str()).or_default();
                *slot = (*slot).max(at);
            }
            for (pane, at) in last_seen {
                if !alive.iter().any(|a| a == pane) && now_ms.saturating_sub(at) > KEEP_CLOSED_MS {
                    let _ = o.shadow.drop_pane(pane);
                }
            }
            if let Err(e) = o.shadow.gc() {
                log::warn!("shadow gc: {e}");
            }
        }
    }
}
