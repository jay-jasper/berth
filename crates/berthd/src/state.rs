//! 单写者状态（ADR-0008）：pane 记录分持久与易失两层；每个变化 epoch + 1 并产生一个补丁，
//! 补丁存在内存环形缓冲里只供客户端追平，不写盘。

use std::collections::{BTreeMap, VecDeque};

use term_proto::msg::{
    AttentionItem, FeedRequest, NotifyEvent, PaneState, RemoveAttention, RemoveFeed, RemovePane,
    RemoveRepo, RemoveWorktree, RepoState, Resume, ReviewChanged, Snapshot, StateOp, StatePatch,
    WorktreeState, state_op,
};

#[derive(Clone, Debug, PartialEq)]
pub struct PaneRec {
    // 持久层
    pub id: String,
    pub holder: String,
    pub argv: Vec<String>,
    pub cwd: String,
    pub created_unix_ms: u64,
    // 易失层
    pub cols: u16,
    pub rows: u16,
    pub title: String,
    pub exit_code: Option<i32>,
    pub alive: bool,
    pub attached: bool,
    pub size_owner: Option<u64>,
    /// agent 状态（S2a；易失，不进 `DurablePane`）。
    pub status: Option<term_proto::msg::PaneStatus>,
    /// 所属 worktree 的 id（S3c；按 cwd 算出来的，不持久化）。
    pub worktree: String,
    /// shell 报的当前目录（OSC 7；易失）。程序给的，只拿来显示、当新 shell 的起始目录。
    pub now_in: String,
    /// 进程已经不在了，可以恢复（S6c；易失）。
    pub restorable: bool,
    /// 恢复时接着哪个 agent 的会话（S6c）。
    pub resume: String,
    /// 恢复出来的：它顶替的旧 pane（`PaneState.replaces`）。
    pub replaces: String,
    /// 正在监听的端口（S6d；易失）。
    pub ports: Vec<term_proto::msg::ListenPort>,
    /// 用户起的名字（`SetTitle`；存在 `pane_extra.title` 里）。`title` 只放程序设的标题。
    pub name: String,
    /// agent 总结的名字（易失）。
    pub summary: String,
    /// 休眠着：进程停了，唤醒时接回会话（规格 F；易失——daemon 重启后当作可恢复的）。
    pub asleep: bool,
    /// 交给它的、还没做完的活（P4 K；不持久化：daemon 启动时从记录里算）。
    pub tasks: String,
    /// 它的浏览器标签页现在的地址（P4 L；不持久化）。
    pub browser: String,
    /// Chat pane（ACP，P4 M）：没有持有进程，不持久化。
    pub chat: bool,
}

/// 写进 SQLite 的部分。类型上与 `PaneRec` 分开：输入、输出、尺寸、标题进不了持久化路径。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DurablePane {
    pub id: String,
    pub holder: String,
    pub argv: Vec<String>,
    pub cwd: String,
    pub created_unix_ms: u64,
    /// 关掉了、留到什么时候（S5d；0 = 没关）。
    pub closed_until_ms: u64,
}

impl PaneRec {
    pub fn durable(&self) -> DurablePane {
        DurablePane {
            id: self.id.clone(),
            holder: self.holder.clone(),
            argv: self.argv.clone(),
            cwd: self.cwd.clone(),
            created_unix_ms: self.created_unix_ms,
            closed_until_ms: 0,
        }
    }

    pub fn from_durable(d: DurablePane) -> PaneRec {
        PaneRec {
            id: d.id,
            holder: d.holder,
            argv: d.argv,
            cwd: d.cwd,
            created_unix_ms: d.created_unix_ms,
            cols: 0,
            rows: 0,
            title: String::new(),
            exit_code: None,
            alive: false,
            attached: false,
            size_owner: None,
            status: None,
            worktree: String::new(),
            now_in: String::new(),
            restorable: false,
            resume: String::new(),
            replaces: String::new(),
            ports: Vec::new(),
            name: String::new(),
            summary: String::new(),
            asleep: false,
            tasks: String::new(),
            browser: String::new(),
            chat: false,
        }
    }

