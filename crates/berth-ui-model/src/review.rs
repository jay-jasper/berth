//! 审查窗口的模型（S3b 规格 5.6）：每个窗口一个。输入事件进、请求与重画出；`page()` 给出要画的纯数据。
//! 不碰 IO：请求由应用层发出，响应经 `Input::Reply` 送回来。

use berth_i18n::tr;
use std::collections::HashSet;

use term_proto::msg::{
    AnnotationState, BlameRequest, DiffFileStatus, DiffReply, DiffRequest, HunkRef, ReviewAnnotate,
    ReviewAnnotation, ReviewCancelSend, ReviewEdit, ReviewList, ReviewRemove, ReviewReply,
    ReviewRequest, ReviewResolve, ReviewRevert, ReviewRevertRecord, ReviewScope, ReviewSend,
    ReviewUndo, diff_request, request, response, review_request, review_scope,
};

use crate::diffview::{self, FileView, LineKind};

/// 审查的基准。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BaseChoice {
    /// 本轮（最近一轮）。
    Latest,
    Turn(u64),
    Uncommitted,
    /// 相对仓库的默认分支。
    Branch,
}

/// 输入框 / 批注挂的位置。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Spot {
    File,
    /// 新文件的行号。
    Line(u32),
}

/// 展开着的输入框。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Editing {
    pub path: String,
    pub spot: Spot,
    /// 编辑已有的批注。
    pub id: Option<u64>,
    /// 输入框打开时预填的文字。
    pub seed: String,
}