    pub fn to_proto(&self) -> PaneState {
        PaneState {
            id: self.id.clone(),
            argv: self.argv.clone(),
            cwd: self.cwd.clone(),
            cols: u32::from(self.cols),
            rows: u32::from(self.rows),
            title: self.title.clone(),
            exit_code: self.exit_code,
            attached: self.attached,
            created_unix_ms: self.created_unix_ms,
            holder: self.holder.clone(),
            alive: self.alive,
            // 运行时的输出计数由 daemon 在发送前填入（S1b 计划 1 Task 3）。
            out_seq: 0,
            status: self.status.clone(),
            worktree: self.worktree.clone(),
            now_in: self.now_in.clone(),
            restorable: self.restorable,
            resume: self.resume.clone(),
            replaces: self.replaces.clone(),
            ports: self.ports.clone(),
            name: self.name.clone(),
            summary: self.summary.clone(),
            asleep: self.asleep,
            tasks: self.tasks.clone(),
            browser: self.browser.clone(),
            chat: self.chat,
        }
    }
}

/// 仓库 / worktree 的一个变化（S3c）。
pub enum WtOp {
    Repo(RepoState),
    RemoveRepo(String),
    Worktree(Box<WorktreeState>),
    RemoveWorktree(String),
}

pub enum Persist {
    None,
    Save(DurablePane),
    Delete(String),
    /// 关掉了，留到什么时候（毫秒；S5d）。
    Close(String, u64),
    /// 等着恢复的不留了：下次启动时当作过期。
    CloseNow(String),
}

pub struct Change {
    pub patch: StatePatch,
    pub persist: Persist,
}

pub enum CatchUp {
    Patches(Vec<StatePatch>),
    Snapshot(Snapshot),
}

#[derive(Debug, PartialEq, Eq)]
pub enum FindError {
    NotFound,
    Ambiguous(Vec<String>),
}

pub struct State {
    instance: String,
    epoch: u64,
    panes: BTreeMap<String, PaneRec>,
    /// 收件箱条目的镜像（S2b；真身在 `inbox::Inbox`，这里供快照与补丁追平）。
    attention: BTreeMap<u64, AttentionItem>,
    /// 挂起的 Feed 请求的镜像（S2b；真身在 `feed::Feeds`）。
    feed: BTreeMap<u64, FeedRequest>,
    /// 已知的仓库（按主 checkout 根）与 worktree（按 id）（S3c）。
    repos: BTreeMap<String, RepoState>,
    worktrees: BTreeMap<String, WorktreeState>,
    /// 工作区与标签（工作区与标签页规格）。
    pub(crate) workspaces: crate::workspaces::Workspaces,
    /// 新建 pane 时要放进的标签（`NewPane.tab`），放进去就删。
    tab_hints: BTreeMap<String, String>,
    /// 能撤销地关掉的 pane 原来在哪个标签；那个标签没了、撤销时另开的是哪个（同一个标签里的一起回到一个标签）。
    /// 值里带着原来的工作区：别名只在同一个工作区里跟。
    closed_from: BTreeMap<String, (String, Option<crate::workspaces::Key>)>,
    tab_alias: BTreeMap<String, String>,
    /// 目录 → 它所在仓库的根（往上找 `.git` 每次都要读几层目录；网络盘上慢，记下来）。
    /// 「不是仓库」只信 30 秒：之后才 `git init` 的目录过一会儿就认出来。
    repo_roots: BTreeMap<String, (Option<String>, std::time::Instant)>,
    /// 工作区改过、还没存盘。
    ws_dirty: bool,
    ring: VecDeque<StatePatch>,
    ring_cap: usize,
}

/// 「不是仓库」的结论记多久。
const NOT_A_REPO_FOR: std::time::Duration = std::time::Duration::from_secs(30);

/// 查 `cwd` 所在仓库的根，记下来；「不是仓库」过了 [`NOT_A_REPO_FOR`] 再查一次。
fn cached_root(
    cache: &mut BTreeMap<String, (Option<String>, std::time::Instant)>,
    cwd: &str,
    find: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let now = std::time::Instant::now();
    match cache.get(cwd) {
        Some((Some(root), _)) => return Some(root.clone()),
        Some((None, at)) if now.duration_since(*at) < NOT_A_REPO_FOR => return None,
        _ => {}
    }
    let root = find(cwd);
    cache.insert(cwd.to_string(), (root.clone(), now));
    root
}

impl State {
    pub fn new(instance: String, ring_cap: usize) -> State {
        State {
            instance,
            epoch: 0,
            panes: BTreeMap::new(),
            attention: BTreeMap::new(),
            feed: BTreeMap::new(),
            repos: BTreeMap::new(),
            worktrees: BTreeMap::new(),
            workspaces: Default::default(),
            tab_hints: BTreeMap::new(),
            closed_from: BTreeMap::new(),
            tab_alias: BTreeMap::new(),
            repo_roots: BTreeMap::new(),
            ws_dirty: false,
            ring: VecDeque::new(),
            ring_cap: ring_cap.max(1),
        }
    }

    pub fn instance(&self) -> &str {
        &self.instance
    }

    /// worktree 的分支名；不认识、分离头指针为空。
    pub fn branch_of(&self, worktree: &str) -> String {
        let w = self.worktrees.get(worktree);
        w.map(|w| w.branch.clone()).unwrap_or_default()
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn pane(&self, id: &str) -> Option<&PaneRec> {
        self.panes.get(id)
    }

    pub fn panes(&self) -> impl Iterator<Item = &PaneRec> {
        self.panes.values()
    }

    /// 完整 id 或唯一前缀。
    pub fn find(&self, id_or_prefix: &str) -> Result<String, FindError> {
        if self.panes.contains_key(id_or_prefix) {
            return Ok(id_or_prefix.to_string());
        }
        let hits: Vec<String> = self
            .panes
            .keys()
            .filter(|k| !id_or_prefix.is_empty() && k.starts_with(id_or_prefix))
            .cloned()
            .collect();
        match hits.len() {
            0 => Err(FindError::NotFound),
            1 => Ok(hits.into_iter().next().expect("one hit")),
            _ => Err(FindError::Ambiguous(hits)),
        }
    }

    fn commit(&mut self, op: state_op::Op, persist: Persist) -> Change {
        self.commit_ops(vec![op], persist)
    }

    fn commit_ops(&mut self, ops: Vec<state_op::Op>, persist: Persist) -> Change {
        self.epoch += 1;
        let patch = StatePatch {
            epoch: self.epoch,
            ops: ops.into_iter().map(|op| StateOp { op: Some(op) }).collect(),
        };
        if self.ring.len() == self.ring_cap {
            self.ring.pop_front();
        }
        self.ring.push_back(patch.clone());
        Change { patch, persist }
    }

    /// 新建的 pane 要放进哪个标签（在它第一次 `upsert` 之前说）。
    pub fn hint_tab(&mut self, pane: &str, tab: &str) {
        if !tab.is_empty() {
            self.tab_hints.insert(pane.to_string(), tab.to_string());
        }
    }

    /// 新 pane 没起来：要放进哪个标签的那条不要了。
    pub fn drop_hint(&mut self, pane: &str) {
        self.tab_hints.remove(pane);
    }

    /// 这些工作区变了：补丁里的几条，并记下要存盘。
    fn ws_ops(&mut self, changed: Vec<String>) -> Vec<state_op::Op> {
        if !changed.is_empty() {
            self.ws_dirty = true;
        }
        changed
            .iter()
            .map(|id| match self.workspaces.get(id) {
                Some(w) => state_op::Op::UpsertWorkspace(w.clone()),
                None => state_op::Op::RemoveWorkspace(term_proto::msg::RemoveWorkspace {
                    id: id.clone(),
                }),
            })
            .collect()
    }

    /// 工作区命令改完之后发补丁（不改 pane）。
    pub fn workspaces_changed(&mut self, changed: Vec<String>) -> Option<Change> {
        let ops = self.ws_ops(changed);
        (!ops.is_empty()).then(|| self.commit_ops(ops, Persist::None))
    }

    /// 窗口列表变了。
    pub fn windows_changed(&mut self, windows: Vec<term_proto::msg::WindowView>) -> Option<Change> {
        if self.workspaces.windows() == windows.as_slice() {
            return None;
        }
        self.workspaces.set_windows(windows.clone());
        self.ws_dirty = true;
        Some(self.commit(
            state_op::Op::Windows(term_proto::msg::SaveWindows { windows }),
            Persist::None,
        ))
    }

    /// 要存的工作区（改过才有）：带标记头的 protobuf，旧格式的布局数据读到会被丢掉。
    pub fn take_workspaces_blob(&mut self) -> Option<Vec<u8>> {
        if !std::mem::take(&mut self.ws_dirty) {
            return None;
        }
        let mut out = WS_MAGIC.to_vec();
        out.extend(prost::Message::encode_to_vec(&self.workspaces.to_store()));
        Some(out)
    }

    /// 读存着的工作区；没有、旧格式、读不了的都当没有（不兼容旧数据）。
    pub fn load_workspaces(&mut self, blob: &[u8]) {
        let Some(body) = blob.strip_prefix(WS_MAGIC) else {
            if !blob.is_empty() {
                log::info!("workspaces: discarding an old layout record");
                self.ws_dirty = true;
            }
            return;
        };
        match <term_proto::msg::WorkspaceStore as prost::Message>::decode(body) {
            Ok(s) => self.workspaces = crate::workspaces::Workspaces::load(s),
            Err(e) => log::warn!("workspaces: {e}"),
        }
    }

    /// cwd 所在仓库的根，走缓存（往上找 `.git` 在网络盘上慢，别每次都在 daemon 线程上找）。
    pub fn repo_root(&mut self, cwd: &str) -> Option<String> {
        if self.repo_roots.len() > 1024 {
            self.repo_roots.clear();
        }
        cached_root(&mut self.repo_roots, cwd, repo_root)
    }

    /// 恢复出来的 `new` 起来了：在标签里顶替 `old` 的位置。
    pub fn replace_in_tabs(&mut self, old: &str, new: &str) -> Option<Change> {
        let changed = self.workspaces.replace_pane(old, new);
        self.workspaces_changed(changed)
    }

    /// 启动恢复完之后：树里已经不在的 pane 拿掉。
    pub fn prune_workspaces(&mut self) -> Option<Change> {
        let panes = &self.panes;
        let changed = self.workspaces.prune(|p| panes.contains_key(p));
        self.workspaces_changed(changed)
    }

    /// 新 pane 归到哪个工作区。
    fn place(&mut self, rec: &PaneRec) -> Vec<String> {
        let mut tab = self.tab_hints.remove(&rec.id).unwrap_or_default();
        // 撤销关闭：回到原来的标签；它没了就去同一个标签里先回来的那个开的新标签。
        let from = self.closed_from.remove(&rec.id).filter(|_| tab.is_empty());
        if let Some((old, was_in)) = &from {
            // 别名可能一串（中间的标签也没了）：一路跟到底；有环的话最多走表那么长。
            let mut target = old.clone();
            for _ in 0..=self.tab_alias.len() {
                match self.tab_alias.get(&target) {
                    Some(next) if *next != target => target = next.clone(),
                    _ => break,
                }
            }
            let now_in = self.workspaces.key_of_tab(&target);
            if now_in.is_some() && (target == *old || now_in == *was_in) {
                tab = target;
            }
        }
        let from = from.map(|(old, _)| old);
        let key = match self.workspaces.key_of_tab(&tab) {
            Some(k) => k,
            None => {
                let worktree = self
                    .worktrees
                    .get(&rec.worktree)
                    .map(|w| (w.id.clone(), w.path.clone()));
                let root = self.repo_root(&rec.cwd);
                self.workspaces.key_for(
                    worktree.as_ref().map(|(i, p)| (i.as_str(), p.as_str())),
                    &rec.cwd,
                    |_| root.clone(),
                )
            }
        };
        let changed = self.workspaces.add_pane(&rec.id, &key, &tab);
        if let Some(old) = from
            && let Some(now) = self.workspaces.tab_of(&rec.id)
            && now != old
        {
            // 只留最近的几个（撤销是一会儿的事）。
            if self.tab_alias.len() > 256 {
                self.tab_alias.clear();
            }
            self.tab_alias.insert(old, now);
        }
        changed
    }

    /// 与现值相同返回 None（不占 epoch）。
    pub fn upsert(&mut self, rec: PaneRec) -> Option<Change> {
        let persist = match self.panes.get(&rec.id) {
            Some(old) if *old == rec => return None,
            Some(old) if old.durable() == rec.durable() => Persist::None,
            // Chat pane 跟着 daemon 进程走（agent 是它的子进程），重启后没有可接的：不存。
            _ if rec.chat => Persist::None,
            _ => Persist::Save(rec.durable()),
        };
        let proto = rec.to_proto();
        // 第一次出现（新建、恢复、撤销关闭）：放进它工作区的一个标签。已经在树里的（启动时读回来的）不动。
        let fresh = !self.panes.contains_key(&rec.id);
        let changed = if fresh { self.place(&rec) } else { Vec::new() };
        self.panes.insert(rec.id.clone(), rec);
        let mut ops = vec![state_op::Op::UpsertPane(proto)];
        ops.extend(self.ws_ops(changed));
        Some(self.commit_ops(ops, persist))
    }

    /// 关掉、但先留到 `until_ms`（S5d）：对客户端来说没有了，记录还在库里。
    pub fn close(&mut self, id: &str, until_ms: u64) -> Option<(PaneRec, Change)> {
        let rec = self.panes.remove(id)?;
        if let Some(tab) = self.workspaces.tab_of(id) {
            let key = self.workspaces.key_of_tab(&tab);
            self.closed_from.insert(id.to_string(), (tab, key));
        }
        let changed = self.workspaces.remove_pane(id);
        let mut ops = vec![state_op::Op::RemovePane(RemovePane { id: id.to_string() })];
        ops.extend(self.ws_ops(changed));
        let change = self.commit_ops(ops, Persist::Close(id.to_string(), until_ms));
        Some((rec, change))
    }

    pub fn remove(&mut self, id: &str) -> Option<Change> {
        // 能撤销地关掉的到期了：先忘掉它原来在哪个标签（它这时已不在 panes 里）。
        self.closed_from.remove(id);
        self.panes.remove(id)?;
        let changed = self.workspaces.remove_pane(id);
        let mut ops = vec![state_op::Op::RemovePane(RemovePane { id: id.to_string() })];
        ops.extend(self.ws_ops(changed));
        Some(self.commit_ops(ops, Persist::Delete(id.to_string())))
    }

    /// 收件箱的一组变化作为一个补丁（空则 None）。
    pub fn attention(&mut self, changes: Vec<crate::inbox::Change>) -> Option<Change> {
        if changes.is_empty() {
            return None;
        }
        let mut ops = Vec::with_capacity(changes.len());
        for c in changes {
            match c {
                crate::inbox::Change::Upsert(item) => {
                    self.attention.insert(item.id, item.clone());
                    ops.push(state_op::Op::UpsertAttention(item));
                }
                crate::inbox::Change::Remove(id) => {
                    self.attention.remove(&id);
                    ops.push(state_op::Op::RemoveAttention(RemoveAttention { id }));
                }
            }
        }
        Some(self.commit_ops(ops, Persist::None))
    }

    /// 某个工作区的批注 / 回滚变了（S3b）：一个补丁，不进快照。
    pub fn review_changed(&mut self, root: &str) -> Change {
        self.commit_ops(
            vec![state_op::Op::ReviewChanged(ReviewChanged {
                root: root.to_string(),
            })],
            Persist::None,
        )
    }

    /// 「该通知」：一个补丁，不进快照（规格 5.7）。
    pub fn notify(&mut self, ev: NotifyEvent) -> Change {
        self.commit_ops(vec![state_op::Op::Notify(ev)], Persist::None)
    }

    /// Feed 请求的新增与移除作为一个补丁（都空则 None）。
    pub fn feed(&mut self, upserts: Vec<FeedRequest>, removes: Vec<u64>) -> Option<Change> {
        if upserts.is_empty() && removes.is_empty() {
            return None;
        }
        let mut ops = Vec::new();
        for f in upserts {
            self.feed.insert(f.id, f.clone());
            ops.push(state_op::Op::UpsertFeed(f));
        }
        for id in removes {
            self.feed.remove(&id);
            ops.push(state_op::Op::RemoveFeed(RemoveFeed { id }));
        }
        Some(self.commit_ops(ops, Persist::None))
    }

    pub fn repos(&self) -> impl Iterator<Item = &RepoState> {
        self.repos.values()
    }

    pub fn repo(&self, root: &str) -> Option<&RepoState> {
        self.repos.get(root)
    }

    pub fn worktrees(&self) -> impl Iterator<Item = &WorktreeState> {
        self.worktrees.values()
    }

    pub fn worktree(&self, id: &str) -> Option<&WorktreeState> {
        self.worktrees.get(id)
    }

    /// 仓库与 worktree 的一组变化作为一个补丁（与现值相同的不算；都没变则 None）。
    pub fn worktree_ops(&mut self, ops: Vec<WtOp>) -> Option<Change> {
        let mut out = Vec::new();
        for op in ops {
            match op {
                WtOp::Repo(r) => {
                    if self.repos.get(&r.root) != Some(&r) {
                        self.repos.insert(r.root.clone(), r.clone());
                        out.push(state_op::Op::UpsertRepo(r));
                    }
                }
                WtOp::RemoveRepo(root) => {
                    if self.repos.remove(&root).is_some() {
                        out.push(state_op::Op::RemoveRepo(RemoveRepo { root }));
                    }
                }
                WtOp::Worktree(w) => {
                    if self.worktrees.get(&w.id) != Some(&*w) {
                        self.worktrees.insert(w.id.clone(), (*w).clone());
                        out.push(state_op::Op::UpsertWorktree(*w));
                    }
                }
                WtOp::RemoveWorktree(id) => {
                    if self.worktrees.remove(&id).is_some() {
                        out.push(state_op::Op::RemoveWorktree(RemoveWorktree { id }));
                    }
                }
            }
        }
        if out.is_empty() {
            return None;
        }
        Some(self.commit_ops(out, Persist::None))
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            windows: self.workspaces.windows().to_vec(),
            workspaces: self.workspaces.list().to_vec(),
            instance: self.instance.clone(),
            epoch: self.epoch,
            panes: self.panes.values().map(PaneRec::to_proto).collect(),
            attention: self.attention.values().cloned().collect(),
            feed: self.feed.values().cloned().collect(),
            repos: self.repos.values().cloned().collect(),
            worktrees: self.worktrees.values().cloned().collect(),
            layouts: Vec::new(),
        }
    }