impl Editing {
    /// 外壳保存输入框文字用的 key（页面重建时据此找回）。
    pub fn key(&self) -> String {
        match (self.id, self.spot) {
            (Some(id), _) => format!("edit#{id}"),
            (None, Spot::File) => format!("{}#file", self.path),
            (None, Spot::Line(n)) => format!("{}#L{n}", self.path),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// 窗口刚打开：拉 diff 与批注。
    Open,
    /// 断线重连之后：重新拉取。
    Reconnected,
    /// daemon 说某个工作区的批注变了。
    Changed {
        root: String,
    },
    Reply {
        req_id: u64,
        result: Result<response::Resp, String>,
    },
    SelectFile(String),
    SetBase(BaseChoice),
    PrevTurn,
    NextTurn,
    Refresh,
    ClickLine {
        path: String,
        new_line: u32,
    },
    AnnotateFile(String),
    EditAnnotation(u64),
    Save(String),
    Cancel,
    Remove(u64),
    Resolve(u64, bool),
    Send,
    CancelSend,
    /// `hunk`：这个文件 diff 里第几块（从 1 开始）。
    Revert {
        path: String,
        hunk: usize,
    },
    Undo,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    Request { req_id: u64, req: request::Req },
    Render,
}

/// 发送按钮的样子。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SendButton {
    /// 「发送给 agent (K)」
    Send(usize),
    /// 「等 agent 空闲后发送…」与「取消」
    Pending,
    /// 没有要发的。
    Nothing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    /// 「本轮 第 3 轮」「第 2 轮」「未提交」「相对 main」
    pub base: String,
    pub can_prev: bool,
    pub can_next: bool,
    /// 默认分支名（「相对 <分支>」按钮）。
    pub branch: String,
    pub send: SendButton,
    pub can_undo: bool,
    /// 标注：diff 的说明与最近一次动作的结果。
    pub notes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileRow {
    pub path: String,
    pub label: String,
    pub selected: bool,
    /// 没被快照收录的文件（灰色、不能点）。
    pub uncaptured: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BodyRow {
    FileTitle {
        path: String,
    },
    HunkTitle {
        /// 从 1 开始。
        index: usize,
        header: String,
        reverted: bool,
    },
    Line {
        key: String,
        old: String,
        new: String,
        sign: char,
        text: String,
        kind: LineKind,
        /// 可以点来批注的行（增行与上下文行）。
        new_line: Option<u32>,
        /// 这一行最后是哪一轮改的：「本轮」「#3」「?」；空 = 回合之外或还不知道。
        turn: String,
    },
    Input {
        key: String,
        seed: String,
    },
    Card {
        id: u64,
        /// 「第 12 行」「第 3–7 行」「整个文件」
        place: String,
        text: String,
        state: String,
        resolved: bool,
    },
    /// 「其他批注」标题。
    Others,
    Snippet(String),
    /// 一行说明（二进制、截断、没拿到 diff）。
    Note(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub header: Header,
    pub files: Vec<FileRow>,
    pub body: Vec<BodyRow>,
}

pub struct ReviewModel {
    pane: String,
    base: BaseChoice,
    diff: Option<DiffReply>,
    views: Vec<FileView>,
    selected: Option<String>,
    annotations: Vec<ReviewAnnotation>,
    reverts: Vec<ReviewRevertRecord>,
    pending: bool,
    root: String,
    default_branch: String,
    /// 最近一次动作的结果或错误。
    notice: String,
    editing: Option<Editing>,
    /// 最近一次「本轮」回复里的轮次（下一轮的上限）。
    latest_turn: u64,
    latest_diff: u64,
    latest_list: u64,
    /// 在途的动作请求；回复总是接受。
    actions: HashSet<u64>,
    /// 成功后要重拉 diff 的动作（回滚、撤销）。
    refetch_after: HashSet<u64>,
    next_id: u64,
    /// 屏幕上这份 diff 是哪个请求的回复。
    shown_diff: u64,
    /// 按轮标注：(哪个 diff 请求、哪个文件, 每一行的轮次)。
    blame: Option<((u64, String), Vec<i64>)>,
    /// 在途的标注请求与它要的是哪个文件。
    blame_asked: Option<(u64, (u64, String))>,
}

fn state_of(a: &ReviewAnnotation) -> AnnotationState {
    AnnotationState::try_from(a.state).unwrap_or(AnnotationState::Draft)
}

/// 批注的起始行（整个文件为 None）。
fn first_line(a: &ReviewAnnotation) -> Option<u32> {
    match a.scope.as_ref().and_then(|s| s.kind.as_ref()) {
        Some(review_scope::Kind::Line(n)) => Some(*n),
        Some(review_scope::Kind::Lines(r)) => Some(r.start),
        _ => None,
    }
}

fn place_of(a: &ReviewAnnotation) -> String {
    match a.scope.as_ref().and_then(|s| s.kind.as_ref()) {
        Some(review_scope::Kind::Line(n)) => tr!("第 {n} 行", n = n),
        Some(review_scope::Kind::Lines(r)) => {
            tr!("第 {start}–{end} 行", start = r.start, end = r.end)
        }
        _ => tr!("整个文件").into(),
    }
}

fn status_letter(status: i32) -> char {
    match DiffFileStatus::try_from(status).unwrap_or(DiffFileStatus::Unspecified) {
        DiffFileStatus::Added => 'A',
        DiffFileStatus::Modified => 'M',
        DiffFileStatus::Deleted => 'D',
        DiffFileStatus::Renamed => 'R',
        DiffFileStatus::TypeChanged => 'T',
        DiffFileStatus::Unspecified => '?',
    }
}

fn reason_text(reason: &str) -> &'static str {
    match reason {
        "secret" => tr!("密钥类"),
        "too_large" => tr!("超过大小上限"),
        "nested_repo" => tr!("嵌套仓库"),
        _ => tr!("未收录"),
    }
}

impl ReviewModel {
    pub fn new(pane: String) -> ReviewModel {
        ReviewModel {
            pane,
            base: BaseChoice::Latest,
            diff: None,
            views: Vec::new(),
            selected: None,
            annotations: Vec::new(),
            reverts: Vec::new(),
            pending: false,
            root: String::new(),
            default_branch: String::new(),
            notice: String::new(),
            editing: None,
            latest_turn: 0,
            latest_diff: 0,
            latest_list: 0,
            actions: HashSet::new(),
            refetch_after: HashSet::new(),
            next_id: 1,
            shown_diff: 0,
            blame: None,
            blame_asked: None,
        }
    }

    pub fn pane(&self) -> &str {
        &self.pane
    }

    /// 改动所在的 worktree 的根（还没取到是空的）。
    pub fn root(&self) -> &str {
        &self.root
    }

    pub fn editing(&self) -> Option<&Editing> {
        self.editing.as_ref()
    }

    fn branch(&self) -> String {
        if self.default_branch.is_empty() {
            "main".into()
        } else {
            self.default_branch.clone()
        }
    }

    fn diff_request(&self) -> DiffRequest {
        let base = match self.base {
            BaseChoice::Latest => diff_request::Base::LatestTurn(true),
            BaseChoice::Turn(n) => diff_request::Base::Turn(n),
            BaseChoice::Uncommitted => diff_request::Base::Uncommitted(true),
            BaseChoice::Branch => diff_request::Base::Reference(self.branch()),
        };
        DiffRequest {
            pane: self.pane.clone(),
            base: Some(base),
            ..Default::default()
        }
    }

    /// 动作（批注、回滚）用的基准：看的是「本轮」时固定成屏幕上的那一轮，
    /// 之后 agent 又跑完一轮也不会作用到新的一轮上（审查 I2）。
    fn action_base(&self) -> DiffRequest {
        let mut r = self.diff_request();
        if self.base == BaseChoice::Latest
            && let Some(d) = self.diff.as_ref().filter(|d| d.turn > 0)
        {
            r.base = Some(diff_request::Base::Turn(d.turn));
        }
        r
    }

    fn id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn fetch_diff(&mut self, out: &mut Vec<Output>) {
        let req_id = self.id();
        self.latest_diff = req_id;
        out.push(Output::Request {
            req_id,
            req: request::Req::Diff(self.diff_request()),
        });
    }

    fn review_req(&self, op: review_request::Op) -> request::Req {
        request::Req::Review(ReviewRequest {
            pane: self.pane.clone(),
            dir: String::new(),
            op: Some(op),
        })
    }

    fn fetch_list(&mut self, out: &mut Vec<Output>) {
        let req_id = self.id();
        self.latest_list = req_id;
        let req = self.review_req(review_request::Op::List(ReviewList {}));
        out.push(Output::Request { req_id, req });
    }

    fn action(&mut self, op: review_request::Op, refetch: bool, out: &mut Vec<Output>) {
        let req_id = self.id();
        self.actions.insert(req_id);
        if refetch {
            self.refetch_after.insert(req_id);
        }
        let req = self.review_req(op);
        out.push(Output::Request { req_id, req });
    }

    /// 当前选中文件的视图。
    fn view(&self, path: &str) -> Option<&FileView> {
        self.views.iter().find(|v| v.path == path)
    }

    /// 输入框在新的 diff 里还有位置吗。
    fn editing_still_fits(&self, e: &Editing) -> bool {
        if self.selected.as_deref() != Some(e.path.as_str()) {
            return false;
        }
        if let Some(id) = e.id {
            return self.annotations.iter().any(|a| a.id == id);
        }
        match e.spot {
            Spot::File => self.diff_has(&e.path),
            Spot::Line(n) => self.view(&e.path).is_some_and(|v| {
                v.hunks
                    .iter()
                    .flat_map(|h| &h.lines)
                    .any(|l| l.new == Some(n) && l.kind != LineKind::Del)
            }),
        }
    }

    fn diff_has(&self, path: &str) -> bool {
        self.diff
            .as_ref()
            .is_some_and(|d| d.files.iter().any(|f| f.path == path))
    }

    fn apply_diff(&mut self, d: DiffReply) {
        self.views = diffview::parse(&d.patch);
        if self.base == BaseChoice::Latest {
            self.latest_turn = d.turn;
        }
        let keep = self
            .selected
            .as_ref()
            .is_some_and(|p| d.files.iter().any(|f| &f.path == p));
        if !keep {
            self.selected = d.files.first().map(|f| f.path.clone());
        }
        self.diff = Some(d);
        if let Some(e) = self.editing.clone()
            && !self.editing_still_fits(&e)
        {
            self.editing = None;
        }
    }

    fn apply_review(&mut self, r: ReviewReply) {
        // 排队的回复（daemon 没碰批注存储）不带工作区根与批注列表：只更新排队状态与消息（审查 I1）。
        if r.root.is_empty() {
            self.pending = r.pending_send;
            if !r.message.is_empty() {
                self.notice = r.message;
            }
            return;
        }
        self.annotations = r.annotations;
        self.reverts = r.reverts;
        self.pending = r.pending_send;
        if !r.root.is_empty() {
            self.root = r.root;
        }
        if !r.default_branch.is_empty() {
            self.default_branch = r.default_branch;
        }
        if !r.message.is_empty() {
            self.notice = r.message;
        }
        if let Some(id) = self.editing.as_ref().and_then(|e| e.id)
            && !self.annotations.iter().any(|a| a.id == id)
        {
            self.editing = None;
        }
    }

    pub fn handle(&mut self, input: Input) -> Vec<Output> {
        let mut out = Vec::new();
        match input {
            Input::Open | Input::Reconnected | Input::Refresh => {
                self.notice.clear();
                self.fetch_diff(&mut out);
                self.fetch_list(&mut out);
            }
            Input::Changed { root } => {
                if !root.is_empty() && root == self.root {
                    self.fetch_list(&mut out);
                }
                return out;
            }
            Input::Reply { req_id, result } => {
                if let Some((_, key)) = self.blame_asked.take_if(|(id, _)| *id == req_id) {
                    // 标不出来（文件太大、旧的 daemon 不认识）就不标；记下来，不再要。
                    let lines = match result {
                        Ok(response::Resp::Blame(b)) => b.lines,
                        _ => Vec::new(),
                    };
                    self.blame = Some((key, lines));
                } else if req_id == self.latest_diff {
                    match result {
                        Ok(response::Resp::Diff(d)) => {
                            self.shown_diff = req_id;
                            self.apply_diff(d);
                        }
                        Ok(_) => self.notice = tr!("意外的响应").into(),
                        Err(e) => {
                            self.notice = e;
                            self.diff = None;
                            self.views.clear();
                        }
                    }
                } else if req_id == self.latest_list || self.actions.remove(&req_id) {
                    let refetch = self.refetch_after.remove(&req_id);
                    match result {
                        Ok(response::Resp::Review(r)) => {
                            self.apply_review(r);
                            if refetch {
                                self.fetch_diff(&mut out);
                            }
                        }
                        Ok(_) => self.notice = tr!("意外的响应").into(),
                        Err(e) => self.notice = e,
                    }
                } else {
                    // 过时的响应（之后又发了同类请求）
                    return out;
                }
            }
            Input::SelectFile(path) => {
                if self.editing.as_ref().is_some_and(|e| e.path != path) {
                    self.editing = None;
                }
                self.selected = Some(path);
            }
            Input::SetBase(b) => {
                self.base = b;
                self.notice.clear();
                self.fetch_diff(&mut out);
            }
            Input::PrevTurn => {
                let n = self.shown_turn();
                if n > 1 {
                    self.base = BaseChoice::Turn(n - 1);
                    self.fetch_diff(&mut out);
                }
            }
            Input::NextTurn => {
                if let BaseChoice::Turn(n) = self.base {
                    self.base = if self.latest_turn > 0 && n + 1 >= self.latest_turn {
                        BaseChoice::Latest
                    } else {
                        BaseChoice::Turn(n + 1)
                    };
                    self.fetch_diff(&mut out);
                }
            }
            Input::ClickLine { path, new_line } => {
                self.editing = Some(Editing {
                    path,
                    spot: Spot::Line(new_line),
                    id: None,
                    seed: String::new(),
                });
            }
            Input::AnnotateFile(path) => {
                self.editing = Some(Editing {
                    path,
                    spot: Spot::File,
                    id: None,
                    seed: String::new(),
                });
            }
            Input::EditAnnotation(id) => {
                if let Some(a) = self.annotations.iter().find(|a| a.id == id) {
                    self.editing = Some(Editing {
                        path: a.path.clone(),
                        spot: first_line(a).map_or(Spot::File, Spot::Line),
                        id: Some(id),
                        seed: a.text.clone(),
                    });
                }
            }
            Input::Save(text) => {
                let Some(e) = self.editing.take() else {
                    return out;
                };
                if text.trim().is_empty() {
                    // 空白 = 取消
                } else if let Some(id) = e.id {
                    self.action(
                        review_request::Op::Edit(ReviewEdit { id, text }),
                        false,
                        &mut out,
                    );
                } else {
                    let kind = match e.spot {
                        Spot::File => review_scope::Kind::File(true),
                        Spot::Line(n) => review_scope::Kind::Line(n),
                    };
                    let op = review_request::Op::Annotate(ReviewAnnotate {
                        path: e.path,
                        scope: Some(ReviewScope { kind: Some(kind) }),
                        text,
                        base: Some(self.action_base()),
                    });
                    self.action(op, false, &mut out);
                }
            }
            Input::Cancel => self.editing = None,
            Input::Remove(id) => {
                self.action(
                    review_request::Op::Remove(ReviewRemove { id }),
                    false,
                    &mut out,
                );
            }
            Input::Resolve(id, resolved) => {
                let op = review_request::Op::Resolve(ReviewResolve { id, resolved });
                self.action(op, false, &mut out);
            }
            Input::Send => {
                let op = review_request::Op::Send(ReviewSend { no_submit: false });
                self.action(op, false, &mut out);
            }
            Input::CancelSend => {
                let op = review_request::Op::CancelSend(ReviewCancelSend {});
                self.action(op, false, &mut out);
            }
            Input::Revert { path, hunk } => {
                // 带上屏幕上这一块的四个数（不按序号）：daemon 那边的 diff 变了就拒绝，
                // 不会撤掉别的块（审查 I2）。
                let Some(h) = self
                    .view(&path)
                    .and_then(|v| v.hunks.get(hunk.wrapping_sub(1)))
                else {
                    return out;
                };
                let op = review_request::Op::Revert(ReviewRevert {
                    base: Some(self.action_base()),
                    hunk: Some(HunkRef {
                        old_start: h.old_start,
                        old_lines: h.old_lines,
                        new_start: h.new_start,
                        new_lines: h.new_lines,
                    }),
                    path,
                    check_only: false,
                    hunk_index: 0,
                });
                self.action(op, true, &mut out);
            }
            Input::Undo => {
                self.action(review_request::Op::Undo(ReviewUndo {}), true, &mut out);
            }
        }
        self.ask_blame(&mut out);
        out.push(Output::Render);
        out
    }

    /// 正在看的文件还没有按轮标注：要一份。看的是哪一轮结束时的 diff，就标那时的样子。
    fn ask_blame(&mut self, out: &mut Vec<Output>) {
        let (Some(d), Some(path)) = (&self.diff, &self.selected) else {
            return;
        };
        // 新的 diff 还在路上：等它到了再要，行号才对得上。
        if self.shown_diff != self.latest_diff {
            return;
        }
        let key = (self.shown_diff, path.clone());
        let known = self.blame.as_ref().is_some_and(|(k, _)| *k == key);
        let asked = self.blame_asked.as_ref().is_some_and(|(_, k)| *k == key);
        if known || asked {
            return;
        }
        // 标屏幕上右边那一版：看某一轮时只算到那一轮。
        let req = request::Req::Blame(BlameRequest {
            pane: self.pane.clone(),
            dir: String::new(),
            path: path.clone(),
            turn: d.turn,
            head: d.head.clone(),
        });
        let req_id = self.id();
        self.blame_asked = Some((req_id, key));
        out.push(Output::Request { req_id, req });
    }

    /// 第 `line` 行（从 1 起）的标注。
    fn turn_label(&self, path: &str, line: Option<u32>) -> String {
        // 只认这份 diff 的：刷新之后旧的标注对不上新的行号。
        let Some(((id, p), lines)) = &self.blame else {
            return String::new();
        };
        let at = line.and_then(|n| usize::try_from(n).ok()?.checked_sub(1));
        let latest = match self.diff.as_ref().map_or(0, |d| d.turn) {
            0 => self.latest_turn,
            n => n,
        };
        let here = p == path && *id == self.shown_diff;
        match at.filter(|_| here).and_then(|i| lines.get(i)) {
            Some(-1) => "?".into(),
            Some(0) | None => String::new(),
            Some(n) if u64::try_from(*n) == Ok(latest) => tr!("本轮").into(),
            Some(n) => format!("#{n}"),
        }
    }

    /// 正在看的是第几轮（0：不是按轮看、或还不知道）。
    fn shown_turn(&self) -> u64 {
        match self.base {
            BaseChoice::Turn(n) => n,
            BaseChoice::Latest => self.diff.as_ref().map_or(0, |d| d.turn),
            _ => 0,
        }
    }

    fn header(&self) -> Header {
        let turn = self.shown_turn();
        let base = match self.base {
            BaseChoice::Latest if turn > 0 => tr!("本轮 第 {turn} 轮", turn = turn),
            BaseChoice::Latest => tr!("本轮").into(),
            BaseChoice::Turn(n) => tr!("第 {n} 轮", n = n),
            BaseChoice::Uncommitted => tr!("未提交").into(),
            BaseChoice::Branch => tr!("相对 {branch}", branch = self.branch()),
        };
        let open = self
            .annotations
            .iter()
            .filter(|a| state_of(a) != AnnotationState::Resolved)
            .count();
        let send = if self.pending {
            SendButton::Pending
        } else if open > 0 {
            SendButton::Send(open)
        } else {
            SendButton::Nothing
        };
        let can_undo = self
            .reverts
            .iter()
            .max_by_key(|r| r.id)
            .is_some_and(|r| !r.undone);
        let mut notes = Vec::new();
        if let Some(d) = &self.diff {
            if !d.base_label.is_empty() {
                notes.push(format!("{} → {}", d.base_label, d.head_label));
            }
            if d.low_precision {
                notes.push(tr!("精度低：这一轮的起止是推断的").into());
            }
            if d.overlaps {
                notes.push(tr!("与另一个 pane 的回合重叠，可能混进了别人的改动").into());
            }
            if d.interrupted {
                notes.push(tr!("这一轮被打断了").into());
            }
            if d.stale {
                notes.push(tr!("基准已失效").into());
            }
            if d.truncated {
                notes.push(tr!("diff 太大，已截断").into());
            }
            if !d.uncaptured.is_empty() {
                notes.push(tr!(
                    "未捕获 {uncaptured_len} 个文件",
                    uncaptured_len = d.uncaptured.len()
                ));
            }
        }
        if !self.notice.is_empty() {
            notes.push(self.notice.clone());
        } else if self.diff.is_none() {
            notes.push(tr!("加载中…").into());
        }
        Header {
            base,
            can_prev: turn > 1,
            can_next: matches!(self.base, BaseChoice::Turn(_)),
            branch: self.branch(),
            send,
            can_undo,
            notes,
        }
    }

    fn files(&self) -> Vec<FileRow> {
        let Some(d) = &self.diff else {
            return Vec::new();
        };
        let mut rows: Vec<FileRow> = d
            .files
            .iter()
            .map(|f| {
                let n = self
                    .annotations
                    .iter()
                    .filter(|a| a.path == f.path && state_of(a) != AnnotationState::Resolved)
                    .count();
                let mut label = format!(
                    "{} {} +{} −{}",
                    status_letter(f.status),
                    f.path,
                    f.insertions,
                    f.deletions
                );
                if n > 0 {
                    label.push_str(&format!(" 💬 {n}"));
                }
                FileRow {
                    path: f.path.clone(),
                    label,
                    selected: self.selected.as_deref() == Some(f.path.as_str()),
                    uncaptured: false,
                }
            })
            .collect();
        rows.extend(d.uncaptured.iter().map(|u| FileRow {
            path: u.path.clone(),
            label: format!("{} — {}", u.path, reason_text(&u.reason)),
            selected: false,
            uncaptured: true,
        }));
        rows
    }

    fn card(&self, a: &ReviewAnnotation, body: &mut Vec<BodyRow>) {
        let state = state_of(a);
        body.push(BodyRow::Card {
            id: a.id,
            place: place_of(a),
            text: a.text.clone(),
            state: match state {
                AnnotationState::Draft => tr!("草稿"),
                AnnotationState::Sent => tr!("已发送"),
                AnnotationState::Resolved => tr!("已解决"),
            }
            .into(),
            resolved: state == AnnotationState::Resolved,
        });
        if let Some(e) = &self.editing
            && e.id == Some(a.id)
        {
            body.push(BodyRow::Input {
                key: e.key(),
                seed: e.seed.clone(),
            });
        }
    }

    fn new_input(&self, path: &str, spot: Spot, body: &mut Vec<BodyRow>) {
        if let Some(e) = &self.editing
            && e.id.is_none()
            && e.path == path
            && e.spot == spot
        {
            body.push(BodyRow::Input {
                key: e.key(),
                seed: e.seed.clone(),
            });
        }
    }

    fn body(&self) -> Vec<BodyRow> {
        let Some(path) = self.selected.clone() else {
            return Vec::new();
        };
        let mut body = vec![BodyRow::FileTitle { path: path.clone() }];
        let mine: Vec<&ReviewAnnotation> =
            self.annotations.iter().filter(|a| a.path == path).collect();
        self.new_input(&path, Spot::File, &mut body);
        for a in mine.iter().filter(|a| first_line(a).is_none()) {
            self.card(a, &mut body);
        }
        let mut placed: HashSet<u64> = mine
            .iter()
            .filter(|a| first_line(a).is_none())
            .map(|a| a.id)
            .collect();
        let binary = self
            .diff
            .as_ref()
            .and_then(|d| d.files.iter().find(|f| f.path == path))
            .is_some_and(|f| f.binary);
        match self.view(&path) {
            _ if binary => body.push(BodyRow::Note(tr!("二进制文件").into())),
            None => body.push(BodyRow::Note(
                tr!("这个文件的 diff 没有拿到（可能被截断），用 `berth diff` 查看").into(),
            )),
            Some(v) => {
                for (hi, h) in v.hunks.iter().enumerate() {
                    let reverted = self.reverts.iter().any(|r| {
                        !r.undone
                            && r.path == path
                            && r.hunk.is_some_and(|k| {
                                (k.old_start, k.old_lines, k.new_start, k.new_lines)
                                    == (h.old_start, h.old_lines, h.new_start, h.new_lines)
                            })
                    });
                    body.push(BodyRow::HunkTitle {
                        index: hi + 1,
                        header: h.header.clone(),
                        reverted,
                    });
                    for (li, l) in h.lines.iter().enumerate() {
                        let sign = match l.kind {
                            LineKind::Add => '+',
                            LineKind::Del => '-',
                            LineKind::Ctx => ' ',
                            LineKind::NoNewline => '\\',
                        };
                        let clickable = match l.kind {
                            LineKind::Add | LineKind::Ctx => l.new,
                            _ => None,
                        };
                        body.push(BodyRow::Line {
                            key: format!("{path}#{hi}:{li}"),
                            old: l.old.map(|n| n.to_string()).unwrap_or_default(),
                            new: l.new.map(|n| n.to_string()).unwrap_or_default(),
                            sign,
                            text: l.text.clone(),
                            kind: l.kind,
                            new_line: clickable,
                            turn: match l.kind {
                                LineKind::Add | LineKind::Ctx => self.turn_label(&path, l.new),
                                _ => String::new(),
                            },
                        });
                        if let Some(n) = clickable {
                            for a in mine.iter().filter(|a| first_line(a) == Some(n)) {
                                if placed.insert(a.id) {
                                    self.card(a, &mut body);
                                }
                            }
                            self.new_input(&path, Spot::Line(n), &mut body);
                        }
                    }
                }
                if v.hidden > 0 {
                    body.push(BodyRow::Note(tr!(
                        "还有 {hidden} 行没显示，用 `berth diff` 查看",
                        hidden = v.hidden
                    )));
                }
            }
        }
        let others: Vec<&&ReviewAnnotation> =
            mine.iter().filter(|a| !placed.contains(&a.id)).collect();
        if !others.is_empty() {
            body.push(BodyRow::Others);
            for a in others {
                self.card(a, &mut body);
                if !a.snippet.is_empty() {
                    body.push(BodyRow::Snippet(a.snippet.clone()));
                }
            }
        }
        body
    }

    pub fn page(&self) -> Page {
        Page {
            header: self.header(),
            files: self.files(),
            body: self.body(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use term_proto::msg::{BlameReply, DiffFile, LineRange, UncapturedFile};

    const PATCH: &str = "\
diff --git a/a.txt b/a.txt
--- a/a.txt
+++ b/a.txt
@@ -1,3 +1,3 @@
 one
-two
+TWO
 three
diff --git a/b.txt b/b.txt
--- a/b.txt
+++ b/b.txt
@@ -5,1 +5,2 @@
 five
+six
";

    fn diff_reply(turn: u64) -> DiffReply {
        DiffReply {
            base_label: "第 1 轮开始".into(),
            head_label: "第 1 轮结束".into(),
            files: vec![
                DiffFile {
                    path: "a.txt".into(),
                    status: DiffFileStatus::Modified as i32,
                    insertions: 1,
                    deletions: 1,
                    ..Default::default()
                },
                DiffFile {
                    path: "b.txt".into(),
                    status: DiffFileStatus::Modified as i32,
                    insertions: 1,
                    ..Default::default()
                },
            ],
            patch: PATCH.into(),
            turn,
            ..Default::default()
        }
    }

    fn ann(
        id: u64,
        path: &str,
        kind: review_scope::Kind,
        state: AnnotationState,
    ) -> ReviewAnnotation {
        ReviewAnnotation {
            id,
            path: path.into(),
            scope: Some(ReviewScope { kind: Some(kind) }),
            text: format!("note {id}"),
            snippet: format!("snip {id}"),
            state: state as i32,
            ..Default::default()
        }
    }

    fn reqs(out: &[Output]) -> Vec<(u64, request::Req)> {
        out.iter()
            .filter_map(|o| match o {
                Output::Request { req_id, req } => Some((*req_id, req.clone())),
                Output::Render => None,
            })
            .collect()
    }

    /// 打开窗口并喂给它 diff 与批注。
    fn opened(anns: Vec<ReviewAnnotation>) -> ReviewModel {
        let mut m = ReviewModel::new("p1".into());
        let r = reqs(&m.handle(Input::Open));
        m.handle(Input::Reply {
            req_id: r[0].0,
            result: Ok(response::Resp::Diff(diff_reply(3))),
        });
        m.handle(Input::Reply {
            req_id: r[1].0,
            result: Ok(response::Resp::Review(ReviewReply {
                annotations: anns,
                root: "/r".into(),
                default_branch: "trunk".into(),
                ..Default::default()
            })),
        });
        m
    }

    fn review_op(req: &request::Req) -> &review_request::Op {
        match req {
            request::Req::Review(r) => r.op.as_ref().unwrap(),
            other => panic!("not a review request: {other:?}"),
        }
    }

    /// 看一个文件就要它每一行的轮次，画在行号旁边；换文件再要，同一个文件不重复要。
    #[test]
    fn lines_show_which_turn_wrote_them() {
        let mut m = ReviewModel::new("p1".into());
        let r = reqs(&m.handle(Input::Open));
        let mut d = diff_reply(3);
        d.head = "c0ffee".into();
        let out = reqs(&m.handle(Input::Reply {
            req_id: r[0].0,
            result: Ok(response::Resp::Diff(d)),
        }));
        let (id, b) = match &out[..] {
            [(id, request::Req::Blame(b))] => (*id, b.clone()),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            (b.path.as_str(), b.turn, b.head.as_str()),
            ("a.txt", 3, "c0ffee")
        );
        assert!(reqs(&m.handle(Input::SelectFile("a.txt".into()))).is_empty());
        m.handle(Input::Reply {
            req_id: id,
            result: Ok(response::Resp::Blame(BlameReply {
                lines: vec![0, 3, -1],
            })),
        });
        let turns: Vec<String> = m
            .page()
            .body
            .into_iter()
            .filter_map(|r| match r {
                BodyRow::Line { turn, sign, .. } if sign != '-' => Some(turn),
                _ => None,
            })
            .collect();
        assert_eq!(turns, ["", "本轮", "?"]);
        let out = reqs(&m.handle(Input::SelectFile("b.txt".into())));
        let id = match &out[..] {
            [(id, request::Req::Blame(b))] if b.path == "b.txt" => *id,
            other => panic!("{other:?}"),
        };
        // 标不出来（旧的 daemon）：不再要，也不画旧的。
        let out = reqs(&m.handle(Input::Reply {
            req_id: id,
            result: Err("unknown request".into()),
        }));
        assert!(out.is_empty(), "{out:?}");
        assert!(reqs(&m.handle(Input::SelectFile("b.txt".into()))).is_empty());
        // 刷新之后、新的 diff 到之前，不画上一份的标注。
        m.handle(Input::SelectFile("a.txt".into()));
        let r = reqs(&m.handle(Input::Refresh));
        let lines = |m: &ReviewModel| -> Vec<String> {
            let rows = m.page().body.into_iter();
            rows.filter_map(|r| match r {
                BodyRow::Line { turn, .. } => Some(turn),
                _ => None,
            })
            .filter(|t| !t.is_empty())
            .collect()
        };
        assert!(lines(&m).is_empty());
        assert!(!r.is_empty());
    }

    #[test]
    fn open_fetches_diff_and_annotations() {
        let mut m = ReviewModel::new("p1".into());
        let r = reqs(&m.handle(Input::Open));
        assert_eq!(r.len(), 2);
        match &r[0].1 {
            request::Req::Diff(d) => {
                assert_eq!(d.pane, "p1");
                assert_eq!(d.base, Some(diff_request::Base::LatestTurn(true)));
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(review_op(&r[1].1), review_request::Op::List(_)));
    }

    #[test]
    fn stale_responses_are_dropped() {
        let mut m = ReviewModel::new("p1".into());
        let first = reqs(&m.handle(Input::Open));
        let second = reqs(&m.handle(Input::SetBase(BaseChoice::Uncommitted)));
        // 旧的 diff 响应晚到：丢弃
        let out = m.handle(Input::Reply {
            req_id: first[0].0,
            result: Ok(response::Resp::Diff(diff_reply(1))),
        });
        assert!(out.is_empty());
        assert!(m.page().files.is_empty());
        m.handle(Input::Reply {
            req_id: second[0].0,
            result: Ok(response::Resp::Diff(diff_reply(0))),
        });
        assert_eq!(m.page().files.len(), 2);
        assert_eq!(m.page().header.base, "未提交");
    }

    #[test]
    fn selection_defaults_to_first_and_is_kept() {
        let mut m = opened(vec![]);
        assert!(m.page().files[0].selected);
        m.handle(Input::SelectFile("b.txt".into()));
        let r = reqs(&m.handle(Input::Refresh));
        m.handle(Input::Reply {
            req_id: r[0].0,
            result: Ok(response::Resp::Diff(diff_reply(3))),
        });
        assert!(m.page().files[1].selected, "b.txt stays selected");
        // 文件不在新 diff 里：回到第一个
        let mut d = diff_reply(3);
        d.files.remove(1);
        let r = reqs(&m.handle(Input::Refresh));
        m.handle(Input::Reply {
            req_id: r[0].0,
            result: Ok(response::Resp::Diff(d)),
        });
        assert!(m.page().files[0].selected);
    }

    #[test]
    fn annotations_are_placed_on_lines_file_or_others() {
        let m = opened(vec![
            ann(
                1,
                "a.txt",
                review_scope::Kind::Line(2),
                AnnotationState::Draft,
            ),
            ann(
                2,
                "a.txt",
                review_scope::Kind::File(true),
                AnnotationState::Sent,
            ),
            ann(
                3,
                "a.txt",
                review_scope::Kind::Line(40),
                AnnotationState::Draft,
            ),
            ann(
                4,
                "a.txt",
                review_scope::Kind::Lines(LineRange { start: 3, end: 9 }),
                AnnotationState::Resolved,
            ),
            ann(
                5,
                "b.txt",
                review_scope::Kind::Line(6),
                AnnotationState::Draft,
            ),
        ]);
        let body = m.page().body;
        let pos = |id: u64| {
            body.iter()
                .position(|r| matches!(r, BodyRow::Card { id: i, .. } if *i == id))
        };
        let line_pos = |n: &str| {
            body.iter()
                .position(|r| matches!(r, BodyRow::Line { new, kind, .. } if new == n && *kind != LineKind::Del))
                .unwrap()
        };
        // 整个文件的在文件标题下
        assert_eq!(pos(2), Some(1));
        assert_eq!(pos(1), Some(line_pos("2") + 1));
        assert_eq!(pos(4), Some(line_pos("3") + 1));
        // 不在可见行里的进「其他批注」，附代码片段
        let others = body.iter().position(|r| *r == BodyRow::Others).unwrap();
        assert_eq!(pos(3), Some(others + 1));
        assert_eq!(body[others + 2], BodyRow::Snippet("snip 3".into()));
        // 别的文件的批注不显示
        assert_eq!(pos(5), None);
        // 文件列表的计数不含已解决
        let files = m.page().files;
        assert!(files[0].label.ends_with("💬 3"), "{}", files[0].label);
        assert!(files[1].label.ends_with("💬 1"), "{}", files[1].label);
    }

    #[test]
    fn annotations_beyond_the_cap_go_to_others() {
        let mut big = String::from(
            "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -0,0 +1,2500 @@\n",
        );
        for i in 0..2500 {
            big.push_str(&format!("+{i}\n"));
        }
        let mut m = ReviewModel::new("p".into());
        let r = reqs(&m.handle(Input::Open));
        let mut d = diff_reply(1);
        d.patch = big;
        d.files.truncate(1);
        m.handle(Input::Reply {
            req_id: r[0].0,
            result: Ok(response::Resp::Diff(d)),
        });
        m.handle(Input::Reply {
            req_id: r[1].0,
            result: Ok(response::Resp::Review(ReviewReply {
                annotations: vec![ann(
                    1,
                    "a.txt",
                    review_scope::Kind::Line(2400),
                    AnnotationState::Draft,
                )],
                root: "/r".into(),
                ..Default::default()
            })),
        });
        let body = m.page().body;
        assert!(body.contains(&BodyRow::Note(
            "还有 501 行没显示，用 `berth diff` 查看".into()
        )));
        let others = body.iter().position(|r| *r == BodyRow::Others).unwrap();
        assert!(matches!(body[others + 1], BodyRow::Card { id: 1, .. }));
    }

    #[test]
    fn only_lines_with_a_new_number_take_an_input() {
        let mut m = opened(vec![]);
        m.handle(Input::ClickLine {
            path: "a.txt".into(),
            new_line: 2,
        });
        let body = m.page().body;
        let input = body
            .iter()
            .position(|r| matches!(r, BodyRow::Input { key, .. } if key == "a.txt#L2"))
            .unwrap();
        assert!(matches!(&body[input - 1], BodyRow::Line { sign: '+', .. }));
        // 删行不能点：页面里删行没有 new_line
        assert!(body.iter().any(|r| matches!(
            r,
            BodyRow::Line {
                sign: '-',
                new_line: None,
                ..
            }
        )));
    }

    #[test]
    fn save_sends_annotate_with_the_current_base_and_closes_the_input() {
        let mut m = opened(vec![]);
        m.handle(Input::SetBase(BaseChoice::Uncommitted));
        m.handle(Input::ClickLine {
            path: "a.txt".into(),
            new_line: 3,
        });
        let r = reqs(&m.handle(Input::Save("fix this".into())));
        match review_op(&r[0].1) {
            review_request::Op::Annotate(a) => {
                assert_eq!(a.path, "a.txt");
                assert_eq!(a.text, "fix this");
                assert_eq!(
                    a.scope.as_ref().unwrap().kind,
                    Some(review_scope::Kind::Line(3))
                );
                assert_eq!(
                    a.base.as_ref().unwrap().base,
                    Some(diff_request::Base::Uncommitted(true))
                );
            }
            other => panic!("{other:?}"),
        }
        assert!(m.editing().is_none());
        // 空白 = 取消，不发请求
        m.handle(Input::AnnotateFile("a.txt".into()));
        assert!(reqs(&m.handle(Input::Save("  ".into()))).is_empty());
        assert!(m.editing().is_none());
    }

    #[test]
    fn edit_prefills_and_sends_edit() {
        let mut m = opened(vec![ann(
            7,
            "a.txt",
            review_scope::Kind::Line(2),
            AnnotationState::Sent,
        )]);
        m.handle(Input::EditAnnotation(7));
        let body = m.page().body;
        let card = body
            .iter()
            .position(|r| matches!(r, BodyRow::Card { id: 7, .. }))
            .unwrap();
        assert_eq!(
            body[card + 1],
            BodyRow::Input {
                key: "edit#7".into(),
                seed: "note 7".into()
            }
        );
        let r = reqs(&m.handle(Input::Save("better".into())));
        assert!(
            matches!(review_op(&r[0].1), review_request::Op::Edit(e) if e.id == 7 && e.text == "better")
        );
    }

    #[test]
    fn input_survives_a_refetch_when_its_line_is_still_there() {
        let mut m = opened(vec![]);
        m.handle(Input::ClickLine {
            path: "a.txt".into(),
            new_line: 2,
        });
        // ReviewChanged（另一个客户端加了批注）：只拉批注，输入框不动
        let r = reqs(&m.handle(Input::Changed { root: "/r".into() }));
        assert_eq!(r.len(), 1);
        m.handle(Input::Reply {
            req_id: r[0].0,
            result: Ok(response::Resp::Review(ReviewReply {
                annotations: vec![ann(
                    9,
                    "a.txt",
                    review_scope::Kind::Line(1),
                    AnnotationState::Draft,
                )],
                ..Default::default()
            })),
        });
        assert_eq!(m.editing().map(Editing::key), Some("a.txt#L2".into()));
        // 切基准：新 diff 里还有这一行 → 保留
        let r = reqs(&m.handle(Input::SetBase(BaseChoice::Uncommitted)));
        m.handle(Input::Reply {
            req_id: r[0].0,
            result: Ok(response::Resp::Diff(diff_reply(0))),
        });
        assert!(m.editing().is_some());
        // 新 diff 里没有这一行 → 关掉
        let mut d = diff_reply(0);
        d.patch = PATCH.replace("+TWO", "-TWO").replace(" three", "-three");
        let r = reqs(&m.handle(Input::SetBase(BaseChoice::Branch)));
        m.handle(Input::Reply {
            req_id: r[0].0,
            result: Ok(response::Resp::Diff(d)),
        });
        assert!(m.editing().is_none());
    }

    #[test]
    fn changed_only_for_this_worktree() {
        let mut m = opened(vec![]);
        assert!(
            m.handle(Input::Changed {
                root: "/other".into()
            })
            .is_empty()
        );
        let r = reqs(&m.handle(Input::Reconnected));
        assert_eq!(r.len(), 2, "reconnect refetches both");
    }

    #[test]
    fn send_button_counts_and_pending() {
        let mut m = opened(vec![
            ann(
                1,
                "a.txt",
                review_scope::Kind::Line(2),
                AnnotationState::Draft,
            ),
            ann(
                2,
                "a.txt",
                review_scope::Kind::Line(3),
                AnnotationState::Sent,
            ),
            ann(
                3,
                "a.txt",
                review_scope::Kind::Line(1),
                AnnotationState::Resolved,
            ),
        ]);
        assert_eq!(m.page().header.send, SendButton::Send(2));
        let r = reqs(&m.handle(Input::Send));
        assert!(matches!(review_op(&r[0].1), review_request::Op::Send(s) if !s.no_submit));
        m.handle(Input::Reply {
            req_id: r[0].0,
            result: Ok(response::Resp::Review(ReviewReply {
                pending_send: true,
                message: "已排队，等 agent 空闲后发送".into(),
                ..Default::default()
            })),
        });
        let h = m.page().header;
        assert_eq!(h.send, SendButton::Pending);
        assert_eq!(h.notes.last().unwrap(), "已排队，等 agent 空闲后发送");
        // 被拒：原因进标注行
        let r = reqs(&m.handle(Input::CancelSend));
        m.handle(Input::Reply {
            req_id: r[0].0,
            result: Err("pane 已经不在了".into()),
        });
        assert_eq!(m.page().header.notes.last().unwrap(), "pane 已经不在了");
    }

    #[test]
    fn revert_uses_the_hunk_index_and_refetches_the_diff() {
        let mut m = opened(vec![]);
        let r = reqs(&m.handle(Input::Revert {
            path: "a.txt".into(),
            hunk: 1,
        }));
        match review_op(&r[0].1) {
            review_request::Op::Revert(v) => {
                assert_eq!(v.path, "a.txt");
                assert_eq!(v.hunk_index, 0);
                assert_eq!(
                    v.hunk,
                    Some(HunkRef {
                        old_start: 1,
                        old_lines: 3,
                        new_start: 1,
                        new_lines: 3
                    })
                );
                // 看的是「本轮 第 3 轮」：固定成第 3 轮
                assert_eq!(
                    v.base.as_ref().unwrap().base,
                    Some(diff_request::Base::Turn(3))
                );
            }
            other => panic!("{other:?}"),
        }
        let out = m.handle(Input::Reply {
            req_id: r[0].0,
            result: Ok(response::Resp::Review(ReviewReply {
                reverts: vec![ReviewRevertRecord {
                    id: 1,
                    path: "a.txt".into(),
                    hunk: Some(HunkRef {
                        old_start: 1,
                        old_lines: 3,
                        new_start: 1,
                        new_lines: 3,
                    }),
                    ..Default::default()
                }],
                message: "已回滚".into(),
                root: "/r".into(),
                ..Default::default()
            })),
        });
        assert!(
            matches!(reqs(&out)[0].1, request::Req::Diff(_)),
            "refetch after revert"
        );
        let page = m.page();
        assert!(page.header.can_undo);
        assert!(page.body.contains(&BodyRow::HunkTitle {
            index: 1,
            header: "@@ -1,3 +1,3 @@".into(),
            reverted: true
        }));
        // 失败的回滚不重拉
        let r = reqs(&m.handle(Input::Undo));
        let out = m.handle(Input::Reply {
            req_id: r[0].0,
            result: Err("回滚之后这个文件又改过了，不能撤销".into()),
        });
        assert!(reqs(&out).is_empty());
    }

    #[test]
    fn turn_navigation_bounds() {
        let mut m = opened(vec![]);
        let h = m.page().header;
        assert_eq!(h.base, "本轮 第 3 轮");
        assert!(h.can_prev && !h.can_next);
        let r = reqs(&m.handle(Input::PrevTurn));
        assert!(
            matches!(&r[0].1, request::Req::Diff(d) if d.base == Some(diff_request::Base::Turn(2)))
        );
        m.handle(Input::Reply {
            req_id: r[0].0,
            result: Ok(response::Resp::Diff(diff_reply(2))),
        });
        assert!(m.page().header.can_next);
        // 第 2 轮的下一轮就是最新的第 3 轮：回到「本轮」
        let r = reqs(&m.handle(Input::NextTurn));
        assert!(
            matches!(&r[0].1, request::Req::Diff(d) if d.base == Some(diff_request::Base::LatestTurn(true)))
        );
        // 第 1 轮不能再往前
        m.handle(Input::SetBase(BaseChoice::Turn(1)));
        assert!(!m.page().header.can_prev);
        assert!(reqs(&m.handle(Input::PrevTurn)).is_empty());
    }

    #[test]
    fn branch_base_uses_the_default_branch() {
        let mut m = opened(vec![]);
        let r = reqs(&m.handle(Input::SetBase(BaseChoice::Branch)));
        assert!(
            matches!(&r[0].1, request::Req::Diff(d) if d.base == Some(diff_request::Base::Reference("trunk".into())))
        );
        assert_eq!(m.page().header.base, "相对 trunk");
        // 还不知道默认分支时用 main
        let mut fresh = ReviewModel::new("p".into());
        let r = reqs(&fresh.handle(Input::SetBase(BaseChoice::Branch)));
        assert!(
            matches!(&r[0].1, request::Req::Diff(d) if d.base == Some(diff_request::Base::Reference("main".into())))
        );
    }

    #[test]
    fn notes_and_uncaptured_rows() {
        let mut m = ReviewModel::new("p".into());
        let r = reqs(&m.handle(Input::Open));
        let mut d = diff_reply(1);
        d.low_precision = true;
        d.truncated = true;
        d.files[1].binary = true;
        d.uncaptured = vec![UncapturedFile {
            path: ".env".into(),
            reason: "secret".into(),
            size: 3,
        }];
        m.handle(Input::Reply {
            req_id: r[0].0,
            result: Ok(response::Resp::Diff(d)),
        });
        let page = m.page();
        assert!(page.header.notes.iter().any(|n| n.starts_with("精度低")));
        assert!(page.header.notes.iter().any(|n| n == "未捕获 1 个文件"));
        let last = page.files.last().unwrap();
        assert!(last.uncaptured);
        assert_eq!(last.label, ".env — 密钥类");
        m.handle(Input::SelectFile("b.txt".into()));
        assert!(m.page().body.contains(&BodyRow::Note("二进制文件".into())));
    }

    #[test]
    fn queued_send_keeps_the_cards() {
        let mut m = opened(vec![ann(
            1,
            "a.txt",
            review_scope::Kind::Line(2),
            AnnotationState::Draft,
        )]);
        let r = reqs(&m.handle(Input::Send));
        // 排队的回复没有 root、没有批注
        m.handle(Input::Reply {
            req_id: r[0].0,
            result: Ok(response::Resp::Review(ReviewReply {
                pending_send: true,
                message: "已排队，等 agent 空闲后发送".into(),
                ..Default::default()
            })),
        });
        let page = m.page();
        assert_eq!(page.header.send, SendButton::Pending);
        assert!(
            page.body
                .iter()
                .any(|r| matches!(r, BodyRow::Card { id: 1, .. }))
        );
    }

    #[test]
    fn refresh_clears_an_old_error_and_loading_is_shown() {
        let mut m = ReviewModel::new("p".into());
        m.handle(Input::Open);
        assert!(m.page().header.notes.contains(&"加载中…".to_string()));
        let r = reqs(&m.handle(Input::Refresh));
        m.handle(Input::Reply {
            req_id: r[0].0,
            result: Err("连不上 daemon：x".into()),
        });
        assert_eq!(m.page().header.notes.last().unwrap(), "连不上 daemon：x");
        m.handle(Input::Reconnected);
        assert!(
            !m.page()
                .header
                .notes
                .iter()
                .any(|n| n.starts_with("连不上"))
        );
    }
}