    /// 实例相同且环形缓冲覆盖 `resume.epoch + 1 ..= now` 时回放补丁，否则全量快照（docs/03 第 3 节）。
    pub fn catch_up(&self, resume: Option<&Resume>) -> CatchUp {
        let Some(r) = resume.filter(|r| r.instance == self.instance && r.epoch <= self.epoch)
        else {
            return CatchUp::Snapshot(self.snapshot());
        };
        if r.epoch == self.epoch {
            return CatchUp::Patches(Vec::new());
        }
        match self.ring.front() {
            Some(first) if first.epoch <= r.epoch + 1 => CatchUp::Patches(
                self.ring
                    .iter()
                    .filter(|p| p.epoch > r.epoch)
                    .cloned()
                    .collect(),
            ),
            _ => CatchUp::Snapshot(self.snapshot()),
        }
    }
}

/// 存盘的工作区数据的标记头（没有它的是旧的窗口布局，丢掉）。
const WS_MAGIC: &[u8] = b"BWS1";

/// cwd 所在的 git 仓库根（往上找 `.git`）；不在仓库里是 None。
pub(crate) fn repo_root(cwd: &str) -> Option<String> {
    let mut dir = std::path::Path::new(cwd);
    loop {
        if dir.join(".git").exists() {
            return Some(dir.display().to_string());
        }
        dir = dir.parent()?;
    }
}

#[cfg(test)]
mod root_cache_tests {
    use std::collections::BTreeMap;
    use std::time::{Duration, Instant};

    #[test]
    fn a_directory_that_becomes_a_repo_is_noticed() {
        let mut cache = BTreeMap::new();
        assert_eq!(super::cached_root(&mut cache, "/w", |_| None), None);
        // 刚查过：不再去读目录。
        assert_eq!(
            super::cached_root(&mut cache, "/w", |_| panic!("cached")),
            None
        );
        // 过了一会儿（之后 git init 了）：再查一次。
        cache.get_mut("/w").unwrap().1 = Instant::now() - Duration::from_secs(31);
        assert_eq!(
            super::cached_root(&mut cache, "/w", |_| Some("/w".into())),
            Some("/w".into())
        );
        assert_eq!(
            super::cached_root(&mut cache, "/w", |_| panic!("cached")),
            Some("/w".into())
        );
    }
}
