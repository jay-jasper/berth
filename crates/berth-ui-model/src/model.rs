//! 应用状态：连接、pane 列表镜像、窗口的选中与未读（S1b 规格 5.4；计划 2 Global Constraints）。
//! `handle` 吃一个事件、吐要做的事；不碰 IO，窗口层（计划 3）负责把效果落地。

use berth_i18n::tr;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::Duration;

use term_core::selection::Span;
use term_core::width::is_wide;
use term_core::{CellWidth, Color, RenderCell, RenderGrid};
use term_proto::frame_msg::Frame;
use term_proto::msg::{
    AgentBlockedKind, AgentState, AnswerFeed, AttentionItem, ClipboardWrite, ClosePane,
    CommandEnvelope, CommandFetch, CommandInfo, CommandWhich, FeedAnswer, FeedDecision,
    FeedRequest, FindHits, HistoryRows, ImagePlacement, KeyInput, MarkRead, MarkSeen, MouseInput,
    NamedKey, NewPane, OpenUrl, PaneActivity, PaneInput, PaneResize, PaneState, PaneStatus,
    RepoState, Restore, ScreenDelta, ScreenSnapshot, SetFocus, SetTitle, SleepPane, Snapshot,
    StatePatch, StatusSource, Subscribe, TextData, TextFetch, ThemeColors, ToggleBookmark,
    UndoClose, WakePane, WorktreeState, command_envelope, delta_op, pane_input, state_op,
};

use crate::find::{Find, Scope};
use crate::links::{Hit, link_at, origin_len, shown};
use crate::mirror::{Applied, ScreenMirror};
use crate::selection::{Selection, Unit};

/// 翻看时底下又有了输出：画在右下角，点它回到底部。
fn new_output() -> &'static str {
    berth_i18n::tr!(" ↓ 有新输出 ")
}

/// 重连退避的起点与上限（S1b 规格 5.4）。
const BACKOFF_START: Duration = Duration::from_millis(100);
const BACKOFF_MAX: Duration = Duration::from_secs(2);

/// daemon 推来的屏幕帧。
#[derive(Clone, Debug, PartialEq)]
pub enum ScreenFrameIn {
    Snapshot(ScreenSnapshot),
    Delta(ScreenDelta),
}

pub type WindowId = u64;

/// 程序写系统剪贴板（OSC 52）时怎么办。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProgramClipboard {
    #[default]
    Allow,
    Ask,
    Deny,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointer {
    /// `clicks`：连着第几下（2 选词，3 选行）；`block`：按着 Alt，选矩形。
    Press {
        clicks: u8,
        block: bool,
    },
    Drag,
    Release,
}

/// 恢复关掉的 pane 按什么（写在提示里；真正的快捷键在 `berth-app`）。
const UNDO_KEYS: &str = if cfg!(target_os = "macos") {
    "Cmd+Shift+T"
} else {
    "Ctrl+Shift+Z"
};

/// 要来的一段文字拿去做什么（不写 = 复制选区）。
#[derive(Debug)]
enum Label {
    /// 复制一条命令的输出：提示里怎么叫它。
    Output(String),
    /// Compose 的 `@选中` / `@输出`：取到了交回这个占位（ADE F1）。
    Compose(String),
    /// 交给 agent。
    HandOff(Box<HandOff>),
}

#[derive(Debug)]
struct HandOff {
    target: String,
    /// 还有几个可以交的。
    others: usize,
    dir: String,
    command: String,
    exit: Option<i32>,
    running: bool,
    skipped: u64,
}

/// 提示里的命令最多写多少个字。
const MAX_LABEL: usize = 30;

/// 翻看历史往哪走。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollBy {
    /// 往上（更旧）几行；负的是往下。
    Lines(i64),
    /// 往上半屏；往下是 `HalfPageDown`。
    HalfPageUp,
    HalfPageDown,
    Top,
    Bottom,
    /// 这个绝对行号放在画面第一行。
    To(u64),
}

/// 按命令走的快捷键（S5c）。
/// 画面上的一个命令块：从第 `top` 行到第 `end` 行之前。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockSpan {
    pub top: u16,
    pub end: u16,
    pub state: BlockState,
    /// 画面最上面接着上一条的输出（顶上不画分隔线）。
    pub continues: bool,
    /// 跳到 / 右键选中的那一块。
    pub current: bool,
    /// 退出码（结束了的）。
    pub exit: Option<i32>,
    /// 跑了多久（毫秒，结束了的）。
    pub duration_ms: Option<u64>,
    /// 鼠标在这一块上（用时悬停才写）。
    pub hovered: bool,
    /// agent 写的命令。
    pub agent: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockState {
    Done,
    Failed,
    Running,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CommandKey {
    /// 跳到上一条、下一条。
    Previous,
    Next,
    /// 复制输出；再按一次复制命令本身。
    CopyOutput,
    /// 交给同一个 worktree 里的 agent（S6a）。
    HandOff,
    /// 画面顶上那条（不是用户按的键）。
    Sticky,
    /// 打开查找时问能只在哪条命令里找（不是用户按的键）。
    FindScope,
    /// Compose 的 `@输出`：要上一条命令的输出（不是用户按的键）。
    ComposeOutput,
    /// 命令块的右键菜单：复制命令本身、再执行一次（终端像 Mac 的 spec B7）。
    CopyCommand,
    Rerun,
}

impl CommandKey {
    /// 用户按的键：没答之前别的键不算。
    fn pressed(self) -> bool {
        !matches!(
            self,
            CommandKey::Sticky | CommandKey::FindScope | CommandKey::ComposeOutput
        )
    }
}

/// 查找框里的开关（过滤规格 3.1）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindOption {
    Regex,
    /// 只看匹配的行。
    List,
    /// 只在这条命令里。
    Scope,
}

/// 查找的弹层该写什么。
#[derive(Clone, Debug, PartialEq)]
pub struct FindView {
    /// 第几次打开的：换了就是新的输入框。
    pub id: u64,
    pub text: String,
    pub status: String,
    pub regex: bool,
    pub list: bool,
    /// (命令怎么写, 开没开)；没有命令边界时没有这一项。
    pub scope: Option<(String, bool)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnState {
    Connecting,
    Connected,
    Disconnected,
    /// 连不上、再试也一样（认证失败、远端没装 Berth、版本不对）：不再自己重试（S6e）。
    Stopped,
}

/// pane 里 agent 的状态（S2a；daemon 仲裁后的结果）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentView {
    pub state: AgentState,
    pub kind: Option<AgentBlockedKind>,
    pub msg: String,
    pub app: String,
    pub source: StatusSource,
    pub turn: u64,
    pub seen_turn: u64,
}

impl AgentView {
    /// `state` 为 None（或不认识）时没有 agent 状态。
    fn from_status(s: &PaneStatus) -> Option<AgentView> {
        let state = AgentState::try_from(s.state).ok()?;
        if state == AgentState::None {
            return None;
        }
        Some(AgentView {
            state,
            kind: AgentBlockedKind::try_from(s.kind)
                .ok()
                .filter(|k| *k != AgentBlockedKind::Unspecified),
            msg: s.msg.clone(),
            app: s.app.clone(),
            source: StatusSource::try_from(s.source).unwrap_or(StatusSource::Unknown),
            turn: s.turn,
            seen_turn: s.seen_turn,
        })
    }

    pub fn unread(&self) -> bool {
        self.turn > self.seen_turn
    }
}

/// 侧栏里的一个 pane。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneView {
    pub id: String,
    /// 显示的名字（pane 命名规格 2）：用户起的 → agent 总结的 → 程序设的标题 → argv[0] 的文件名。
    /// 后两样是外来的，显示前要去掉控制字符。
    pub name: String,
    /// 用户起的名字（空 = 没起过）：改名表单预填它。
    pub given: String,
    /// 名字是起的、agent 总结的或程序设的标题（不是只有 argv[0]）。
    pub named: bool,
    pub alive: bool,
    pub exit_code: Option<i32>,
    pub attached: bool,
    pub out_seq: u64,
    pub cols: u16,
    pub rows: u16,
    /// agent 状态；有它时未读按 turn 算（S2a），否则按输出计数（S1b）。
    pub status: Option<AgentView>,
    /// 所属 worktree 的 id（S3c；空 = 不属于已知的 worktree）。
    pub worktree: String,
    /// 现在在哪个目录（shell 报的；空 = 没报过）。
    pub dir: String,
    /// 新建时的目录。
    pub cwd: String,
    /// 进程已经不在了，可以恢复（S6c）。
    pub restorable: bool,
    /// 恢复时接着哪个 agent 的会话；空 = 只开 shell。
    pub resume: String,
    /// 它顶替的旧 pane（恢复出来的才有）。
    pub replaces: String,
    /// 休眠着（规格 F）：选中它就唤醒。
    pub asleep: bool,
    /// 里面的程序正在监听的端口（S6d）：(端口, 地址, 进程名)。
    pub ports: Vec<(u16, String, String)>,
    /// 交给它的、还没做完的活（daemon 写好的一句）。
    pub tasks: String,
    /// 它的浏览器标签页现在的地址；空 = 没开过。
    pub browser: String,
    /// 是 Chat pane（窗口里显示卡片视图）。
    pub chat: bool,
    created: u64,
}

impl PaneView {
    fn from_state(p: &PaneState) -> PaneView {
        let command = || {
            p.argv
                .first()
                .map(|a| a.rsplit(['/', '\\']).next().unwrap_or(a).to_string())
                .unwrap_or_default()
        };
        // 后三样可能是程序设的：在这里洗一次，用到名字的地方（侧栏、状态行、表单、窗口标题、提示）都不用再管。
        let bidi = |c| matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        let clean = |n: &str| -> String {
            n.chars()
                .filter(|c| !c.is_control() && !bidi(*c))
                .take(80)
                .collect::<String>()
                .trim()
                .to_string()
        };
        let name = [&p.name, &p.summary, &p.title]
            .into_iter()
            .map(|n| clean(n))
            .find(|n| !n.is_empty())
            .unwrap_or_else(command);
        let named = [&p.name, &p.summary, &p.title]
            .into_iter()
            .any(|n| !clean(n).is_empty());
        PaneView {
            id: p.id.clone(),
            name,
            named,
            given: clean(&p.name),
            alive: p.alive,
            exit_code: p.exit_code,
            attached: p.attached,
            out_seq: p.out_seq,
            cols: u16::try_from(p.cols).unwrap_or(u16::MAX),
            rows: u16::try_from(p.rows).unwrap_or(u16::MAX),
            status: p.status.as_ref().and_then(AgentView::from_status),
            worktree: p.worktree.clone(),
            dir: p.now_in.clone(),
            cwd: p.cwd.clone(),
            restorable: p.restorable,
            resume: p.resume.clone(),
            replaces: p.replaces.clone(),
            asleep: p.asleep,
            tasks: p.tasks.clone(),
            browser: p.browser.clone(),
            chat: p.chat,
            ports: p
                .ports
                .iter()
                .filter_map(|l| Some((u16::try_from(l.port).ok()?, l.addr.clone(), l.name.clone())))
                .collect(),
            created: p.created_unix_ms,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// 握手完成，带着 daemon 的状态快照。
    Connected(Snapshot),
    Disconnected,
    /// 连不上、不再自己重试（S6e）。
    ConnectStopped,
    Patch(StatePatch),
    Activity(PaneActivity),
    WindowOpened {
        window: WindowId,
        cols: u16,
        rows: u16,
    },
    WindowClosed(WindowId),
    /// 在 `from` 所在的系统窗口里多开一栏 `window`（分屏规格 3.1）。`show`：显示这个已有的 pane；
    /// None：新建一个（在 `from` 那个 pane 的当前目录），出现之前这一栏空着。
    Split {
        window: WindowId,
        from: WindowId,
        show: Option<String>,
        argv: Vec<String>,
        cwd: String,
        /// 新建的 pane 放进这个标签（窗口当前的标签；daemon 按它定工作区）。
        tab: String,
    },
    /// 按存着的布局摆出一栏（还没连上时）：属于系统窗口 `host`，显示 `pane`。
    Restored {
        window: WindowId,
        host: WindowId,
        pane: String,
    },
    /// 让收起的那一栏收不掉（已经是最后一栏）：留着，自己选一个 pane。
    ViewKept(WindowId),
    /// 在这一栏的画面上说一句话。
    Say {
        window: WindowId,
        text: String,
    },
    /// 把所有窗口的布局交给 daemon 存着。
    /// 原样交给 daemon 的命令（标签、窗口列表）。
    Daemon(command_envelope::Command),
    WindowFocused(WindowId),
    /// 主题换了（`set_theme` 之后）：重新订阅，daemon 才知道程序查询颜色时该答什么。
    ThemeChanged,
    /// 窗口失去焦点（画布失焦、切到别的应用）：它选中的 pane 不再算「正在看」。
    WindowBlurred(WindowId),
    /// 用户点了系统通知（id 为 `Effect::Notice` 的 id）。
    NoticePressed(String),
    /// 回答一个 Feed 请求（S2b）。`answers`：问题文本 → 选中的选项。
    AnswerFeed {
        id: u64,
        decision: FeedDecision,
        answers: Vec<(String, Vec<String>)>,
    },
    /// 在收件箱里点了一条：跳到它的 pane（还在的话）并标为已读（S2b）。
    OpenInboxItem {
        window: WindowId,
        id: u64,
    },
    Select {
        window: WindowId,
        pane: String,
    },
    /// 把 worktree 的 PR 上失败的 check 交给那里的 agent（S6d）。
    FixChecks {
        window: WindowId,
        worktree: String,
    },
    Screen(ScreenFrameIn),
    /// 翻看历史要来的行。
    History(HistoryRows),
    /// 翻看历史（快捷键）。
    Scroll {
        window: WindowId,
        by: ScrollBy,
    },
    /// 归窗口自己的鼠标左键（选区；归谁在按下时由 `program_wants_mouse` 定）。
    Pointer {
        window: WindowId,
        what: Pointer,
        /// 画面上的第几行；拖出画面时可以是负的或超出行数。
        y: i32,
        /// 落在哪一格、离哪条缝最近。
        cell: u16,
        edge: u16,
    },
    /// 按着 Cmd / Ctrl 的鼠标在画面的哪一格（找链接用）；None = 松开了、移出去了。
    Hover {
        window: WindowId,
        at: Option<(u16, u16)>,
    },
    /// pane 里的程序要写系统剪贴板。
    ProgramClipboard(ClipboardWrite),
    /// pane 里的程序要打开一个链接（`berth open`，S6d）。
    OpenUrl(OpenUrl),
    /// `Effect::Toast` 的时间到了。
    ToastExpired {
        window: WindowId,
        id: u64,
    },
    /// 复制选区。
    Copy(WindowId),
    /// 选区的文本到了。
    SelectionText(TextData),
    /// 打开查找（已经开着的话重新打开：输入框拿回焦点）、关掉。
    FindOpen(WindowId),
    FindClose(WindowId),
    /// 要找的文字。
    FindText {
        window: WindowId,
        text: String,
    },
    /// 给一行打上、去掉书签（哪一行见 `bookmark_target`）。
    ToggleBookmark(WindowId),
    /// 查找框里的一个开关按了一下。
    FindOption {
        window: WindowId,
        what: FindOption,
    },
    /// 列着的时候：回到原文，翻到现在这一处。
    FindShow(WindowId),
    /// 上一处（更旧）、下一处。
    FindStep {
        window: WindowId,
        up: bool,
    },
    /// 查找的一批结果。
    Found(FindHits),
    /// 跳到一条命令、复制它的输出。
    Command {
        window: WindowId,
        key: CommandKey,
    },
    /// 右键点在画面第 `y` 行：选中那里的命令块。
    SelectBlock {
        window: WindowId,
        y: i32,
    },
    /// Compose 要终端里选中的字（`selection`）或上一条命令的输出，取到了用 `Effect::ComposeContext` 交回 `token`（ADE F1）。
    ComposeContext {
        window: WindowId,
        selection: bool,
        token: String,
    },
    /// 要找的命令找到了（或者没有）。
    CommandFound(CommandInfo),
    /// 竖直滚轮走了一格。`lines`：这一格算几行（触控板 1，鼠标滚轮 3）；`local`：用户要它归窗口（按着 Shift）。
    Wheel {
        window: WindowId,
        mouse: MouseInput,
        lines: u8,
        local: bool,
    },
    CanvasResized {
        window: WindowId,
        cols: u16,
        rows: u16,
    },
    Key {
        window: WindowId,
        key: KeyInput,
    },
    Text {
        window: WindowId,
        text: String,
    },
    /// `pane`：按下粘贴键时选中的 pane。读剪贴板要时间，读到时已经换了 pane 的不粘。
    Paste {
        window: WindowId,
        pane: String,
        text: String,
        /// 用户在确认弹层里点过「粘贴」了。
        confirmed: bool,
    },
    /// 画布里的鼠标事件（坐标已经换成格子）。程序没要这类事件时不发。
    Mouse {
        window: WindowId,
        mouse: MouseInput,
    },
    /// 画布的单元格有多大（像素）：随尺寸一起告诉 daemon。
    CellSize {
        window: WindowId,
        width: u16,
        height: u16,
    },
    /// 在这个窗口里新建 pane（按画布尺寸），daemon 确认后选中它。
    NewPane {
        window: WindowId,
        argv: Vec<String>,
        cwd: String,
        /// 在这个 worktree 里开（S3c；非空时 daemon 以它的路径为 cwd）。
        worktree: String,
    },
    ClosePane(String),
    /// 让一个闲着的 agent 休眠；不行的话在 `window` 里说为什么。
    Sleep {
        window: WindowId,
        pane: String,
    },
    /// 给 pane 起名字；空 = 清掉，回到 agent 总结或程序标题（pane 命名规格 3.3）。
    Rename {
        pane: String,
        name: String,
    },
    /// daemon 对某个命令的确认（`CommandReply::Ack`）。
    CommandAck {
        cmd_id: u64,
        pane: String,
        /// 关 pane 的应答：这么多秒之内能恢复。
        undo_secs: u32,
    },
    CommandRejected {
        cmd_id: u64,
        message: String,
    },
    /// 旁路的请求开了一个 pane（快捷命令）：出现后在 `window` 里选中。
    PaneStarted {
        window: WindowId,
        pane: String,
    },
    /// 恢复最近关掉的 pane。
    UndoClose(WindowId),
    /// 机器重启后：恢复哪些、丢掉哪些、以后自动恢复哪些 agent（S6c）。
    Restore {
        restore: Vec<String>,
        discard: Vec<String>,
        auto: Vec<String>,
    },
    ReconnectFailed,
}

// `Frame` 里的屏幕快照很大，但窗口从不发它；一次就几个效果，装箱不值得。
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Send(Frame),
    /// 程序要打开的链接（S6d）：在这个窗口里按链接的规矩判断、要问就问。
    OpenLink {
        window: WindowId,
        url: String,
    },
    RedrawCanvas(WindowId),
    RedrawSidebar,
    /// 把一段话放进 `target` 这个 agent pane 的 Compose 框（S6a），状态行写 `note`。
    HandOff {
        window: WindowId,
        target: String,
        text: String,
        note: String,
    },
    /// Compose 要的上下文取到了（或者为什么没有）。
    ComposeContext {
        window: WindowId,
        token: String,
        result: Result<String, String>,
    },
    /// 选区的文本写进系统剪贴板；`primary`：写进 Linux 的主选区。`truncated`：太长，只有开头。
    SetClipboard {
        window: WindowId,
        text: String,
        primary: bool,
        truncated: bool,
    },
    /// 程序要写剪贴板，用户设了「每次问」。
    ConfirmClipboard {
        window: WindowId,
        text: String,
        primary: bool,
    },
    /// 画面上多了一句短暂的提示：过一会儿发 `Event::ToastExpired`。
    Toast {
        window: WindowId,
        id: u64,
    },
    /// 鼠标底下是（不再是）链接：换指针的形状。
    LinkPointer {
        window: WindowId,
        on: bool,
    },
    /// 程序没开括号粘贴、内容又有多行：先让用户确认，确认后再发一次 `Event::Paste`（`confirmed`）。
    ConfirmPaste {
        window: WindowId,
        pane: String,
        text: String,
    },
    Reconnect {
        after: Duration,
    },
    /// 弹一个系统通知（S2b）。`unix_ms`：daemon 产生它的时间，窗口层丢掉太旧的（重连回放）。
    Notice {
        id: String,
        title: String,
        body: String,
        unix_ms: u64,
    },
    /// 撤掉弹过的通知。
    Unnotice(String),
    /// 把窗口提到前面（点了通知）。
    RaiseWindow(WindowId),
    /// 按这个布局开一个新窗口（`berth layout open`）。
    OpenWindow(term_proto::msg::WindowLayout),
    /// 这一栏没有东西可显示了，而同一个系统窗口里还有别的栏：收起它（之后发 `WindowClosed`）。
    ViewGone(WindowId),
    /// 要看的 pane 已经在这一栏里：焦点移过去。
    FocusView(WindowId),
}

#[derive(Debug, Default)]
struct Window {
    /// 属于哪个系统窗口（分屏：几栏同属一个）。
    host: WindowId,
    /// 等着新建的（或恢复出来的）pane 出现：先空着，不自动选别的。
    waiting: bool,
    /// 已经让窗口程序收起（`ViewGone`），还没收完：不算旁边的栏。
    leaving: bool,
    selected: Option<String>,
    /// 这个窗口看过的每个 pane 的 `out_seq`。
    seen: HashMap<String, u64>,
    cols: u16,
    rows: u16,
    /// 单元格的像素大小；(0, 0) = 还不知道。
    cell: (u16, u16),
    /// 在翻看选中的 pane 的历史：画面第一行的绝对行号。None = 跟着底部。
    top: Option<u64>,
    /// 翻看期间底下有了新输出。
    behind: bool,
    /// 哪些鼠标键的按下发给了程序、还没松开（第 n 位 = 第 n 个键）。
    pressed: u8,
    selection: Option<Selection>,
    /// 按着 Cmd / Ctrl 的鼠标在画面的哪一格，与那里的链接。
    hover: Option<(u16, u16)>,
    link: Option<Hit>,
    /// 短暂的提示：(编号, 文字)。
    toast: Option<(u64, String)>,
    /// 跳到的那条命令的提示符：(绝对行号, 属于哪个 `epoch`)。
    current: Option<(u64, u64)>,
    /// 刚复制过输出的那条命令：(编号, 选中的那一段)。
    copied: Option<(u32, Span)>,
    /// 画面顶上显示的那条命令：(提示符的行, 怎么写)。
    sticky: Option<(u64, String)>,
    /// 问顶上那条时画面又动了：答完再问一次。
    sticky_again: bool,
    /// 上次问顶上那条时，画面第一行与 `epoch`。
    sticky_at: Option<(u64, u64)>,
    /// 正开着的查找：(第几次打开的, 状态)。
    find: Option<(u64, Find)>,
    /// 按着还没松开、不该送给程序的键；下一个 Esc 是关查找（见 `hold_back`）。
    held: Option<i32>,
    /// 刚点开列表里的一条：双击的第二下不算点在原文上。
    clicked_open: bool,
    esc_closes: bool,
    /// 走到的书签在哪一行：(绝对行号, 属于哪个 `epoch`)。
    bookmark: Option<(u64, u64)>,
    /// 上次找的是什么、是不是正则。
    last_find: String,
    find_regex: bool,
}

pub struct AppModel {
    /// agent 写的命令（pane, 命令标记的编号）：命令块带 ✦（界面重做 spec §5.1）。
    agent_marks: std::collections::HashSet<(String, u32)>,
    conn: ConnState,
    instance: Option<String>,
    epoch: u64,
    /// 按创建时间排序。
    panes: Vec<PaneView>,
    windows: BTreeMap<WindowId, Window>,
    focused: Option<WindowId>,
    /// 上次有焦点的那一栏（应用切到后台后还记着）。
    last_focused: Option<WindowId>,
    /// 已订阅的 pane 与它的镜像（按 pane，多个窗口共用；有窗口显示它才订阅）。
    mirrors: HashMap<String, ScreenMirror>,
    backoff: Duration,
    next_cmd: u64,
    /// 打书签的命令 id → 在哪个窗口按的。
    pending_marks: HashMap<u64, WindowId>,
    /// 新建命令 id → 发起的窗口。
    pending_new: HashMap<u64, WindowId>,
    /// 关 pane 的命令 id → (在哪个窗口提示, 那个 pane 叫什么)。
    pending_close: HashMap<u64, (WindowId, String)>,
    /// 恢复 pane 的命令（新建的也在 `pending_new` 里，这里分得出是恢复）。
    pending_undo: std::collections::HashSet<u64>,
    /// 确认已到、但 pane 还没出现在列表里：出现时在那个窗口选中它。
    awaiting: Vec<(WindowId, String)>,
    /// 为哪个 turn 发过 MarkSeen，以及 daemon 的补丁是否已经体现（`seen_turn` 追上）。
    /// 在途的不重发；已落地的只在用户再次去看（选中、聚焦、输入）时重发（`berth inbox unread` 之后）。
    marked: HashMap<String, (u64, bool)>,
    /// 状态刚被清掉的 pane：它的下一次输出计数仍记成看过（daemon 先发补丁、后发计数）。
    cleared: std::collections::HashSet<String>,
    /// 收件箱（S2b），新到旧。
    inbox: Vec<AttentionItem>,
    /// 为哪个 pane 的收件箱条目（到哪个 id 为止）发过 MarkSeen。
    inbox_marked: HashMap<String, u64>,
    /// 挂起的 Feed 请求（S2b），id 升序。
    feed: Vec<FeedRequest>,
    /// 上次报告给 daemon 的「正在看的 pane」（None：这个连接还没报过）。
    focus_sent: Option<String>,
    /// 程序眼里现在有焦点的 pane（发过「得焦」、还没发「失焦」）。断线不清：重连后不重复发得焦。
    focus_told: String,
    /// 窗口的主题色：订阅时告诉 daemon（程序查询颜色时答的就是它们）。
    theme: Option<ThemeColors>,
    /// 在路上的 `CommandFetch`：(哪个窗口, 哪个 pane, 按哪个 `epoch` 问的, 为了什么)。一次只有一个。
    finding: VecDeque<(WindowId, String, u64, CommandKey)>,
    /// 最近看过的 pane，最近的在最后（交给 agent 时挑哪个）。
    recent: Vec<String>,
    /// 要复制的选区：(请求, 哪个窗口, 是不是主选区)。最前面的那个已经发出去了，答复到了才发下一个：
    /// 一条文本最多 8 MiB，按住 Cmd+C 一串发出去会把连接的队列撑满。
    /// 复制的是一条命令的输出时，最后是那条命令的叫法。
    texts: VecDeque<(TextFetch, WindowId, bool, Option<Label>)>,
    /// 等着上一条命令的 Compose 占位（按问的顺序）。
    compose_tokens: VecDeque<(WindowId, String)>,
    /// 选完就写主选区（Linux 的惯例）。
    primary: bool,
    /// 选完就复制到剪贴板（用户的设置）。
    copy_on_select: bool,
    word_chars: String,
    program_clipboard: ProgramClipboard,
    next_toast: u64,
    next_find: u64,
    /// 弹过、还没撤的通知（收件箱条目 id）。
    noticed: std::collections::BTreeSet<u64>,
    /// 已知的仓库与 worktree（S3c），照 daemon 给的顺序。
    repos: Vec<RepoState>,
    worktrees: Vec<WorktreeState>,
    /// 工作区与标签（daemon 存着；工作区与标签页规格）。
    workspaces: Vec<term_proto::msg::Workspace>,
    /// daemon 记着的上次开着的窗口。
    saved_windows: Vec<term_proto::msg::WindowView>,
}

/// 提示里怎么叫一条命令：第一行，太长的截断。
fn command_label(text: &str) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    if line.is_empty() {
        return tr!("这条命令").into();
    }
    let mut out: String = line.chars().take(MAX_LABEL).collect();
    if out.len() < text.trim().len() {
        out.push('…');
    }
    out
}

impl Window {
    /// 画面上真的看得见多少列、多少行。pane 可能比窗口大（别处 attach 着、另一个更大的窗口也在看它）：
    /// 画在外面的提示等于没画。还不知道窗口多大时当作全看得见。
    fn visible(&self, grid: &RenderGrid) -> (u16, u16) {
        let least = |grid: u16, win: u16| if win == 0 { grid } else { grid.min(win) };
        (least(grid.cols, self.cols), least(grid.rows, self.rows))
    }

    /// 显示链接地址的那一行：看得见的最底一行；鼠标就在那一行时是顶行，别盖住链接。
    fn link_row(&self, grid: &RenderGrid) -> u16 {
        let last = self.visible(grid).1 - 1;
        if self.hover.is_some_and(|(y, _)| y == last) {
            0
        } else {
            last
        }
    }
}

/// 「只看匹配的行」左边写位置的那几格。
const LIST_MARGIN: u16 = 7;
/// 列表里一次最多复制多少行（daemon 一次最多给这么多）。
const MAX_COPY_ROWS: usize = 500;

/// 画面边上一句话的各格。颜色是写死的：程序能改默认的前景与背景，改成同色就把提示藏起来了。
fn label_cells(text: &str) -> Vec<RenderCell> {
    let cell = |text: &str, width| {
        let (fg, bg) = (Color::Rgb(0x1e, 0x1e, 0x1e), Color::Rgb(0xd8, 0xd8, 0xd8));
        RenderCell::new(text, fg, bg, true, false, width)
    };
    let mut out = Vec::new();
    for c in text.chars() {
        let text = c.to_string();
        if is_wide(c) {
            out.push(cell(&text, CellWidth::WideHead));
            out.push(cell("", CellWidth::WideTail));
        } else {
            out.push(cell(&text, CellWidth::Narrow));
        }
    }
    out
}

/// 把一句话画在第 `y` 行的左边或右边。放不下就截断、末尾加「…」。盖住了半个宽字符的，另一半换成空白。
/// `cols`：看得见多少列。
fn put_label(grid: &mut RenderGrid, cols: u16, y: u16, right: bool, text: &str) {
    let mut label = label_cells(text);
    let cols = usize::from(cols);
    if label.len() > cols {
        label.truncate(cols - 1);
        if label.last().map(RenderCell::width) == Some(CellWidth::WideHead) {
            label.pop();
        }
        label.extend(label_cells("…"));
    }
    let row = usize::from(y) * usize::from(grid.cols);
    let from = if right { cols - label.len() } else { 0 };
    let to = from + label.len();
    let line = &mut grid.cells[row..row + usize::from(grid.cols)];
    let blank = label_blank();
    if from > 0 && line[from - 1].width() == CellWidth::WideHead {
        line[from - 1] = blank;
    }
    if line.get(to).map(RenderCell::width) == Some(CellWidth::WideTail) {
        line[to] = blank;
    }
    line[from..to].clone_from_slice(&label);
}

fn label_blank() -> RenderCell {
    let (fg, bg) = (Color::Default, Color::Default);
    RenderCell::new(" ", fg, bg, false, false, CellWidth::Narrow)
}

impl Default for AppModel {
    fn default() -> Self {
        AppModel::new()
    }
}

impl AppModel {
    pub fn new() -> AppModel {
        AppModel {
            agent_marks: Default::default(),
            saved_windows: Default::default(),
            workspaces: Default::default(),
            conn: ConnState::Connecting,
            instance: None,
            epoch: 0,
            panes: Vec::new(),
            windows: BTreeMap::new(),
            focused: None,
            last_focused: None,
            mirrors: HashMap::new(),
            backoff: BACKOFF_START,
            next_cmd: 1,
            pending_marks: HashMap::new(),
            pending_new: HashMap::new(),
            pending_close: HashMap::new(),
            pending_undo: Default::default(),
            awaiting: Vec::new(),
            marked: HashMap::new(),
            cleared: Default::default(),
            inbox: Vec::new(),
            inbox_marked: HashMap::new(),
            feed: Vec::new(),
            focus_sent: None,
            focus_told: String::new(),
            theme: None,
            finding: VecDeque::new(),
            recent: Vec::new(),
            texts: VecDeque::new(),
            compose_tokens: VecDeque::new(),
            primary: false,
            copy_on_select: false,
            word_chars: crate::selection::WORD_CHARS.into(),
            program_clipboard: ProgramClipboard::default(),
            next_toast: 0,
            next_find: 0,
            noticed: Default::default(),
            repos: Vec::new(),
            worktrees: Vec::new(),
        }
    }

    /// 工作区与它们的标签（工作区与标签页规格）。
    pub fn workspaces(&self) -> &[term_proto::msg::Workspace] {
        &self.workspaces
    }

    pub fn workspace(&self, id: &str) -> Option<&term_proto::msg::Workspace> {
        self.workspaces.iter().find(|w| w.id == id)
    }

    /// 这个 pane 在哪个工作区的哪个终端标签里。
    pub fn tab_of_pane(
        &self,
        pane: &str,
    ) -> Option<(&term_proto::msg::Workspace, &term_proto::msg::Tab)> {
        self.workspaces.iter().find_map(|w| {
            w.tabs.iter().find_map(|t| match &t.kind {
                Some(term_proto::msg::tab::Kind::Terminal(l))
                    if l.root
                        .as_ref()
                        .is_some_and(|r| crate::wtree::leaf_in(r, pane)) =>
                {
                    Some((w, t))
                }
                _ => None,
            })
        })
    }

    /// 上次开着的窗口（每个看哪个工作区的哪个标签）。
    pub fn saved_windows(&self) -> &[term_proto::msg::WindowView] {
        &self.saved_windows
    }

    pub fn repos(&self) -> &[RepoState] {
        &self.repos
    }

    pub fn worktrees(&self) -> &[WorktreeState] {
        &self.worktrees
    }

    /// 这个窗口显示的画面属于已经作废的流（断线中、或重连后新快照还没到）：窗口可以调暗它。
    pub fn is_stale(&self, w: WindowId) -> bool {
        self.windows
            .get(&w)
            .and_then(|w| w.selected.as_deref())
            .and_then(|id| self.mirrors.get(id))
            .is_some_and(ScreenMirror::is_stale)
    }

    /// 这个窗口显示的 pane 的屏幕；从来没收到过快照时为 None。
    pub fn grid(&self, w: WindowId) -> Option<&RenderGrid> {
        let id = self.windows.get(&w)?.selected.as_deref()?;
        self.mirrors.get(id)?.grid()
    }

    /// 窗口现在该画的画面：跟着底部时是屏幕本身，翻看时是历史与屏幕拼起来的一屏（没有光标）。
    pub fn screen(&self, w: WindowId) -> Option<RenderGrid> {
        if self.listing(w) {
            return self.list_screen(w);
        }
        let (win, mirror) = (self.windows.get(&w)?, self.mirror(w)?);
        let mut grid = match win.top {
            Some(top) => mirror.view(top)?,
            None => mirror.grid()?.clone(),
        };
        let (cols, rows) = win.visible(&grid);
        if win.behind {
            put_label(&mut grid, cols, rows - 1, true, new_output());
        }
        if let (Some((_, text)), Some(_)) = (&win.sticky, win.top) {
            put_label(&mut grid, cols, 0, false, text);
        }
        if let Some((_, text)) = &win.toast {
            put_label(&mut grid, cols, 0, true, text);
        }
        // 最后画：真正要打开的地址不能被别的提示盖住。
        if let Some(link) = &win.link {
            let y = win.link_row(&grid);
            put_label(&mut grid, cols, y, false, &shown(&link.uri));
            // 光标也不画在那一行：程序能把它改成背景色、停在一个字上。
            if grid.cursor.is_some_and(|(_, at)| at == y) {
                grid.cursor = None;
            }
        }
        Some(grid)
    }

    /// 那个画面上的图片。
    pub fn screen_images(&self, w: WindowId) -> Vec<ImagePlacement> {
        let (Some(win), Some(mirror)) = (self.windows.get(&w), self.mirror(w)) else {
            return Vec::new();
        };
        if self.listing(w) {
            return Vec::new();
        }
        let mut images = match win.top {
            Some(top) => mirror.view_images(top),
            None => mirror.images().to_vec(),
        };
        // 显示地址的那一行不画图片：程序可以拿一张图盖上去，冒充另一个地址。
        if let (Some(_), Some(grid)) = (&win.link, mirror.grid()) {
            let y = f64::from(win.link_row(grid));
            images.retain(|p| {
                let top = f64::from(p.row) + f64::from(p.y);
                top >= y + 1.0 || top + f64::from(p.height) <= y
            });
        }
        images
    }

    /// 在翻看历史（不是跟着底部）。
    pub fn scrolled(&self, w: WindowId) -> bool {
        self.listing(w) || self.windows.get(&w).is_some_and(|w| w.top.is_some())
    }

    /// 有历史可以翻看（主屏、对方支持、历史不空）。
    pub fn can_scroll(&self, w: WindowId) -> bool {
        self.mirror(w)
            .and_then(ScreenMirror::history)
            .is_some_and(|h| h.first < h.end)
    }

    fn scroll(&mut self, w: WindowId, by: ScrollBy, fx: &mut Vec<Effect>) {
        if self.listing(w) {
            return self.list_scroll(w, by, fx);
        }
        let Some((range, rows)) = self
            .mirror(w)
            .and_then(|m| Some((m.history()?, i64::from(m.grid()?.rows))))
        else {
            return;
        };
        let Some(win) = self.windows.get_mut(&w) else {
            return;
        };
        let now = win.top.unwrap_or(range.end);
        let half = (rows / 2).max(1);
        let up = |n: i64| now.saturating_add_signed(n.saturating_neg());
        let top = match by {
            ScrollBy::Lines(n) => up(n),
            ScrollBy::HalfPageUp => up(half),
            ScrollBy::HalfPageDown => up(-half),
            ScrollBy::Top => range.first,
            ScrollBy::Bottom => range.end,
            ScrollBy::To(row) => row,
        }
        .clamp(range.first, range.end);
        let top = (top < range.end).then_some(top);
        if by == ScrollBy::Bottom && win.current.take().is_some() {
            fx.push(Effect::RedrawCanvas(w));
        }
        if win.top != top {
            win.top = top;
            win.behind &= top.is_some();
            fx.push(Effect::RedrawCanvas(w));
            self.find_link(w, fx);
        }
        if let Some(pane) = self.windows[&w].selected.clone() {
            self.fetch_history(&pane, fx);
        }
        self.refresh_sticky(w, fx);
    }

    /// 回到底部（用户打了字、粘贴了、点了提示）。
    fn follow(&mut self, w: WindowId, fx: &mut Vec<Effect>) {
        if self.scrolled(w) || self.windows.get(&w).is_some_and(|w| w.current.is_some()) {
            self.scroll(w, ScrollBy::Bottom, fx);
        }
    }

    /// 那个链接的协议与主机名在画面上画得全吗？画不全的不能直接打开：用户看到的可能只是仿冒的开头。
    pub fn link_is_readable(&self, w: WindowId) -> bool {
        let cols = self
            .windows
            .get(&w)
            .filter(|win| win.cols > 0)
            .zip(self.mirror(w).and_then(ScreenMirror::grid))
            .map(|(win, grid)| win.visible(grid).0);
        self.link(w).zip(cols).is_some_and(|(uri, cols)| {
            // 放不下时最后一格是「…」。
            let room = usize::from(cols);
            shown(uri).len() <= room || origin_len(uri) < room
        })
    }

    /// 鼠标底下的链接要打开的地址。
    pub fn link(&self, w: WindowId) -> Option<&str> {
        Some(self.windows.get(&w)?.link.as_ref()?.uri.as_str())
    }

    /// 那个链接在画面上的哪些格（加下划线）。
    pub fn link_cells(&self, w: WindowId) -> Vec<[u16; 3]> {
        let (Some(win), Some(m)) = (self.windows.get(&w), self.mirror(w)) else {
            return Vec::new();
        };
        let (Some(hit), Some(grid), Some(range)) = (&win.link, m.grid(), m.history()) else {
            return Vec::new();
        };
        let top = win.top.unwrap_or(range.end);
        (0..grid.rows)
            .filter_map(|y| {
                let cells = hit.columns(top + u64::from(y), grid.cols);
                (!cells.is_empty()).then_some([y, cells.start as u16, cells.end as u16])
            })
            .collect()
    }

    /// 重新看鼠标底下是不是链接（鼠标动了、画面变了）。
    fn find_link(&mut self, w: WindowId, fx: &mut Vec<Effect>) {
        let listing = self.listing(w);
        let found = self.windows.get(&w).filter(|_| !listing).and_then(|win| {
            let (y, cell) = win.hover?;
            let m = self.mirrors.get(win.selected.as_deref()?)?;
            let top = win.top.unwrap_or(m.history()?.end);
            link_at(&|at| m.line(at), |id| m.link(id), top + u64::from(y), cell)
        });
        let Some(win) = self.windows.get_mut(&w) else {
            return;
        };
        if win.link == found {
            return;
        }
        if win.link.is_some() != found.is_some() {
            fx.push(Effect::LinkPointer {
                window: w,
                on: found.is_some(),
            });
        }
        win.link = found;
        fx.push(Effect::RedrawCanvas(w));
    }

    /// 程序写剪贴板时怎么办（用户的设置）。
    pub fn set_program_clipboard(&mut self, policy: ProgramClipboard) {
        self.program_clipboard = policy;
    }

    fn on_program_clipboard(&mut self, c: ClipboardWrite, fx: &mut Vec<Effect>) {
        // daemon 已经按焦点判过；帧在路上时用户可能换了 pane、切走了窗口，再判一次。
        let Some(window) = self.focused else { return };
        if self.selected(window) != Some(c.pane.as_str()) || c.text.is_empty() {
            return;
        }
        match self.program_clipboard {
            ProgramClipboard::Deny => {}
            ProgramClipboard::Ask => fx.push(Effect::ConfirmClipboard {
                window,
                text: c.text,
                primary: c.primary,
            }),
            ProgramClipboard::Allow => {
                self.toast(
                    window,
                    tr!(
                        " 程序写入了剪贴板（{text_len} 字节） ",
                        text_len = c.text.len()
                    ),
                    fx,
                );
                fx.push(Effect::SetClipboard {
                    window,
                    text: c.text,
                    primary: c.primary,
                    truncated: false,
                });
            }
        }
    }

    /// 现在的那句短暂的提示（没有 pane 的窗口自己画它）。
    pub fn toast_text(&self, w: WindowId) -> Option<&str> {
        Some(&self.windows.get(&w)?.toast.as_ref()?.1)
    }

    /// 在窗口右上角短暂地显示一句话。
    pub fn toast(&mut self, window: WindowId, text: String, fx: &mut Vec<Effect>) {
        self.next_toast += 1;
        let id = self.next_toast;
        if let Some(win) = self.windows.get_mut(&window) {
            win.toast = Some((id, text));
            fx.push(Effect::RedrawCanvas(window));
            // 没有 pane 时提示写在落地页上，落地页跟着侧栏刷新。
            fx.push(Effect::RedrawSidebar);
            fx.push(Effect::Toast { window, id });
        }
    }

    /// 选完字就写主选区（Linux）。
    pub fn set_primary(&mut self, on: bool) {
        self.primary = on;
    }

    /// 全屏程序（vim、less、fzf 这类在备用屏上的）占着这一栏。
    pub fn full_screen(&self, w: WindowId) -> bool {
        self.mirror(w).is_some_and(|m| m.alt_screen())
    }

    /// 现在按下鼠标该给程序吗？不给的归窗口（选区）。
    pub fn program_wants_mouse(&self, w: WindowId) -> bool {
        let opened = self.windows.get(&w).is_some_and(|w| w.clicked_open);
        !opened && !self.scrolled(w) && self.mirror(w).is_some_and(|m| m.mouse() > 0)
    }

    pub fn set_copy_on_select(&mut self, on: bool) {
        self.copy_on_select = on;
    }

    pub fn set_word_chars(&mut self, chars: &str) {
        self.word_chars = chars.into();
    }

    pub fn has_selection(&self, w: WindowId) -> bool {
        self.windows
            .get(&w)
            .and_then(|w| w.selection.as_ref()?.span())
            .is_some()
    }

    /// 画面上哪些行是失败的命令的提示符（画红条）。Ctrl+C（130）与 SIGPIPE（141）不算失败。
    pub fn failed_rows(&self, w: WindowId) -> Vec<u16> {
        let (Some(win), Some(m)) = (self.windows.get(&w), self.mirror(w)) else {
            return Vec::new();
        };
        let (Some(grid), Some(range)) = (m.grid(), m.history()) else {
            return Vec::new();
        };
        if self.listing(w) {
            return Vec::new();
        }
        let top = win.top.unwrap_or(range.end);
        (0..grid.rows)
            .filter(|y| {
                m.command(top + u64::from(*y))
                    .and_then(|c| c.exit)
                    .is_some_and(|exit| !matches!(exit, 0 | 130 | 141))
            })
            .collect()
    }

    /// 画面上选中的那些格：(行, 从第几格, 到第几格)。
    pub fn selected_cells(&self, w: WindowId) -> Vec<[u16; 3]> {
        if self.listing(w) {
            let find = self.windows.get(&w).and_then(|w| w.find.as_ref());
            let list = find.and_then(|(_, f)| f.list.as_ref());
            let Some((a, b)) = list.and_then(|l| l.picked.filter(|_| l.dragged)) else {
                return Vec::new();
            };
            let cols = self
                .mirror(w)
                .and_then(|m| Some(m.grid()?.cols))
                .unwrap_or(0);
            let picked = a.min(b)..=a.max(b);
            return (0..)
                .zip(self.listed(w))
                .filter(|(_, (row, _))| picked.contains(row))
                .map(|(y, _)| [y, LIST_MARGIN.min(cols), cols])
                .filter(|c| c[1] < c[2])
                .collect();
        }
        let (Some(win), Some(m)) = (self.windows.get(&w), self.mirror(w)) else {
            return Vec::new();
        };
        let (Some(span), Some(grid), Some(range)) = (
            win.selection.as_ref().and_then(Selection::span),
            m.grid(),
            m.history(),
        ) else {
            return Vec::new();
        };
        let top = win.top.unwrap_or(range.end);
        (0..grid.rows)
            .filter_map(|y| {
                let at = top + u64::from(y);
                let cells = span.columns(at, grid.cols);
                let cells = match m.line(at) {
                    Some((line, _)) => term_core::selection::snap(line, cells),
                    None => cells,
                };
                (!cells.is_empty()).then_some([y, cells.start as u16, cells.end as u16])
            })
            .collect()
    }

    fn pointer(
        &mut self,
        w: WindowId,
        what: Pointer,
        y: i32,
        (cell, edge): (u16, u16),
        fx: &mut Vec<Effect>,
    ) {
        if self.listing(w) {
            return self.list_pointer(w, what, y, fx);
        }
        if let (Pointer::Press { clicks, .. }, Some(win)) = (what, self.windows.get_mut(&w))
            && std::mem::take(&mut win.clicked_open)
            && clicks > 1
        {
            return;
        }
        let at = MouseInput {
            x: u32::from(cell),
            y: u32::try_from(y).unwrap_or(0),
            ..Default::default()
        };
        if matches!(what, Pointer::Press { .. }) && self.scrolled(w) && self.on_hint(w, &at) {
            return self.follow(w, fx);
        }
        // 点顶上那条：跳到那条命令。
        let sticky = self.windows.get(&w).and_then(|w| w.sticky.as_ref());
        let on_label = sticky.filter(|(_, text)| usize::from(cell) < label_cells(text).len());
        if let (Pointer::Press { clicks: 1, .. }, 0, Some((row, _))) = (what, y, on_label) {
            let row = *row;
            return self.scroll(w, ScrollBy::To(row), fx);
        }
        let Some((rows, epoch)) = self
            .mirror(w)
            .and_then(|m| Some((i32::from(m.grid()?.rows), m.history()?.epoch)))
        else {
            return;
        };
        // 拖出上下边：跟着滚。拖得越远滚得越快。
        let over = if y < 0 { y } else { (y - rows + 1).max(0) };
        let dragging = self
            .windows
            .get(&w)
            .and_then(|w| w.selection.as_ref())
            .is_some_and(|s| s.dragging);
        if what == Pointer::Drag && dragging && over != 0 {
            self.scroll(w, ScrollBy::Lines(-i64::from(over.clamp(-5, 5))), fx);
        }
        let Some(win) = self.windows.get_mut(&w) else {
            return;
        };
        let Some(m) = win.selected.as_deref().and_then(|id| self.mirrors.get(id)) else {
            return;
        };
        let top = win.top.or(m.history().map(|h| h.end)).unwrap_or(0);
        let row = top + y.clamp(0, rows - 1) as u64;
        let lines = |at: u64| m.line(at);
        let before = win.selection.as_ref().and_then(Selection::span);
        match what {
            Pointer::Press { clicks, block } => {
                let unit = match clicks {
                    0 | 1 => Unit::Cell,
                    2 => Unit::Word,
                    _ => Unit::Line,
                };
                let s = Selection::start(
                    &lines,
                    &self.word_chars,
                    (row, cell, edge),
                    unit,
                    block,
                    epoch,
                );
                win.selection = Some(s);
            }
            Pointer::Drag => {
                if let Some(s) = win.selection.as_mut().filter(|s| s.dragging) {
                    // 拖到上面、下面出去了：选到那一行的头、尾。矩形的左右边照旧跟着鼠标。
                    let edge = match over {
                        _ if s.is_block() => edge,
                        0 => edge,
                        o if o < 0 => 0,
                        _ => u16::MAX,
                    };
                    let cols = m.grid().map_or(0, |g| g.cols);
                    s.drag(&lines, &self.word_chars, row, cell, edge.min(cols));
                }
            }
            Pointer::Release => {
                if let Some(s) = &mut win.selection {
                    s.dragging = false;
                }
            }
        }
        let after = win.selection.as_ref().and_then(Selection::span);
        if before != after {
            fx.push(Effect::RedrawCanvas(w));
        }
        if what == Pointer::Release && after.is_some() {
            if self.primary {
                self.copy(w, true, fx);
            }
            if self.copy_on_select {
                self.copy(w, false, fx);
            }
        }
    }

    fn copy(&mut self, w: WindowId, primary: bool, fx: &mut Vec<Effect>) {
        if self.conn != ConnState::Connected {
            return;
        }
        if self.listing(w) {
            return self.list_copy(w, fx);
        }
        let Some((pane, s)) = self
            .windows
            .get(&w)
            .and_then(|w| Some((w.selected.clone()?, w.selection.as_ref()?)))
        else {
            return;
        };
        let Some(span) = s.span() else { return };
        let fetch = TextFetch {
            pane,
            epoch: s.epoch,
            start_row: span.start.0,
            start_col: u32::from(span.start.1),
            end_row: span.end.0,
            end_col: u32::from(span.end.1),
            block: span.block,
        };
        self.ask_text(fetch, w, primary, None, fx);
    }

    /// 排队要一段文本。`label`：是哪条命令的输出。
    fn ask_text(
        &mut self,
        fetch: TextFetch,
        w: WindowId,
        primary: bool,
        label: Option<Label>,
        fx: &mut Vec<Effect>,
    ) {
        // 还在排队的同一种复制换成新的；发出去了的那个等它的答复。
        // Compose 要的各自等答复，不被复制换掉，也不换掉别人。
        let compose = matches!(label, Some(Label::Compose(_)));
        if let Some(waiting) =
            self.texts
                .iter_mut()
                .skip(1)
                .filter(|_| !compose)
                .find(|(_, win, p, l)| {
                    (*win, *p) == (w, primary) && !matches!(l, Some(Label::Compose(_)))
                })
        {
            (waiting.0, waiting.3) = (fetch, label);
            return;
        }
        if self.texts.is_empty() {
            fx.push(Effect::Send(Frame::TextFetch(fetch.clone())));
        }
        self.texts.push_back((fetch, w, primary, label));
    }

    fn on_text(&mut self, mut t: TextData, fx: &mut Vec<Effect>) {
        if self.conn != ConnState::Connected {
            return;
        }
        let Some((asked, window, primary, label)) = self.texts.pop_front() else {
            return;
        };
        if let Some((next, ..)) = self.texts.front() {
            fx.push(Effect::Send(Frame::TextFetch(next.clone())));
        }
        if let Some(Label::Compose(token)) = label {
            let result = match asked.pane == t.pane && !t.text.is_empty() {
                true => Ok(t.text),
                false => Err(tr!("那段字已经不在了").into()),
            };
            return fx.push(Effect::ComposeContext {
                window,
                token,
                result,
            });
        }
        if let Some(Label::HandOff(h)) = label {
            // 人已经去看别的 pane 了：不把窗口拽走。
            if self.selected(window) != Some(asked.pane.as_str()) || asked.pane != t.pane {
                return;
            }
            // 空的：请求在路上时行号作废了。
            if t.text.is_empty() {
                return self.toast(window, tr!("那条命令已经不在了").into(), fx);
            }
            return self.deliver_hand_off(window, *h, Some(&t.text), fx);
        }
        let label = match label {
            Some(Label::Output(l)) => Some(l),
            _ => None,
        };
        if let Some(label) = label.filter(|_| asked.pane == t.pane && !t.text.is_empty()) {
            if !t.truncated && t.text.ends_with('\n') {
                t.text.pop();
            }
            if t.text.is_empty() {
                return self.toast(window, tr!("{label} 没有输出", label = label), fx);
            }
            let lines = t.text.split('\n').count();
            self.toast(
                window,
                tr!(
                    "已复制 {label} 的输出（{lines} 行）",
                    label = label,
                    lines = lines
                ),
                fx,
            );
        }
        // 空的：请求在路上时历史变了（`epoch` 对不上）。不拿它盖掉剪贴板里的东西。
        if asked.pane == t.pane && !t.text.is_empty() {
            fx.push(Effect::SetClipboard {
                window,
                text: t.text,
                primary,
                truncated: t.truncated,
            });
        }
    }

    /// Compose 的 `@选中` / `@输出`：问 daemon 要那段字；没有来源时马上交回原因。
    fn compose_context(
        &mut self,
        w: WindowId,
        selection: bool,
        token: String,
        fx: &mut Vec<Effect>,
    ) {
        let fail = |token: String, why: &str, fx: &mut Vec<Effect>| {
            fx.push(Effect::ComposeContext {
                window: w,
                token,
                result: Err(why.to_string()),
            })
        };
        if selection {
            let found = self
                .windows
                .get(&w)
                .and_then(|win| Some((win.selected.clone()?, win.selection.as_ref()?)))
                .and_then(|(pane, s)| Some((pane, s.epoch, s.span()?)));
            let Some((pane, epoch, span)) = found else {
                return fail(token, tr!("终端里没有选中的字"), fx);
            };
            let fetch = TextFetch {
                pane,
                epoch,
                start_row: span.start.0,
                start_col: u32::from(span.start.1),
                end_row: span.end.0,
                end_col: u32::from(span.end.1),
                block: span.block,
            };
            return self.ask_text(fetch, w, false, Some(Label::Compose(token)), fx);
        }
        // 用户按的上一个查找（跳到上一条命令、复制输出……）还没答：说「稍等」，不是「找不到」。
        if self.finding.iter().any(|f| f.3.pressed()) {
            return fail(token, tr!("还在找上一条命令，稍等再试"), fx);
        }
        let before = self.finding.len();
        self.compose_tokens.push_back((w, token.clone()));
        self.find_command(w, CommandKey::ComposeOutput, fx);
        // 没问出去（没连上、没有历史）：别挂着。
        if self.finding.len() == before {
            self.compose_tokens.retain(|(_, t)| *t != token);
            fail(
                token,
                tr!("找不到上一条命令的输出（要 shell 集成的命令标记）"),
                fx,
            );
        }
    }

    /// 跳到的那条命令的提示符在哪一行（还作数的话）。
    fn current_row(&self, w: WindowId) -> Option<u64> {
        let range = self.mirror(w)?.history()?;
        let (row, epoch) = self.windows.get(&w)?.current?;
        (epoch == range.epoch && row >= range.first).then_some(row)
    }

    /// 画面上的命令块（终端像 Mac 的 spec B7）：每条命令从它的提示符那一行到下一条之前。
    /// 画面最上面接着上一条的输出时，往上找它的提示符（最多 5000 行），那一块标 `continues`（顶上不画分隔线）。
    pub fn blocks(&self, w: WindowId) -> Vec<BlockSpan> {
        let (Some(win), Some(m)) = (self.windows.get(&w), self.mirror(w)) else {
            return Vec::new();
        };
        let (Some(grid), Some(range)) = (m.grid(), m.history()) else {
            return Vec::new();
        };
        if self.listing(w) {
            return Vec::new();
        }
        let top = win.top.unwrap_or(range.end);
        let current = self.current_command(w);
        let state = |c: term_proto::msg::CommandMark| match c.exit {
            _ if c.running => BlockState::Running,
            Some(e) if !matches!(e, 0 | 130 | 141) => BlockState::Failed,
            _ => BlockState::Done,
        };
        type Start = (u16, BlockState, bool, term_proto::msg::CommandMark);
        let mut starts: Vec<Start> = (0..grid.rows)
            .filter_map(|y| {
                m.command(top + u64::from(y))
                    .map(|c| (y, state(c), false, c))
            })
            .collect();
        if starts.first().is_none_or(|s| s.0 > 0) {
            let above = (top.saturating_sub(5000)..top)
                .rev()
                .take_while(|r| *r >= range.first)
                .find_map(|r| m.command(r));
            if let Some(c) = above {
                starts.insert(0, (0, state(c), true, c));
            }
        }
        let ends: Vec<u16> = starts
            .iter()
            .skip(1)
            .map(|s| s.0)
            .chain(std::iter::once(grid.rows))
            .collect();
        let hover = win.hover.map(|(y, _)| y);
        let pane = win.selected.clone().unwrap_or_default();
        starts
            .into_iter()
            .zip(ends)
            .map(|((top, state, continues, c), end)| BlockSpan {
                top,
                end,
                state,
                continues,
                current: !continues && current == Some(top),
                exit: c.exit,
                duration_ms: c.duration_ms,
                hovered: hover.is_some_and(|y| (top..end).contains(&y)),
                agent: self.agent_marks.contains(&(pane.clone(), c.id)),
            })
            .collect()
    }

    /// 现在提示符上的这条命令是 agent 写的（输入框里 `#` 写回、原样执行）：它的块带 ✦。
    pub fn mark_agent_command(&mut self, w: WindowId) {
        let Some(m) = self.mirror(w) else { return };
        let (Some(grid), Some(range)) = (m.grid(), m.history()) else {
            return;
        };
        let Some((_, cy)) = grid.cursor else { return };
        let at = range.end + u64::from(cy);
        let mark = (at.saturating_sub(6)..=at).rev().find_map(|r| m.command(r));
        let pane = self.selected(w).map(str::to_string);
        if let (Some(c), Some(pane)) = (mark, pane) {
            // 只留最近的一些（编号在同一个 pane 里不重复，旧的用不上了）。
            if self.agent_marks.len() > 4096 {
                self.agent_marks.clear();
            }
            self.agent_marks.insert((pane, c.id));
        }
    }

    /// shell 在等输入（现代输入框出来的时候，终端像 Mac 的 spec B4）：光标所在行或上面几行（多行的提示符）
    /// 最近的命令标记是一个还没开始跑的提示符，且 shell 开着括号粘贴（zsh、bash、fish 在提示符时开、跑命令时关），
    /// 程序没要鼠标（全屏程序），没在往上翻看。
    pub fn prompt_ready(&self, w: WindowId) -> bool {
        let Some(m) = self.mirror(w) else {
            return false;
        };
        let (Some(grid), Some(range)) = (m.grid(), m.history()) else {
            return false;
        };
        // 全屏程序（vim、fzf、less）在备用屏上：键都给它，不出输入框。
        if self.scrolled(w) || m.mouse() > 0 || !m.bracketed_paste() || m.alt_screen() {
            return false;
        }
        let Some((_, cy)) = grid.cursor else {
            return false;
        };
        let at = range.end + u64::from(cy);
        let mark = (at.saturating_sub(6)..=at).rev().find_map(|r| m.command(r));
        mark.is_some_and(|c| !c.running && c.exit.is_none())
    }

    /// 有选中的命令（跳到的、右键选中的；提示符不在画面上也算）。
    pub fn has_current(&self, w: WindowId) -> bool {
        self.current_row(w).is_some()
    }

    /// 右键点在画面第 `y` 行：选中那一行所在的命令块（之后的复制、交给 agent 都对它）。没有命令标记：false，
    /// 并且清掉之前选中的（菜单不会对一个看不见的旧块做事）。
    pub fn select_block(&mut self, w: WindowId, y: i32, fx: &mut Vec<Effect>) -> bool {
        let Some(m) = self.mirror(w) else {
            return false;
        };
        let (Some(range), Some(win)) = (m.history(), self.windows.get(&w)) else {
            return false;
        };
        let top = win.top.unwrap_or(range.end);
        let Ok(y) = u64::try_from(y) else {
            return false;
        };
        let at = top + y;
        let Some(row) = (at.saturating_sub(5000)..=at)
            .rev()
            .take_while(|r| *r >= range.first)
            .find(|r| m.command(*r).is_some())
        else {
            if let Some(win) = self.windows.get_mut(&w) {
                win.current = None;
            }
            fx.push(Effect::RedrawCanvas(w));
            return false;
        };
        let epoch = range.epoch;
        if let Some(win) = self.windows.get_mut(&w) {
            win.current = Some((row, epoch));
        }
        fx.push(Effect::RedrawCanvas(w));
        true
    }

    /// 跳到的那条命令在画面的第几行（画竖条）。
    pub fn current_command(&self, w: WindowId) -> Option<u16> {
        if self.listing(w) {
            return None;
        }
        let m = self.mirror(w)?;
        let top = self.windows.get(&w)?.top.unwrap_or(m.history()?.end);
        let y = u16::try_from(self.current_row(w)?.checked_sub(top)?).ok()?;
        (y < m.grid()?.rows).then_some(y)
    }

    fn find_command(&mut self, w: WindowId, key: CommandKey, fx: &mut Vec<Effect>) {
        // 上一个还没答：这一下不算（画面顶上那条不是用户按的，不挡）。
        let pressed = |f: &(WindowId, String, u64, CommandKey)| f.3.pressed();
        if self.conn != ConnState::Connected || self.finding.iter().any(pressed) {
            return;
        }
        let Some((range, rows)) = self
            .mirror(w)
            .and_then(|m| Some((m.history()?, u64::from(m.grid()?.rows))))
        else {
            return;
        };
        let Some((pane, top)) = self
            .windows
            .get(&w)
            .and_then(|w| Some((w.selected.clone()?, w.top)))
        else {
            return;
        };
        // 当前那条滚出画面了：从画面的边上找起。
        let shown = self.current_command(w).and_then(|_| self.current_row(w));
        let find = self.windows.get(&w).and_then(|w| w.find.as_ref());
        let reseek = find.and_then(|(_, f)| f.wants_scope());
        let (which, row) = match key {
            CommandKey::Previous => (
                CommandWhich::Above,
                shown.or(top).unwrap_or(range.end + rows),
            ),
            CommandKey::Next => (
                CommandWhich::Below,
                shown
                    .or(top.map(|top| top.wrapping_sub(1)))
                    .unwrap_or(range.end + rows),
            ),
            CommandKey::Sticky => (CommandWhich::Above, top.unwrap_or(range.end) + 1),
            // 重新定位：从最近的一条起一条一条往上找。
            CommandKey::FindScope if reseek.is_some() => (
                CommandWhich::Above,
                reseek.flatten().unwrap_or(range.end + rows),
            ),
            CommandKey::CopyOutput
            | CommandKey::HandOff
            | CommandKey::FindScope
            | CommandKey::ComposeOutput
            | CommandKey::CopyCommand
            | CommandKey::Rerun => match self.current_row(w) {
                Some(row) => (CommandWhich::At, row),
                None => (CommandWhich::Last, 0),
            },
        };
        fx.push(Effect::Send(Frame::CommandFetch(CommandFetch {
            pane: pane.clone(),
            epoch: range.epoch,
            row,
            which: which as i32,
        })));
        self.finding.push_back((w, pane, range.epoch, key));
    }

    fn on_command(&mut self, c: CommandInfo, fx: &mut Vec<Effect>) {
        let Some((w, pane, asked, key)) = self.finding.pop_front() else {
            return;
        };
        if key == CommandKey::Sticky {
            return self.on_sticky(w, &pane, asked, c, fx);
        }
        if key == CommandKey::ComposeOutput {
            let Some((win, token)) = self.compose_tokens.pop_front() else {
                return;
            };
            let col = |v: u32| u16::try_from(v).unwrap_or(u16::MAX);
            let fetch = c
                .output
                .filter(|_| c.mark.is_some() && c.pane == pane)
                .map(|o| TextFetch {
                    pane: pane.clone(),
                    epoch: c.epoch,
                    start_row: o.start_row,
                    start_col: u32::from(col(o.start_col)),
                    end_row: o.end_row,
                    end_col: u32::from(col(o.end_col)),
                    block: false,
                });
            return match fetch {
                Some(f) => self.ask_text(f, win, false, Some(Label::Compose(token)), fx),
                None => fx.push(Effect::ComposeContext {
                    window: win,
                    token,
                    result: Err(tr!("找不到上一条命令的输出（要 shell 集成的命令标记）").into()),
                }),
            };
        }
        self.ask_scope(w, fx);
        // 按键挡住过的顶上那条，现在问。
        if self.windows.get(&w).is_some_and(|w| w.sticky_again) {
            self.refresh_sticky(w, fx);
        }
        if key == CommandKey::FindScope {
            return self.on_find_scope(w, &pane, asked, c, fx);
        }
        // 请求在路上时换了 pane、行号作废了：当作没按。
        let epoch = self.mirror(w).and_then(|m| Some(m.history()?.epoch));
        if self.selected(w) != Some(pane.as_str())
            || c.pane != pane
            || epoch != Some(c.epoch)
            || asked != c.epoch
        {
            return;
        }
        let Some(mark) = c.mark else {
            let first = self.current_row(w).is_some() || self.scrolled(w);
            match key {
                CommandKey::Next if first => self.scroll(w, ScrollBy::Bottom, fx),
                CommandKey::Next => self.toast(w, tr!("下面没有命令了").into(), fx),
                CommandKey::Previous if first => self.toast(w, tr!("上面没有命令了").into(), fx),
                CommandKey::CopyOutput | CommandKey::HandOff if self.current_row(w).is_some() => {
                    self.toast(w, tr!("那条命令已经不在了").into(), fx);
                }
                _ => self.toast(w, tr!("现在的画面没有命令标记").into(), fx),
            }
            return;
        };
        if key == CommandKey::HandOff {
            return self.hand_off(w, pane, c, fx);
        }
        if matches!(key, CommandKey::CopyCommand | CommandKey::Rerun) {
            if c.text.is_empty() {
                return self.toast(w, tr!("shell 没有说这条命令是什么").into(), fx);
            }
            let label = command_label(&c.text);
            if key == CommandKey::Rerun {
                // 和输入框一样：清掉 shell 行上的字（Ctrl+E、Ctrl+U），整段粘贴（多行也是一条命令），再回车。
                self.send_input(w, pane_input::Event::Text("\u{5}\u{15}".into()), fx);
                self.send_input(w, pane_input::Event::Paste(c.text), fx);
                self.send_input(w, pane_input::Event::Text("\r".into()), fx);
                return;
            }
            fx.push(Effect::SetClipboard {
                window: w,
                text: c.text,
                primary: false,
                truncated: false,
            });
            return self.toast(w, tr!("已复制命令 {label}", label = label), fx);
        }
        if key != CommandKey::CopyOutput {
            self.scroll(w, ScrollBy::To(c.row), fx);
            if let Some(win) = self.windows.get_mut(&w) {
                win.current = Some((c.row, c.epoch));
            }
            fx.push(Effect::RedrawCanvas(w));
            return;
        }
        let label = command_label(&c.text);
        let col = |v: u32| u16::try_from(v).unwrap_or(u16::MAX);
        let Some(span) = c.output.map(|o| Span {
            start: (o.start_row, col(o.start_col)),
            end: (o.end_row, col(o.end_col)),
            block: false,
        }) else {
            return self.toast(w, tr!("不知道 {label} 的输出是哪一段", label = label), fx);
        };
        let Some(win) = self.windows.get_mut(&w) else {
            return;
        };
        // 还选着那一段时再按一次：复制命令本身。
        let selected = win.selection.as_ref().and_then(Selection::span);
        if selected == Some(span) && win.copied.take() == Some((mark.id, span)) {
            if c.text.is_empty() {
                return self.toast(w, tr!("shell 没有说这条命令是什么").into(), fx);
            }
            fx.push(Effect::SetClipboard {
                window: w,
                text: c.text,
                primary: false,
                truncated: false,
            });
            return self.toast(w, tr!("已复制命令 {label}", label = label), fx);
        }
        if span.start == span.end {
            return self.toast(w, tr!("{label} 没有输出", label = label), fx);
        }
        win.selection = Some(Selection::of(span, c.epoch));
        win.copied = Some((mark.id, span));
        fx.push(Effect::RedrawCanvas(w));
        let fetch = TextFetch {
            pane,
            epoch: c.epoch,
            start_row: span.start.0,
            start_col: u32::from(span.start.1),
            end_row: span.end.0,
            end_col: u32::from(span.end.1),
            block: false,
        };
        self.ask_text(fetch, w, false, Some(Label::Output(label)), fx);
    }

    fn on_find_scope(
        &mut self,
        w: WindowId,
        pane: &str,
        asked: u64,
        c: CommandInfo,
        fx: &mut Vec<Effect>,
    ) {
        let epoch = self.mirror(w).and_then(|m| Some(m.history()?.epoch));
        // 问的时候行号还是旧的：等下一次再问。
        if c.pane != pane || asked != c.epoch || epoch != Some(c.epoch) {
            return;
        }
        let new = c.mark.zip(c.output).map(|(mark, out)| Scope {
            id: mark.id,
            label: command_label(&c.text),
            rows: Some(match mark.running {
                // 还在跑的：后面来的输出也算它的，结束了再问。
                true => c.row..u64::MAX,
                // 终点在一行的开头：那一行是下一条的提示符。
                false => c.row..out.end_row + u64::from(out.end_col > 0),
            }),
            running: mark.running,
            seek: None,
        });
        let Some(win) = self.windows.get_mut(&w) else {
            return;
        };
        let Some((_, f)) = &mut win.find else { return };
        let still = f.found_scope(c.mark.map(|m| m.id), new, c.row);
        fx.push(Effect::RedrawSidebar);
        if !still {
            self.toast(w, tr!("那条命令已经不在了，改为全部查找").into(), fx);
        }
        self.run_find(w, None, fx);
        self.ask_scope(w, fx);
    }

    /// 「只在这条命令里」的那条命令要重新定位时，问一次。同时只有一个在路上。
    fn ask_scope(&mut self, w: WindowId, fx: &mut Vec<Effect>) {
        let key = CommandKey::FindScope;
        let asking = self.finding.iter().any(|f| (f.0, f.3) == (w, key));
        let find = self.windows.get(&w).and_then(|w| w.find.as_ref());
        if !asking && find.is_some_and(|(_, f)| f.wants_scope().is_some()) {
            self.find_command(w, key, fx);
        }
    }

    /// 正「只看匹配的行」。
    pub fn listing(&self, w: WindowId) -> bool {
        let find = self.windows.get(&w).and_then(|w| w.find.as_ref());
        find.is_some_and(|(_, f)| f.list.is_some())
    }

    fn list_height(&self, w: WindowId) -> usize {
        self.windows
            .get(&w)
            .zip(self.mirror(w).and_then(ScreenMirror::grid))
            .map_or(1, |(win, g)| usize::from(win.visible(g).1))
    }

    /// 列表里看得见的各行：(绝对行号, 从第几格画起)。命中太靠右、放不下时往右挪。
    fn listed(&self, w: WindowId) -> Vec<(u64, u16)> {
        let (Some(win), Some(m)) = (self.windows.get(&w), self.mirror(w)) else {
            return Vec::new();
        };
        let (Some((_, f)), Some(grid)) = (&win.find, m.grid()) else {
            return Vec::new();
        };
        let (cols, rows) = win.visible(grid);
        let room = cols.saturating_sub(LIST_MARGIN).max(1);
        f.listed(usize::from(rows))
            .into_iter()
            .map(|row| {
                let current = f.current().filter(|h| h.0.0 == row);
                let hit =
                    current.or_else(|| f.within(row..row + 1).find(|h| h.0.0 == row).copied());
                let (from, to) = hit.map_or((0, 0), |h| {
                    let to = if h.1.0 == row { h.1.1 } else { grid.cols };
                    (h.0.1, to)
                });
                let skip = match to <= room {
                    true => 0,
                    false => from.saturating_sub(room / 4),
                };
                (row, skip)
            })
            .collect()
    }

    fn list_screen(&self, w: WindowId) -> Option<RenderGrid> {
        let (win, m) = (self.windows.get(&w)?, self.mirror(w)?);
        let (grid, range) = (m.grid()?, m.history()?);
        let (cols, rows) = (usize::from(grid.cols), usize::from(grid.rows));
        let mut out = RenderGrid {
            cols: grid.cols,
            rows: grid.rows,
            cells: vec![label_blank(); cols * rows],
            cursor: None,
        };
        let last = range.end + u64::from(grid.rows) - 1;
        let gray = Color::Rgb(0x86, 0x8e, 0x96);
        for ((row, skip), line) in self.listed(w).into_iter().zip(out.cells.chunks_mut(cols)) {
            let mark = format!(
                "{:>1$} ",
                last.saturating_sub(row),
                usize::from(LIST_MARGIN) - 1
            );
            let mark = mark
                .chars()
                .rev()
                .take(LIST_MARGIN.into())
                .collect::<Vec<_>>();
            for (cell, c) in line.iter_mut().zip(mark.into_iter().rev()) {
                let c = c.to_string();
                *cell = RenderCell::new(&c, gray, Color::Default, false, false, CellWidth::Narrow);
            }
            let Some((cells, _)) = m.line(row) else {
                continue;
            };
            let room = line.iter_mut().skip(LIST_MARGIN.into());
            for (to, from) in room.zip(cells.iter().skip(skip.into())) {
                to.clone_from(from);
            }
            // 切在宽字符中间的那一头换成空白。
            if let Some(first) = line.get_mut(usize::from(LIST_MARGIN))
                && first.width() == CellWidth::WideTail
            {
                *first = label_blank();
            }
            if let Some(end) = line.last_mut()
                && end.width() == CellWidth::WideHead
            {
                *end = label_blank();
            }
        }
        let shown = win.visible(grid).0;
        if self.listed(w).is_empty() {
            put_label(&mut out, shown, 0, false, tr!("没有匹配的行"));
        }
        if let Some((_, text)) = &win.toast {
            put_label(&mut out, shown, 0, true, text);
        }
        Some(out)
    }

    /// 列表里各处命中的格子，与现在这一处的。
    fn list_found(&self, w: WindowId) -> (Vec<[u16; 3]>, Vec<[u16; 3]>) {
        let mut out = (Vec::new(), Vec::new());
        let find = self.windows.get(&w).and_then(|w| w.find.as_ref());
        let (Some((_, f)), Some(cols)) = (find, self.mirror(w).and_then(|m| Some(m.grid()?.cols)))
        else {
            return out;
        };
        let place = |x: usize, skip: u16| {
            let x = u16::try_from(x).unwrap_or(u16::MAX).saturating_sub(skip);
            x.saturating_add(LIST_MARGIN).min(cols)
        };
        for (y, (row, skip)) in (0..).zip(self.listed(w)) {
            for hit in f.within(row..row + 1) {
                let span = Span {
                    start: hit.0,
                    end: hit.1,
                    block: false,
                };
                let c = span.columns(row, cols);
                let cells = [y, place(c.start, skip), place(c.end, skip)];
                if cells[1] < cells[2] {
                    match Some(*hit) == f.current() {
                        true => out.1.push(cells),
                        false => out.0.push(cells),
                    }
                }
            }
        }
        out
    }

    fn list_scroll(&mut self, w: WindowId, by: ScrollBy, fx: &mut Vec<Effect>) {
        let height = self.list_height(w);
        let half = (height as i64 / 2).max(1);
        let by = match by {
            ScrollBy::Lines(n) => n,
            ScrollBy::HalfPageUp => half,
            ScrollBy::HalfPageDown => -half,
            ScrollBy::Top => i64::from(i32::MAX),
            ScrollBy::Bottom => -i64::from(i32::MAX),
            ScrollBy::To(_) => return,
        };
        self.with_list(w, fx, |f| f.scroll_list(by, height));
    }

    /// 改了列表之后：重画、把新看得见的行要来。
    fn with_list(&mut self, w: WindowId, fx: &mut Vec<Effect>, change: impl FnOnce(&mut Find)) {
        let Some(win) = self.windows.get_mut(&w) else {
            return;
        };
        if let Some((_, f)) = &mut win.find {
            change(f);
        }
        let pane = win.selected.clone().unwrap_or_default();
        fx.push(Effect::RedrawCanvas(w));
        fx.push(Effect::RedrawSidebar);
        self.fetch_history(&pane, fx);
    }

    /// 列着的时候键盘归列表，不送给程序。
    fn list_key(&mut self, w: WindowId, key: &KeyInput, fx: &mut Vec<Effect>) {
        if key.kind == 2 {
            return;
        }
        let height = self.list_height(w);
        match NamedKey::try_from(key.key) {
            Ok(NamedKey::Up) => self.with_list(w, fx, |f| f.step_list(true, height)),
            Ok(NamedKey::Down) => self.with_list(w, fx, |f| f.step_list(false, height)),
            Ok(NamedKey::PageUp) => self.list_scroll(w, ScrollBy::HalfPageUp, fx),
            Ok(NamedKey::PageDown) => self.list_scroll(w, ScrollBy::HalfPageDown, fx),
            Ok(NamedKey::Home) => self.list_scroll(w, ScrollBy::Top, fx),
            Ok(NamedKey::End) => self.list_scroll(w, ScrollBy::Bottom, fx),
            Ok(named @ (NamedKey::Enter | NamedKey::Escape)) => {
                self.list_leave(w, named == NamedKey::Enter, fx);
                self.hold_back(w, key.key);
            }
            _ => {}
        }
    }

    /// 用一个键离开了列表：按着不放、松开的那几下不送给程序；紧接着再按一次 Esc 是关查找，不是给程序的
    /// （在 agent 里 Esc 会打断它）。
    fn hold_back(&mut self, w: WindowId, key: i32) {
        if let Some(win) = self.windows.get_mut(&w) {
            (win.held, win.esc_closes) = (Some(key), win.find.is_some());
        }
    }

    /// 这个键该拦下吗（见 `hold_back`）。
    fn held_back(&mut self, w: WindowId, key: &KeyInput, fx: &mut Vec<Effect>) -> bool {
        let Some(win) = self.windows.get_mut(&w) else {
            return false;
        };
        if win.held == Some(key.key) && key.kind != 0 {
            if key.kind == 2 {
                win.held = None;
            }
            return true;
        }
        if key.kind != 0 {
            return false;
        }
        win.held = None;
        let closes = std::mem::take(&mut win.esc_closes) && key.key == NamedKey::Escape as i32;
        if closes && win.find.take().is_some() {
            fx.push(Effect::RedrawCanvas(w));
            fx.push(Effect::RedrawSidebar);
            win.held = Some(key.key);
            return true;
        }
        false
    }

    /// 关掉列表。`go`：原文翻到现在这一处，放在画面中间；否则回到打开列表前的位置。
    fn list_leave(&mut self, w: WindowId, go: bool, fx: &mut Vec<Effect>) {
        let rows = self.list_height(w) as u64;
        let Some((_, f)) = self.windows.get_mut(&w).and_then(|w| w.find.as_mut()) else {
            return;
        };
        if f.list.take().is_none() {
            return;
        }
        let row = f.current().map(|h| h.0.0).filter(|_| go);
        fx.push(Effect::RedrawCanvas(w));
        fx.push(Effect::RedrawSidebar);
        if let Some(row) = row {
            self.scroll(w, ScrollBy::To(row.saturating_sub(rows / 2)), fx);
        } else if let Some(pane) = self.selected(w).map(str::to_string) {
            self.fetch_history(&pane, fx);
        }
    }

    /// 列表里的鼠标：点一条回到原文，拖着选几条。
    fn list_pointer(&mut self, w: WindowId, what: Pointer, y: i32, fx: &mut Vec<Effect>) {
        // 拖出上下边：跟着翻。
        let height = self.list_height(w) as i32;
        let over = if y < 0 { y } else { (y - height + 1).max(0) };
        if what == Pointer::Drag && over != 0 {
            self.list_scroll(w, ScrollBy::Lines(-i64::from(over.clamp(-5, 5))), fx);
        }
        let listed = self.listed(w);
        let at = usize::try_from(y.max(0)).unwrap_or(0);
        let outside = at >= listed.len();
        let row = listed.get(at).or(listed.last()).map(|(row, _)| *row);
        let mut open = None;
        self.with_list(w, fx, |f| {
            let Some(list) = &mut f.list else { return };
            match (what, row) {
                (Pointer::Press { .. }, Some(row)) if !outside => {
                    (list.picked, list.dragged) = (Some((row, row)), false);
                }
                (Pointer::Press { .. }, _) => list.picked = None,
                (Pointer::Drag, Some(row)) => {
                    if let Some(p) = &mut list.picked {
                        list.dragged |= p.1 != row;
                        p.1 = row;
                    }
                }
                (Pointer::Release, _) => {
                    // 没拖动过就是点击。
                    if let Some((row, _)) = list.picked.filter(|_| !list.dragged) {
                        list.picked = None;
                        open = Some(row);
                    }
                }
                _ => {}
            }
            if let Some(row) = open {
                f.go_to(row);
            }
        });
        if open.is_some() {
            self.list_leave(w, true, fx);
            if let Some(win) = self.windows.get_mut(&w) {
                win.clicked_open = true;
            }
        }
    }

    /// 列表里现在这一条在画面的哪一格（读屏用；不画光标）。
    pub fn list_cursor(&self, w: WindowId) -> Option<(u16, u16)> {
        let (_, f) = self.windows.get(&w)?.find.as_ref()?;
        let row = f.current().filter(|_| f.list.is_some())?.0.0;
        let y = self.listed(w).iter().position(|(r, _)| *r == row)?;
        Some((LIST_MARGIN, u16::try_from(y).ok()?))
    }

    /// 选着的几条；没选就是现在这一条。没取到的行先去要，到齐了再复制（`finish_list_copy`）。
    fn list_copy(&mut self, w: WindowId, fx: &mut Vec<Effect>) {
        let Some(win) = self.windows.get_mut(&w) else {
            return;
        };
        let Some((_, f)) = &mut win.find else { return };
        let picked = f.list.as_ref().and_then(|l| l.picked);
        let current = f.current().map(|h| (h.0.0, h.0.0));
        let Some((a, b)) = picked.or(current) else {
            return;
        };
        let mut rows = f.rows();
        rows.retain(|row| (a.min(b)..=a.max(b)).contains(row));
        if rows.len() > MAX_COPY_ROWS {
            return self.toast(
                w,
                tr!(
                    "一次最多复制 {MAX_COPY_ROWS} 行",
                    MAX_COPY_ROWS = MAX_COPY_ROWS
                ),
                fx,
            );
        }
        if let Some(list) = &mut f.list {
            list.copying = rows;
        }
        let pane = win.selected.clone().unwrap_or_default();
        self.finish_list_copy(w, fx);
        self.fetch_history(&pane, fx);
    }

    fn finish_list_copy(&mut self, w: WindowId, fx: &mut Vec<Effect>) {
        let Some(win) = self.windows.get_mut(&w) else {
            return;
        };
        let m = win.selected.as_deref().and_then(|p| self.mirrors.get(p));
        let list = win.find.as_mut().and_then(|(_, f)| f.list.as_mut());
        let (Some(list), Some(m)) = (list, m) else {
            return;
        };
        let Some(range) = m.history().filter(|_| !list.copying.is_empty()) else {
            return;
        };
        // 等的时候淘汰了的不等了。
        list.copying.retain(|row| *row >= range.first);
        let here = |row: &u64| *row >= range.end || m.cache.has(*row);
        if !list.copying.iter().all(here) {
            return;
        }
        let text = |row: u64| -> Option<String> {
            let text: String = m.line(row)?.0.iter().map(RenderCell::text).collect();
            Some(text.trim_end().to_string())
        };
        let lines: Vec<String> = std::mem::take(&mut list.copying)
            .into_iter()
            .filter_map(text)
            .collect();
        let n = lines.len();
        if n == 0 {
            return;
        }
        fx.push(Effect::SetClipboard {
            window: w,
            text: lines.join("\n"),
            primary: false,
            truncated: false,
        });
        self.toast(w, tr!("已复制 {n} 行", n = n), fx);
    }

    /// 打在哪一行：查找的现在这处、走到的书签、跳到的那条命令、选区的第一行、光标那行；翻看着就是画面中间。
    fn bookmark_target(&self, w: WindowId) -> Option<u64> {
        let (win, m) = (self.windows.get(&w)?, self.mirror(w)?);
        let (grid, range) = (m.grid()?, m.history()?);
        let top = win.top.unwrap_or(range.end);
        let shown = top..top + u64::from(win.visible(grid).1);
        let seen = |row: &u64| shown.contains(row);
        // 列着的时候看到的就是命中的行，不看原文翻到了哪里。
        let found = win.find.as_ref().and_then(|(_, f)| Some(f.current()?.0.0));
        if self.listing(w) {
            // 只认看得见的那一条，别打在用户看不到的地方。
            return found.filter(|row| self.listed(w).iter().any(|(r, _)| r == row));
        }
        if let Some(row) = found.filter(seen) {
            return Some(row);
        }
        let walked = win.bookmark.filter(|b| b.1 == range.epoch).map(|b| b.0);
        let picked = win.selection.as_ref().and_then(Selection::span);
        let first = [walked, self.current_row(w), picked.map(|s| s.start.0)];
        let first = first.into_iter().flatten().find(seen);
        first.or(match (win.top, grid.cursor) {
            (None, Some((_, y))) => Some(range.end + u64::from(y)),
            _ => Some((shown.start + shown.end) / 2),
        })
    }

    fn toggle_bookmark(&mut self, w: WindowId, fx: &mut Vec<Effect>) {
        let epoch = self.mirror(w).and_then(|m| Some(m.history()?.epoch));
        let pane = self.selected(w).map(str::to_string);
        if let (Some(epoch), Some(row), Some(pane)) = (epoch, self.bookmark_target(w), pane) {
            let cmd =
                command_envelope::Command::ToggleBookmark(ToggleBookmark { pane, epoch, row });
            if let Some(cmd_id) = self.command(cmd, fx) {
                self.pending_marks.insert(cmd_id, w);
            }
        }
    }

    /// 还在的书签（淘汰了的行不算）。
    fn bookmarks(&self, w: WindowId) -> &[u64] {
        let Some(m) = self.mirror(w) else { return &[] };
        let first = m.history().map_or(0, |h| h.first);
        let all = m.bookmarks();
        &all[all.partition_point(|row| *row < first)..]
    }

    fn step_bookmark(&mut self, w: WindowId, up: bool, fx: &mut Vec<Effect>) {
        // 书签在原文里走。
        self.list_leave(w, false, fx);
        let all = self.bookmarks(w).to_vec();
        let (Some(oldest), Some(newest)) = (all.first(), all.last()) else {
            let keys = match cfg!(target_os = "macos") {
                true => "Cmd+B",
                false => "Ctrl+Shift+B",
            };
            return self.toast(w, tr!("还没有书签（{keys} 给一行打上）", keys = keys), fx);
        };
        let Some((range, rows)) = self
            .mirror(w)
            .and_then(|m| Some((m.history()?, u64::from(m.grid()?.rows))))
        else {
            return;
        };
        let win = &self.windows[&w];
        let top = win.top.unwrap_or(range.end);
        let shown = top..top + rows;
        // 走过的那个滚出画面了：从画面的边上找起。
        let at = win.bookmark.filter(|b| b.1 == range.epoch).map(|b| b.0);
        let at = at.filter(|row| shown.contains(row));
        // 到头了绕回另一头。
        let next = if up {
            let i = all.partition_point(|row| *row < at.unwrap_or(shown.end));
            *i.checked_sub(1).map_or(newest, |i| &all[i])
        } else {
            let i = all.partition_point(|row| at.map_or(*row < top, |at| *row <= at));
            *all.get(i).unwrap_or(oldest)
        };
        if let Some(win) = self.windows.get_mut(&w) {
            win.bookmark = Some((next, range.epoch));
        }
        if !shown.contains(&next) {
            self.scroll(w, ScrollBy::To(next.saturating_sub(rows / 2)), fx);
        }
        fx.push(Effect::RedrawCanvas(w));
        fx.push(Effect::RedrawSidebar);
    }

    fn bookmark_status(&self, w: WindowId) -> String {
        let all = self.bookmarks(w);
        if all.is_empty() {
            return String::new();
        }
        let epoch = self.mirror(w).and_then(|m| Some(m.history()?.epoch));
        let at = self.windows.get(&w).and_then(|w| w.bookmark);
        let at = at.filter(|b| Some(b.1) == epoch);
        match at.and_then(|b| all.binary_search(&b.0).ok()) {
            // 和查找一样，从最新的数起。
            Some(i) => tr!(
                "第 {i} 个书签，共 {all_len} 个",
                i = all.len() - i,
                all_len = all.len()
            ),
            None => tr!(
                "{all_len} 个书签：空着按「上一处」「下一处」走",
                all_len = all.len()
            ),
        }
    }

    /// 画面上哪些行有书签（画蓝条）。
    pub fn bookmarked_rows(&self, w: WindowId) -> Vec<u16> {
        let all = self.bookmarks(w);
        if all.is_empty() {
            return Vec::new();
        }
        if self.listing(w) {
            let rows = (0..).zip(self.listed(w));
            let marked = rows.filter(|(_, (row, _))| all.binary_search(row).is_ok());
            return marked.map(|(y, _)| y).collect();
        }
        let Some(shown) = self.mirror(w).and_then(|m| {
            let top = self.windows.get(&w)?.top.unwrap_or(m.history()?.end);
            Some(top..top + u64::from(m.grid()?.rows))
        }) else {
            return Vec::new();
        };
        let here = all.iter().filter(|row| shown.contains(row));
        here.map(|row| (row - shown.start) as u16).collect()
    }

    fn find_option(&mut self, w: WindowId, what: FindOption, fx: &mut Vec<Effect>) {
        let height = self.list_height(w);
        let Some(win) = self.windows.get_mut(&w) else {
            return;
        };
        let Some((_, f)) = &mut win.find else { return };
        match what {
            FindOption::Regex => {
                win.find_regex = !f.is_regex();
                f.set_regex(win.find_regex);
            }
            FindOption::Scope => {
                let on = f.scope().is_some_and(|(_, on)| on);
                f.set_scoped(!on);
            }
            FindOption::List if f.list.is_some() => return self.list_leave(w, false, fx),
            FindOption::List => {
                f.list = Some(crate::find::List::default());
                f.show_current(height);
                win.hover = None;
                self.find_link(w, fx);
            }
        }
        fx.push(Effect::RedrawSidebar);
        self.run_find(w, None, fx);
    }

    /// 画面顶上那条该不该换：跟着底部时不要；翻看时问 daemon 画面第一行在哪条命令里。一次只问一个。
    fn refresh_sticky(&mut self, w: WindowId, fx: &mut Vec<Effect>) {
        let Some(win) = self.windows.get_mut(&w) else {
            return;
        };
        if win.top.is_none() {
            if win.sticky.take().is_some() {
                fx.push(Effect::RedrawCanvas(w));
            }
            return;
        }
        let asking =
            |f: &(WindowId, String, u64, CommandKey)| (f.0, f.3) == (w, CommandKey::Sticky);
        if self.finding.iter().any(asking) {
            win.sticky_again = true;
            return;
        }
        let pressed = |f: &(WindowId, String, u64, CommandKey)| f.3.pressed();
        if self.finding.iter().any(pressed) {
            // 用户按的键还没答：答完再问。
            win.sticky_again = true;
            return;
        }
        win.sticky_again = false;
        let epoch = self
            .mirrors
            .get(win.selected.as_deref().unwrap_or_default())
            .and_then(|m| Some(m.history()?.epoch));
        win.sticky_at = win.top.zip(epoch);
        self.find_command(w, CommandKey::Sticky, fx);
    }

    fn on_sticky(
        &mut self,
        w: WindowId,
        pane: &str,
        asked: u64,
        c: CommandInfo,
        fx: &mut Vec<Effect>,
    ) {
        let epoch = self.mirror(w).and_then(|m| Some(m.history()?.epoch));
        let Some(win) = self.windows.get_mut(&w) else {
            return;
        };
        let fresh =
            win.selected.as_deref() == Some(pane) && epoch == Some(c.epoch) && asked == c.epoch;
        let sticky = c.mark.filter(|_| fresh).and_then(|mark| {
            let top = win.top?;
            // 提示符就在第一行（或下面）、输出在画面之前就结束了：不用提示。
            let end = c.output.map(|o| o.end_row);
            let inside = c.row < top && (mark.running || end.is_some_and(|e| e > top));
            let failed = mark.exit.filter(|e| !matches!(e, 0 | 130 | 141));
            let text = match c
                .text
                .lines()
                .next()
                .map(str::trim)
                .filter(|t| !t.is_empty())
            {
                Some(t) => format!("$ {}", command_label(t)),
                None => tr!("$ （命令）").into(),
            };
            let text = match failed {
                Some(code) => format!("✕ {code}  {text}"),
                None => text,
            };
            inside.then_some((c.row, text))
        });
        if win.sticky != sticky {
            win.sticky = sticky;
            fx.push(Effect::RedrawCanvas(w));
        }
        if std::mem::take(&mut win.sticky_again) {
            self.refresh_sticky(w, fx);
        }
    }

    /// PR 上失败的 check 交给这个 worktree 里的 agent（S6d）：选中的优先，其次最近看过的。只预填，用户确认才发。
    fn fix_checks(&mut self, w: WindowId, worktree: &str, fx: &mut Vec<Effect>) {
        let Some(pr) = self
            .worktrees
            .iter()
            .find(|t| t.id == worktree)
            .and_then(|t| t.pr.clone())
            .filter(|p| p.failed > 0)
        else {
            return;
        };
        let selected = self.selected(w).map(str::to_string);
        let mut agents: Vec<&PaneView> = self
            .panes
            .iter()
            .filter(|p| p.worktree == worktree && p.alive)
            .filter(|p| {
                p.status
                    .as_ref()
                    .is_some_and(|s| s.state != AgentState::None)
            })
            .collect();
        let rank = |p: &&PaneView| {
            let picked = selected.as_deref() == Some(p.id.as_str());
            (
                !picked,
                self.recent
                    .iter()
                    .position(|r| *r == p.id)
                    .map_or(usize::MAX, |i| usize::MAX - 1 - i),
            )
        };
        agents.sort_by_key(rank);
        let Some(target) = agents.first().map(|p| p.id.clone()) else {
            self.toast(w, tr!(" 这个 worktree 里没有 agent ").into(), fx);
            return;
        };
        let names: Vec<String> = pr
            .failed_names
            .iter()
            .map(|n| crate::handoff::redact(n).0)
            .collect();
        let text = tr!(
            "PR #{n} 上这些 check 失败了：{names}。\n用 `gh pr checks {n}` 看是哪一步、日志说了什么，找出原因并修好。",
            names = names.join(tr!("、")),
            n = pr.number
        );
        let note = tr!(
            "PR #{number} 的 {failed} 个失败 check",
            number = pr.number,
            failed = pr.failed
        );
        fx.push(Effect::HandOff {
            window: w,
            target,
            text,
            note,
        });
    }

    /// 交给哪个 agent：同一个 worktree（没有 worktree 时同一个目录）里活着的、检测到 agent 的 pane，最近看过的在前。
    fn hand_off_targets(&self, from: &str) -> Vec<String> {
        let Some(src) = self.pane(from) else {
            return Vec::new();
        };
        let place = |p: &PaneView| match p.worktree.as_str() {
            "" => match p.dir.as_str() {
                "" => p.cwd.clone(),
                d => d.to_string(),
            },
            w => format!("\0{w}"),
        };
        let here = place(src);
        let mut out: Vec<&PaneView> = self
            .panes
            .iter()
            .filter(|p| p.id != from && p.alive && !here.is_empty() && place(p) == here)
            .filter(|p| {
                p.status
                    .as_ref()
                    .is_some_and(|s| s.state != AgentState::None)
            })
            .collect();
        let seen = |p: &&PaneView| self.recent.iter().position(|r| *r == p.id);
        out.sort_by_key(|p| std::cmp::Reverse(seen(p)));
        out.into_iter().map(|p| p.id.clone()).collect()
    }

    fn hand_off(&mut self, w: WindowId, pane: String, c: CommandInfo, fx: &mut Vec<Effect>) {
        let targets = self.hand_off_targets(&pane);
        let Some(target) = targets.first().cloned() else {
            return self.toast(w, tr!("这个 worktree 里没有 agent").into(), fx);
        };
        let mark = c.mark.unwrap_or_default();
        let dir = self
            .pane(&pane)
            .map_or(String::new(), |p| match p.dir.as_str() {
                "" => p.cwd.clone(),
                d => d.to_string(),
            });
        let mut h = HandOff {
            target,
            others: targets.len() - 1,
            dir,
            command: c.text,
            exit: mark.exit,
            running: mark.running,
            skipped: 0,
        };
        let Some(o) = c
            .output
            .filter(|o| (o.start_row, o.start_col) != (o.end_row, o.end_col))
        else {
            let known = c.output.is_some();
            return self.deliver_hand_off(w, h, known.then_some(""), fx);
        };
        // 只取最后那一段：失败的原因多半在最后。
        let from = o
            .start_row
            .max(o.end_row.saturating_sub(crate::handoff::MAX_LINES));
        h.skipped = from - o.start_row;
        let fetch = TextFetch {
            pane,
            epoch: c.epoch,
            start_row: from,
            start_col: if from == o.start_row { o.start_col } else { 0 },
            end_row: o.end_row,
            end_col: o.end_col,
            block: false,
        };
        self.ask_text(fetch, w, false, Some(Label::HandOff(Box::new(h))), fx);
    }

    fn deliver_hand_off(
        &mut self,
        w: WindowId,
        h: HandOff,
        output: Option<&str>,
        fx: &mut Vec<Effect>,
    ) {
        let (output, cut) = match output {
            Some(o) => {
                let (kept, cut) = crate::handoff::tail(o);
                (Some(kept), cut as u64)
            }
            None => (None, 0),
        };
        let ran = crate::handoff::Ran {
            dir: &h.dir,
            command: &h.command,
            exit: h.exit,
            running: h.running,
            output,
            skipped: h.skipped + cut,
        };
        let (text, hidden) = crate::handoff::message(&ran);
        let mut note = Vec::new();
        if hidden > 0 {
            note.push(tr!("隐去了 {hidden} 处像密钥的内容", hidden = hidden));
        }
        if h.others > 0 {
            note.push(tr!(
                "同一个 worktree 里还有 {others} 个 agent",
                others = h.others
            ));
        }
        fx.push(Effect::HandOff {
            window: w,
            target: h.target,
            text,
            note: note.join(tr!("；")),
        });
    }

    fn find_open(&mut self, w: WindowId, fx: &mut Vec<Effect>) {
        if self.conn != ConnState::Connected {
            return;
        }
        let Some((range, rows)) = self
            .mirror(w)
            .and_then(|m| Some((m.history()?, u64::from(m.grid()?.rows))))
        else {
            return;
        };
        self.next_find += 1;
        let id = self.next_find;
        if let Some(win) = self.windows.get_mut(&w)
            && let Some(pane) = &win.selected
        {
            let bottom = win.top.unwrap_or(range.end) + rows;
            let find = Find::new(pane, &win.last_find, win.find_regex, range, (bottom, 0));
            win.find = Some((id, find));
            fx.push(Effect::RedrawSidebar);
            self.run_find(w, None, fx);
            self.find_command(w, CommandKey::FindScope, fx);
        }
    }

    /// 查找往前推一步：收下结果、要下一批、走到等着的那一处。
    fn run_find(&mut self, w: WindowId, hits: Option<&FindHits>, fx: &mut Vec<Effect>) {
        let Some(win) = self.windows.get_mut(&w) else {
            return;
        };
        let Some((_, f)) = &mut win.find else { return };
        let before = f.status();
        if hits.is_some_and(|h| !f.on_hits(h)) {
            return;
        }
        self.next_find += 1;
        if let Some(fetch) = f.next_fetch(self.next_find) {
            fx.push(Effect::Send(Frame::FindFetch(fetch)));
        }
        let arrived = f.advance();
        if f.status() != before {
            fx.push(Effect::RedrawSidebar);
        }
        fx.push(Effect::RedrawCanvas(w));
        if self.listing(w) {
            let height = self.list_height(w);
            return self.with_list(w, fx, |f| {
                if arrived.is_some() {
                    f.show_current(height);
                }
            });
        }
        let Some(((row, _), _)) = arrived else { return };
        let Some((end, rows)) = self.mirror(w).and_then(|m| {
            let visible = self.windows.get(&w)?.visible(m.grid()?).1;
            Some((m.history()?.end, u64::from(visible)))
        }) else {
            return;
        };
        let top = self.windows[&w].top.unwrap_or(end);
        // 已经看得见就不动画面。
        if !(top..top + rows).contains(&row) {
            self.scroll(w, ScrollBy::To(row.saturating_sub(rows / 2)), fx);
        }
    }

    /// 查找的弹层该写什么。
    pub fn find_view(&self, w: WindowId) -> Option<FindView> {
        let (id, f) = self.windows.get(&w)?.find.as_ref()?;
        Some(FindView {
            id: *id,
            text: f.text().into(),
            status: match f.text().is_empty() {
                true => self.bookmark_status(w),
                false if f.list.is_some() => tr!("{status} · 只看匹配的行", status = f.status()),
                false => f.status(),
            },
            regex: f.is_regex(),
            list: f.list.is_some(),
            scope: f.scope().map(|(label, on)| (label.into(), on)),
        })
    }

    /// 画面上的各处命中，与现在这一处。`[行, 起, 止)`。
    pub fn found_cells(&self, w: WindowId) -> (Vec<[u16; 3]>, Vec<[u16; 3]>) {
        if self.listing(w) {
            return self.list_found(w);
        }
        let mut out = (Vec::new(), Vec::new());
        let (Some(win), Some(m)) = (self.windows.get(&w), self.mirror(w)) else {
            return out;
        };
        let (Some((_, f)), Some(grid), Some(range)) = (&win.find, m.grid(), m.history()) else {
            return out;
        };
        let top = win.top.unwrap_or(range.end);
        let current = f.current();
        for hit in f.within(top..top + u64::from(grid.rows)) {
            let span = Span {
                start: hit.0,
                end: hit.1,
                block: false,
            };
            let rows = span.start.0.max(top)..=span.end.0.min(top + u64::from(grid.rows) - 1);
            for at in rows {
                let cells = span.columns(at, grid.cols);
                let cells = [(at - top) as u16, cells.start as u16, cells.end as u16];
                if Some(*hit) == current {
                    out.1.push(cells);
                } else {
                    out.0.push(cells);
                }
            }
        }
        out
    }

    /// 各窗口选中的、还在屏幕上的格子现在是什么样（一帧前后各看一次，变了就取消选区）。
    fn picked(&self, pane: &str) -> Vec<(WindowId, u64, Vec<RenderCell>)> {
        let Some(m) = self.mirrors.get(pane) else {
            return Vec::new();
        };
        let Some(end) = m.history().map(|h| h.end) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (id, w) in &self.windows {
            let Some(span) = w
                .selection
                .as_ref()
                .filter(|_| w.selected.as_deref() == Some(pane))
                .and_then(Selection::span)
            else {
                continue;
            };
            let rows = m.grid().map_or(0, |g| u64::from(g.rows));
            for at in span.start.0.max(end)..=span.end.0.min(end + rows) {
                if let Some((cells, _)) = m.line(at) {
                    let range = span.columns(at, cells.len() as u16);
                    out.push((*id, at, cells[range].to_vec()));
                }
            }
        }
        out
    }

    /// 选中的内容还是原来的吗？不是就取消：复制出来的不能和高亮的不一样。
    /// `moved`：这一帧滚进历史的行里哪些变过；None（快照）= 不知道，滚走的都当作变了。
    fn check_selections(
        &mut self,
        pane: &str,
        before: Vec<(WindowId, u64, Vec<RenderCell>)>,
        moved: Option<&[u64]>,
        fx: &mut Vec<Effect>,
    ) {
        let Some(m) = self.mirrors.get(pane) else {
            return;
        };
        let range = m.history();
        for (id, w) in &mut self.windows {
            if w.selected.as_deref() != Some(pane) {
                continue;
            }
            let Some(s) = &w.selection else { continue };
            let Some(span) = s.span() else {
                // 按下了还没拖：行号作废时也得重来。
                if range.is_none_or(|r| r.epoch != s.epoch) {
                    w.selection = None;
                }
                continue;
            };
            let valid = range.is_some_and(|r| {
                r.epoch == s.epoch
                    && span.start.0 >= r.first
                    && before.iter().filter(|(w, ..)| w == id).all(|(_, at, old)| {
                        if *at < r.end {
                            return moved.is_some_and(|changed| !changed.contains(at));
                        }
                        m.line(*at).is_some_and(|(cells, _)| {
                            cells[span.columns(*at, cells.len() as u16)] == old[..]
                        })
                    })
            });
            if !valid {
                w.selection = None;
                fx.push(Effect::RedrawCanvas(*id));
            }
        }
    }

    /// 竖直滚轮归谁：翻看中或用户按着 Shift → 翻看；程序要鼠标 → 程序；备用屏 → 方向键；其余翻看。
    fn wheel(
        &mut self,
        w: WindowId,
        mouse: MouseInput,
        lines: u8,
        local: bool,
        fx: &mut Vec<Effect>,
    ) {
        let up = mouse.button == 4;
        let (level, keys) = self
            .mirror(w)
            .map_or((0, false), |m| (m.mouse(), m.alternate_scroll()));
        if !local && !self.scrolled(w) {
            if level > 0 {
                return self.mouse(w, mouse, fx);
            }
            if keys {
                let key = if up { NamedKey::Up } else { NamedKey::Down };
                for _ in 0..lines {
                    let key = KeyInput {
                        key: key as i32,
                        ..Default::default()
                    };
                    self.input(w, pane_input::Event::Key(key), fx);
                }
                return;
            }
        }
        let n = i64::from(lines);
        self.scroll(w, ScrollBy::Lines(if up { n } else { -n }), fx);
    }

    /// 翻看这个 pane 的各窗口看得见哪些行。
    fn browsed(&self, pane: &str) -> Vec<std::ops::Range<u64>> {
        self.windows
            .values()
            .filter(|w| w.selected.as_deref() == Some(pane))
            .filter_map(|w| {
                let rows = self.mirrors.get(pane)?.grid()?.rows;
                w.top.map(|top| top..top + u64::from(rows))
            })
            .collect()
    }

    /// 「只看匹配的行」的各窗口看得见的行。
    fn listed_rows(&self, pane: &str) -> Vec<Vec<u64>> {
        self.windows
            .iter()
            .filter(|(w, x)| x.selected.as_deref() == Some(pane) && self.listing(**w))
            .map(|(w, x)| {
                let mut rows: Vec<u64> = self.listed(*w).into_iter().map(|(row, _)| row).collect();
                let list = x.find.as_ref().and_then(|(_, f)| f.list.as_ref());
                rows.extend(list.iter().flat_map(|l| &l.copying));
                rows.sort_unstable();
                rows.dedup();
                rows
            })
            .collect()
    }

    /// 翻看要用的行还没有的：去要一批。
    fn fetch_history(&mut self, pane: &str, fx: &mut Vec<Effect>) {
        let views = self.browsed(pane);
        let lists = self.listed_rows(pane);
        let connected = self.conn == ConnState::Connected;
        let Some(m) = self.mirrors.get_mut(pane) else {
            return;
        };
        // 比预取的多留一些：来回滚几下不用重新取。
        m.keep = views
            .iter()
            .map(|v| {
                let margin = 4 * (v.end - v.start);
                v.start.saturating_sub(margin)..v.end + margin
            })
            .chain(lists.iter().flatten().map(|row| *row..*row + 1))
            .collect();
        let m = &mut *m;
        m.cache.prune(&m.keep);
        let Some(range) = m.history().filter(|_| connected && !m.is_stale()) else {
            return;
        };
        for view in views {
            let margin = 2 * (view.end - view.start);
            if let Some(f) = m.cache.want(pane, range, view, margin) {
                fx.push(Effect::Send(Frame::HistoryFetch(f)));
                return;
            }
        }
        for rows in lists {
            if let Some(f) = m.cache.want_only(pane, range, &rows) {
                fx.push(Effect::Send(Frame::HistoryFetch(f)));
                return;
            }
        }
    }

    fn on_history(&mut self, h: HistoryRows, fx: &mut Vec<Effect>) {
        if self.conn != ConnState::Connected {
            return;
        }
        let Some(m) = self.mirrors.get_mut(&h.pane) else {
            return;
        };
        if m.apply_history(&h) {
            for (id, w) in &self.windows {
                let seen = w.top.is_some() || self.listing(*id);
                if w.selected.as_deref() == Some(h.pane.as_str()) && seen {
                    fx.push(Effect::RedrawCanvas(*id));
                }
            }
        }
        let windows: Vec<WindowId> = self.windows.keys().copied().collect();
        for w in windows {
            if self.selected(w) == Some(h.pane.as_str()) {
                self.finish_list_copy(w, fx);
            }
        }
        self.fetch_history(&h.pane, fx);
    }

    /// 屏幕来了一帧：翻看的位置夹进新的范围；`written`：有行变了，停着不动的记下「底下有新输出」。
    fn keep_place(&mut self, pane: &str, written: bool, fx: &mut Vec<Effect>) {
        let range = self.mirrors.get(pane).and_then(ScreenMirror::history);
        let mut browsing = false;
        for w in self.windows.values_mut() {
            if w.selected.as_deref() != Some(pane) {
                continue;
            }
            // 列着匹配的行也要取历史。
            browsing |= w.find.as_ref().is_some_and(|(_, f)| f.list.is_some());
            let Some(top) = w.top else { continue };
            w.top = range
                .map(|r| top.max(r.first))
                .filter(|top| range.is_some_and(|r| *top < r.end));
            w.behind = w.top.is_some() && (w.behind || written);
            browsing = true;
        }
        if browsing {
            if let Some(m) = self.mirrors.get_mut(pane) {
                m.cache.retry();
            }
            self.fetch_history(pane, fx);
        }
        let watching: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(_, w)| w.selected.as_deref() == Some(pane))
            .map(|(id, _)| *id)
            .collect();
        for w in watching {
            let win = &self.windows[&w];
            let now = win.top.zip(range.map(|r| r.epoch));
            if win.sticky_at != now {
                self.refresh_sticky(w, fx);
            }
        }
    }

    /// 窗口画默认前景、背景、光标用的颜色（`0xRRGGBB`）。之后的每次订阅都带上它。
    pub fn set_theme(&mut self, fg: u32, bg: u32, cursor: u32) {
        self.theme = Some(ThemeColors { fg, bg, cursor });
    }

    /// 这个窗口显示的 pane 的镜像（光标样式、整屏反显、超链接在它上面）。
    pub fn mirror(&self, w: WindowId) -> Option<&ScreenMirror> {
        let id = self.windows.get(&w)?.selected.as_deref()?;
        self.mirrors.get(id)
    }

    pub fn conn(&self) -> ConnState {
        self.conn
    }

    pub fn panes(&self) -> &[PaneView] {
        &self.panes
    }

    pub fn selected(&self, w: WindowId) -> Option<&str> {
        self.windows.get(&w)?.selected.as_deref()
    }

    /// 收件箱，新到旧。
    pub fn inbox(&self) -> &[AttentionItem] {
        &self.inbox
    }

    /// 挂起的 Feed 请求，id 升序。
    pub fn feeds(&self) -> &[FeedRequest] {
        &self.feed
    }

    pub fn feeds_for(&self, pane: &str) -> Vec<&FeedRequest> {
        self.feed.iter().filter(|f| f.pane == pane).collect()
    }

    pub fn inbox_unread(&self) -> usize {
        self.inbox.iter().filter(|i| !i.read).count()
    }

    pub fn is_unread(&self, w: WindowId, pane: &str) -> bool {
        let (Some(win), Some(p)) = (self.windows.get(&w), self.pane(pane)) else {
            return false;
        };
        let watching = win.selected.as_deref() == Some(pane);
        if let Some(st) = &p.status {
            // 选中且窗口有焦点：正在看（MarkSeen 已发出，等 daemon 的补丁）。
            return st.unread() && !(watching && self.focused == Some(w));
        }
        !watching && p.out_seq > win.seen.get(pane).copied().unwrap_or(0)
    }

    /// 握手用的 (instance, epoch)：同一实例时 daemon 只补发错过的补丁。
    pub fn resume(&self) -> Option<(String, u64)> {
        Some((self.instance.clone()?, self.epoch))
    }

    fn pane(&self, id: &str) -> Option<&PaneView> {
        self.panes.iter().find(|p| p.id == id)
    }

    pub fn handle(&mut self, ev: Event) -> Vec<Effect> {
        let mut fx = self.handle_event(ev);
        self.report_focus(&mut fx);
        fx
    }

    /// 「正在看的 pane」（有焦点的窗口选中的 pane）变了就告诉 daemon：Feed 据此立即交还（S2b）。
    fn report_focus(&mut self, fx: &mut Vec<Effect>) {
        if self.conn != ConnState::Connected {
            self.focus_sent = None;
            return;
        }
        let watched = self
            .focused
            .and_then(|w| self.windows.get(&w))
            .and_then(|w| w.selected.clone())
            .unwrap_or_default();
        if self.focus_sent.as_deref() == Some(watched.as_str()) {
            return;
        }
        let cmd = command_envelope::Command::SetFocus(SetFocus {
            pane: watched.clone(),
        });
        if self.command(cmd, fx).is_some() {
            self.focus_sent = Some(watched.clone());
            // 同一个变化也告诉程序（开了焦点上报 `?1004` 的才会收到，daemon 判断）：旧的失焦、
            // 新的得焦。按「程序眼里谁有焦点」算，不按连接算：重连之后同一个 pane 不再收一次得焦。
            if self.focus_told != watched {
                let before = std::mem::replace(&mut self.focus_told, watched.clone());
                for (pane, focused) in [(before, false), (watched, true)] {
                    if self.pane(&pane).is_some_and(|p| p.alive) {
                        fx.push(Effect::Send(Frame::PaneInput(PaneInput {
                            pane,
                            event: Some(pane_input::Event::Focus(focused)),
                        })));
                    }
                }
            }
        }
    }

    fn handle_event(&mut self, ev: Event) -> Vec<Effect> {
        let mut fx = Vec::new();
        match ev {
            Event::Connected(s) => self.on_connected(s, &mut fx),
            Event::Disconnected => {
                self.conn = ConnState::Disconnected;
                // 等着的 Compose 上下文：交回失败（不然占位一直「正在取」）。
                let why = tr!("和 daemon 的连接断了，再选一次");
                let compose: Vec<(WindowId, String)> = self
                    .texts
                    .drain(..)
                    .filter_map(|(_, w, _, label)| match label {
                        Some(Label::Compose(t)) => Some((w, t)),
                        _ => None,
                    })
                    .chain(self.compose_tokens.drain(..))
                    .collect();
                for (window, token) in compose {
                    fx.push(Effect::ComposeContext {
                        window,
                        token,
                        result: Err(why.into()),
                    });
                }
                self.finding.clear();
                self.pending_close.clear();
                self.pending_undo.clear();
                for w in self.windows.values_mut() {
                    w.find = None;
                }
                // 旧流的 seq 作废：重连后只接受新快照。
                for m in self.mirrors.values_mut() {
                    m.reset();
                }
                self.backoff = BACKOFF_START;
                fx.push(Effect::Reconnect {
                    after: self.backoff,
                });
                fx.push(Effect::RedrawSidebar);
                for w in self.windows.keys() {
                    fx.push(Effect::RedrawCanvas(*w));
                }
            }
            Event::ConnectStopped => {
                self.conn = ConnState::Stopped;
                fx.push(Effect::RedrawSidebar);
                for w in self.windows.keys() {
                    fx.push(Effect::RedrawCanvas(*w));
                }
            }
            Event::ReconnectFailed => {
                self.backoff = (self.backoff * 2).min(BACKOFF_MAX);
                fx.push(Effect::Reconnect {
                    after: self.backoff,
                });
            }
            Event::Patch(p) => self.on_patch(p, &mut fx),
            Event::Activity(a) => self.on_activity(a, &mut fx),
            Event::WindowOpened { window, cols, rows } => {
                let seen = self
                    .panes
                    .iter()
                    .map(|p| (p.id.clone(), p.out_seq))
                    .collect();
                self.windows.insert(
                    window,
                    Window {
                        host: window,
                        seen,
                        cols,
                        rows,
                        ..Window::default()
                    },
                );
                (self.focused, self.last_focused) = (Some(window), Some(window));
                self.ensure_selections(&mut fx);
                fx.push(Effect::RedrawSidebar);
            }
            Event::Split {
                window,
                from,
                show,
                argv,
                cwd,
                tab,
            } => {
                let Some(near) = self.windows.get(&from) else {
                    return fx;
                };
                // 点「并」的时候它刚好没了：别拿一个新 shell 充数。
                let known = show.as_ref().is_none_or(|id| self.pane(id).is_some());
                let view = Window {
                    host: near.host,
                    waiting: true,
                    seen: near.seen.clone(),
                    ..Window::default()
                };
                let (pane, size) = (near.selected.clone(), (near.cols, near.rows));
                self.windows.insert(window, view);
                match show {
                    _ if !known => self.give_up_waiting(window, &mut fx),
                    Some(id) => self.set_selection(window, Some(id), &mut fx),
                    None => {
                        self.new_pane(window, pane, size, argv, cwd, String::new(), tab, &mut fx)
                    }
                }
                fx.push(Effect::RedrawSidebar);
            }
            Event::Restored { window, host, pane } => {
                // 连着的时候（`berth layout open` 开的窗口）：照常选中，订阅它；启动时快照还没到，到了再一起订阅。
                let live = self.conn == ConnState::Connected && self.pane(&pane).is_some();
                let win = self.windows.entry(window).or_default();
                win.host = host;
                match live {
                    true => self.set_selection(window, Some(pane), &mut fx),
                    false => {
                        win.selected = Some(pane.clone());
                        self.mirrors.entry(pane).or_default();
                    }
                }
            }
            Event::ViewKept(window) => self.stay(window, &mut fx),
            Event::Say { window, text } => self.toast_near(window, text, &mut fx),
            Event::Daemon(c) => {
                self.command(c, &mut fx);
            }
            Event::WindowClosed(window) => {
                let shown = self.windows.get(&window).and_then(|w| w.selected.clone());
                self.set_selection(window, None, &mut fx);
                self.windows.remove(&window);
                if self.focused == Some(window) {
                    self.focused = None;
                }
                // 还在显示同一个 pane 的窗口重新判断尺寸归属（剩一个时它就是唯一的观看者）。
                if let Some(pane) = shown {
                    let viewers: Vec<WindowId> = self
                        .windows
                        .iter()
                        .filter(|(_, w)| w.selected.as_deref() == Some(pane.as_str()))
                        .map(|(id, _)| *id)
                        .collect();
                    for w in viewers {
                        self.resize_if_owner(w, &mut fx);
                    }
                }
            }
            Event::ThemeChanged => {
                let panes: Vec<String> = self.mirrors.keys().cloned().collect();
                for pane in panes {
                    self.subscribe(&pane, &mut fx);
                }
            }
            Event::WindowFocused(window) => {
                if self.windows.contains_key(&window) {
                    (self.focused, self.last_focused) = (Some(window), Some(window));
                    self.resize_if_owner(window, &mut fx);
                    self.mark_seen(window, false, true, &mut fx);
                    fx.push(Effect::RedrawSidebar);
                }
            }
            Event::WindowBlurred(window) => {
                if self.focused == Some(window) {
                    self.focused = None;
                    fx.push(Effect::RedrawSidebar);
                }
            }
            Event::NoticePressed(nid) => {
                let Some(id) = nid
                    .strip_prefix("item-")
                    .and_then(|s| s.parse::<u64>().ok())
                else {
                    return fx;
                };
                let Some(item) = self.inbox.iter().find(|i| i.id == id).cloned() else {
                    return fx;
                };
                let window = self.front();
                if let Some(w) = window
                    && self.pane(&item.pane).is_some()
                {
                    let w = self.show(w, item.pane.clone(), &mut fx);
                    self.mark_seen(w, true, true, &mut fx);
                    fx.push(Effect::RaiseWindow(w));
                }
                if !item.read {
                    let cmd = command_envelope::Command::MarkRead(MarkRead {
                        ids: vec![id],
                        unread: false,
                    });
                    self.command(cmd, &mut fx);
                }
            }
            Event::AnswerFeed {
                id,
                decision,
                answers,
            } => {
                let cmd = command_envelope::Command::AnswerFeed(AnswerFeed {
                    id,
                    decision: decision as i32,
                    answers: answers
                        .into_iter()
                        .map(|(question, labels)| FeedAnswer { question, labels })
                        .collect(),
                    message: String::new(),
                });
                self.command(cmd, &mut fx);
            }
            Event::OpenInboxItem { window, id } => {
                let Some(item) = self.inbox.iter().find(|i| i.id == id).cloned() else {
                    return fx;
                };
                if self.windows.contains_key(&window) && self.pane(&item.pane).is_some() {
                    let w = self.show(window, item.pane.clone(), &mut fx);
                    self.mark_seen(w, true, true, &mut fx);
                }
                if !item.read {
                    let cmd = command_envelope::Command::MarkRead(MarkRead {
                        ids: vec![id],
                        unread: false,
                    });
                    self.command(cmd, &mut fx);
                }
            }
            Event::FixChecks { window, worktree } => self.fix_checks(window, &worktree, &mut fx),
            Event::Select { window, pane } => {
                if self.windows.contains_key(&window) && self.pane(&pane).is_some() {
                    let w = self.show(window, pane, &mut fx);
                    // 点选本身就是在看（点侧栏时画布会失焦）。
                    self.mark_seen(w, true, true, &mut fx);
                }
            }
            Event::Screen(frame) => self.on_screen(frame, &mut fx),
            Event::History(h) => self.on_history(h, &mut fx),
            Event::Pointer {
                window,
                what,
                y,
                cell,
                edge,
            } => self.pointer(window, what, y, (cell, edge), &mut fx),
            Event::Hover { window, at } => {
                // 鼠标换了一块：重画（成功的块的用时悬停才写）。块只算一次：新旧两个位置各落在哪一块。
                let spans = self.blocks(window);
                let which = |y: Option<u16>| {
                    y.and_then(|y| spans.iter().position(|b| (b.top..b.end).contains(&y)))
                };
                let before = which(
                    self.windows
                        .get(&window)
                        .and_then(|w| w.hover)
                        .map(|(y, _)| y),
                );
                let after = which(at.map(|(y, _)| y));
                if let Some(win) = self.windows.get_mut(&window) {
                    win.hover = at;
                    self.find_link(window, &mut fx);
                    if after != before {
                        fx.push(Effect::RedrawCanvas(window));
                    }
                }
            }
            Event::ProgramClipboard(c) => self.on_program_clipboard(c, &mut fx),
            Event::OpenUrl(o) => {
                // 正显示这个 pane 的窗口，否则有焦点的，否则随便一个。
                let window = self
                    .windows
                    .keys()
                    .copied()
                    .find(|w| self.selected(*w) == Some(o.pane.as_str()))
                    .or_else(|| self.front());
                if let Some(window) = window {
                    fx.push(Effect::OpenLink { window, url: o.url });
                }
            }
            Event::ToastExpired { window, id } => {
                if let Some(win) = self.windows.get_mut(&window)
                    && win.toast.as_ref().is_some_and(|(i, _)| *i == id)
                {
                    win.toast = None;
                    fx.push(Effect::RedrawCanvas(window));
                    fx.push(Effect::RedrawSidebar);
                }
            }
            Event::Copy(window) => self.copy(window, false, &mut fx),
            Event::SelectionText(t) => self.on_text(t, &mut fx),
            Event::Command { window, key } => self.find_command(window, key, &mut fx),
            Event::SelectBlock { window, y } => {
                self.select_block(window, y, &mut fx);
            }
            Event::ComposeContext {
                window,
                selection,
                token,
            } => self.compose_context(window, selection, token, &mut fx),
            Event::CommandFound(c) => self.on_command(c, &mut fx),
            Event::FindOpen(window) => self.find_open(window, &mut fx),
            // 列着的时候先回到原文，再关一次才关掉查找。
            Event::FindClose(window) if self.listing(window) => {
                self.list_leave(window, false, &mut fx);
                self.hold_back(window, NamedKey::Escape as i32);
            }
            Event::FindOption { window, what } => self.find_option(window, what, &mut fx),
            Event::FindShow(window) => self.list_leave(window, true, &mut fx),
            Event::FindClose(window) => {
                if let Some(win) = self.windows.get_mut(&window) {
                    win.find = None;
                    fx.push(Effect::RedrawCanvas(window));
                    fx.push(Effect::RedrawSidebar);
                }
            }
            Event::FindText { window, text } => {
                if let Some(win) = self.windows.get_mut(&window)
                    && let Some((_, f)) = &mut win.find
                    && f.text() != text
                {
                    f.set_text(&text);
                    win.last_find = text;
                    self.run_find(window, None, &mut fx);
                }
            }
            Event::ToggleBookmark(window) => self.toggle_bookmark(window, &mut fx),
            Event::FindStep { window, up } => {
                // 没有要找的：在书签之间走。
                let find = self.windows.get(&window).and_then(|w| w.find.as_ref());
                if find.is_some_and(|(_, f)| f.text().is_empty()) {
                    self.step_bookmark(window, up, &mut fx);
                    return fx;
                }
                if let Some((_, f)) = self.windows.get_mut(&window).and_then(|w| w.find.as_mut()) {
                    f.step(up);
                    self.run_find(window, None, &mut fx);
                }
            }
            Event::Found(h) => {
                let all: Vec<WindowId> = self.windows.keys().copied().collect();
                for w in all {
                    self.run_find(w, Some(&h), &mut fx);
                }
            }
            Event::Scroll { window, by } => self.scroll(window, by, &mut fx),
            Event::Wheel {
                window,
                mouse,
                lines,
                local,
            } => self.wheel(window, mouse, lines, local, &mut fx),
            Event::CanvasResized { window, cols, rows } => {
                if let Some(win) = self.windows.get_mut(&window) {
                    win.cols = cols;
                    win.rows = rows;
                    self.resize_if_owner(window, &mut fx);
                }
            }
            Event::Key { window, key } if self.listing(window) => {
                self.list_key(window, &key, &mut fx);
            }
            // 列着的时候不送给程序：看到的不是它的画面。
            Event::Text { window, .. } | Event::Paste { window, .. } if self.listing(window) => {}
            Event::Key { window, key } => {
                if self.held_back(window, &key, &mut fx) {
                    return fx;
                }
                // 松开（kind 2）只在程序要时发。旧的 daemon 不认识事件类型，会把松开当成又按了一次；
                // 它们也不会在屏幕帧里说「要松开」，所以这一条同时挡住了它们。
                let release = key.kind == 2;
                if !release {
                    self.follow(window, &mut fx);
                }
                if !release || self.mirror(window).is_some_and(ScreenMirror::key_release) {
                    self.input(window, pane_input::Event::Key(key), &mut fx);
                }
            }
            Event::Text { window, text } => {
                if let Some(win) = self.windows.get_mut(&window) {
                    win.esc_closes = false;
                }
                self.follow(window, &mut fx);
                self.input(window, pane_input::Event::Text(text), &mut fx)
            }
            Event::Paste {
                window,
                pane,
                text,
                confirmed,
            } => {
                if self.selected(window) != Some(pane.as_str()) {
                    return fx;
                }
                // 没有括号粘贴时，每个换行都等于按一次回车。旧 daemon 不说开没开，不问。
                let runs = self
                    .mirror(window)
                    .is_some_and(|m| m.history().is_some() && !m.bracketed_paste());
                if runs && !confirmed && text.contains(['\n', '\r']) {
                    fx.push(Effect::ConfirmPaste { window, pane, text });
                    return fx;
                }
                self.follow(window, &mut fx);
                self.input(window, pane_input::Event::Paste(text), &mut fx)
            }
            Event::Mouse { window, mouse } => self.mouse(window, mouse, &mut fx),
            Event::CellSize {
                window,
                width,
                height,
            } => {
                if let Some(win) = self.windows.get_mut(&window)
                    && win.cell != (width, height)
                {
                    win.cell = (width, height);
                    self.resize_if_owner(window, &mut fx);
                }
            }
            Event::NewPane {
                window,
                argv,
                cwd,
                worktree,
            } => {
                let Some(win) = self.windows.get(&window) else {
                    return fx;
                };
                let (near, size) = (win.selected.clone(), (win.cols, win.rows));
                self.new_pane(
                    window,
                    near,
                    size,
                    argv,
                    cwd,
                    worktree,
                    String::new(),
                    &mut fx,
                );
            }
            Event::Rename { pane, name } => {
                let cmd = command_envelope::Command::SetTitle(SetTitle { pane, title: name });
                self.command(cmd, &mut fx);
            }
            Event::Sleep { window, pane } => {
                let cmd = command_envelope::Command::SleepPane(SleepPane { pane });
                if let Some(id) = self.command(cmd, &mut fx) {
                    self.pending_marks.insert(id, window);
                }
            }
            Event::ClosePane(pane) => {
                let name = self.pane(&pane).map_or(String::new(), |p| p.name.clone());
                let cmd = command_envelope::Command::ClosePane(ClosePane {
                    pane,
                    grace_ms: 0,
                    undo: true,
                });
                if let (Some(cmd_id), Some(w)) = (self.command(cmd, &mut fx), self.focused) {
                    self.pending_close.insert(cmd_id, (w, name));
                }
            }
            Event::Restore {
                restore,
                discard,
                auto,
            } => {
                let cmd = command_envelope::Command::Restore(Restore {
                    restore,
                    discard,
                    auto,
                });
                self.command(cmd, &mut fx);
            }
            Event::UndoClose(window) => {
                let cmd = command_envelope::Command::UndoClose(UndoClose {
                    pane: String::new(),
                });
                if let Some(cmd_id) = self.command(cmd, &mut fx) {
                    self.pending_new.insert(cmd_id, window);
                    self.pending_undo.insert(cmd_id);
                }
            }
            Event::CommandRejected { cmd_id, message } => {
                if let Some(w) = self.pending_marks.remove(&cmd_id) {
                    self.toast(w, message, &mut fx);
                    return fx;
                }
                let window = self.pending_new.remove(&cmd_id);
                self.pending_close.remove(&cmd_id);
                let Some(window) = window else { return fx };
                if self.windows.get(&window).is_some_and(|w| w.waiting) {
                    // 分出来的一栏没等到它的 pane：在旁边说明原因，收起。
                    let beside = self.siblings(window).next().unwrap_or(window);
                    self.toast(beside, message, &mut fx);
                    self.give_up_waiting(window, &mut fx);
                } else if self.pending_undo.remove(&cmd_id) {
                    self.toast_near(window, message, &mut fx);
                }
            }
            Event::CommandAck {
                cmd_id,
                pane,
                undo_secs,
            } => {
                self.pending_marks.remove(&cmd_id);
                self.pending_undo.remove(&cmd_id);
                if let Some((window, name)) = self.pending_close.remove(&cmd_id)
                    && undo_secs > 0
                {
                    let text = tr!(
                        "已关闭 {name}（{undo_secs} 秒内可恢复：{UNDO_KEYS}）",
                        name = name,
                        undo_secs = undo_secs,
                        UNDO_KEYS = UNDO_KEYS
                    );
                    self.toast_near(window, text, &mut fx);
                }
                if let Some(window) = self.pending_new.remove(&cmd_id) {
                    self.await_pane(window, pane, &mut fx);
                }
            }
            Event::PaneStarted { window, pane } => self.await_pane(window, pane, &mut fx),
        }
        fx
    }

    /// 新建 pane，出现后在 `window` 里选中。`near`：落在这个 pane 的当前目录（daemon 知道的话）。
    #[allow(clippy::too_many_arguments)]
    fn new_pane(
        &mut self,
        window: WindowId,
        near: Option<String>,
        (cols, rows): (u16, u16),
        argv: Vec<String>,
        cwd: String,
        worktree: String,
        tab: String,
        fx: &mut Vec<Effect>,
    ) {
        // 画布还没布局（尺寸 0）时用 80×24，之后选中时会按画布改尺寸。
        let (cols, rows) = match cols == 0 || rows == 0 {
            true => (80, 24),
            false => (u32::from(cols), u32::from(rows)),
        };
        let cmd = command_envelope::Command::NewPane(NewPane {
            tab,
            title: String::new(),
            near: near.unwrap_or_default(),
            worktree,
            argv,
            cwd,
            cols,
            rows,
            env: Vec::new(),
        });
        match self.command(cmd, fx) {
            Some(cmd_id) => {
                self.pending_new.insert(cmd_id, window);
            }
            None => self.give_up_waiting(window, fx),
        }
    }

    /// 等的 pane 不会来了：有别的栏就收起这一栏，否则照常自己选一个。
    fn give_up_waiting(&mut self, w: WindowId, fx: &mut Vec<Effect>) {
        if !self.windows.get(&w).is_some_and(|x| x.waiting) {
            return;
        }
        if self.siblings(w).next().is_some() {
            self.leave(w, fx);
        } else {
            self.stay(w, fx);
        }
    }

    fn leave(&mut self, w: WindowId, fx: &mut Vec<Effect>) {
        if let Some(win) = self.windows.get_mut(&w) {
            (win.waiting, win.leaving) = (true, true);
            fx.push(Effect::ViewGone(w));
        }
    }

    /// 这一栏留着：没有东西看的话自己选一个。
    fn stay(&mut self, w: WindowId, fx: &mut Vec<Effect>) {
        if let Some(win) = self.windows.get_mut(&w) {
            (win.waiting, win.leaving) = (false, false);
            self.ensure_selections(fx);
        }
    }

    /// 没有哪一栏有焦点时（应用在后台）替它做主的：上次有焦点的那一栏。
    fn front(&self) -> Option<WindowId> {
        self.focused
            .or(self.last_focused.filter(|w| self.windows.contains_key(w)))
            .or_else(|| self.windows.keys().next().copied())
    }

    /// 同一个系统窗口里的其他栏。
    fn siblings(&self, w: WindowId) -> impl Iterator<Item = WindowId> + '_ {
        let host = self.windows.get(&w).map(|x| x.host);
        self.windows
            .iter()
            .filter(move |(id, x)| **id != w && Some(x.host) == host && !x.leaving)
            .map(|(id, _)| *id)
    }

    /// 与 `w` 同一个系统窗口、正显示 `pane` 的那一栏（可以是 `w` 自己）。
    pub fn view_showing(&self, w: WindowId, pane: &str) -> Option<WindowId> {
        std::iter::once(w)
            .chain(self.siblings(w))
            .find(|v| self.selected(*v) == Some(pane))
    }

    /// 在 `w` 里显示 `pane`；它已经在旁边的一栏里时焦点移过去，不重复显示。返回显示它的那一栏。
    /// 用户自己要看的（点选、点通知、点收件箱）：休眠着的唤醒。
    fn show(&mut self, w: WindowId, pane: String, fx: &mut Vec<Effect>) -> WindowId {
        if self.pane(&pane).is_some_and(|p| p.asleep) {
            let wake = WakePane { pane: pane.clone() };
            let cmd = command_envelope::Command::WakePane(wake);
            if let Some(id) = self.command(cmd, fx) {
                self.pending_marks.insert(id, w);
            }
        }
        match self.view_showing(w, &pane).filter(|v| *v != w) {
            Some(v) => {
                fx.push(Effect::FocusView(v));
                v
            }
            None => {
                self.set_selection(w, Some(pane), fx);
                w
            }
        }
    }

    /// 说话的那一栏已经收起时，换到有焦点的那一栏。
    fn toast_near(&mut self, w: WindowId, text: String, fx: &mut Vec<Effect>) {
        let at = match self.windows.contains_key(&w) {
            true => Some(w),
            false => self.front(),
        };
        if let Some(at) = at {
            self.toast(at, text, fx);
        }
    }

    /// 连接着时发一个命令，返回它的 id。
    fn command(&mut self, cmd: command_envelope::Command, fx: &mut Vec<Effect>) -> Option<u64> {
        if self.conn != ConnState::Connected {
            return None;
        }
        let cmd_id = self.next_cmd;
        self.next_cmd += 1;
        fx.push(Effect::Send(Frame::Command(CommandEnvelope {
            cmd_id,
            base_epoch: self.epoch,
            command: Some(cmd),
        })));
        Some(cmd_id)
    }

    /// 输入只发给连接着时、窗口正在显示、且还活着的 pane；其余丢弃。
    fn input(&mut self, w: WindowId, ev: pane_input::Event, fx: &mut Vec<Effect>) {
        if self.conn != ConnState::Connected {
            return;
        }
        let Some(id) = self.windows.get(&w).and_then(|w| w.selected.clone()) else {
            return;
        };
        if !self.pane(&id).is_some_and(|p| p.alive) {
            return;
        }
        // 在 pane 里输入就算看过（规格 5.4），窗口有没有焦点都一样。
        self.mark_seen(w, true, true, fx);
        self.send_input(w, ev, fx);
    }

    /// 鼠标事件只在程序要它时发：级别 1 只要按下与松开，2 再加按着键的移动，3 所有移动。
    fn mouse(&mut self, w: WindowId, mouse: MouseInput, fx: &mut Vec<Effect>) {
        let level = self
            .windows
            .get(&w)
            .and_then(|win| win.selected.as_deref())
            .and_then(|id| self.mirrors.get(id))
            .map_or(0, ScreenMirror::mouse);
        let moving = mouse.kind == 2;
        // 翻看中：画面上的位置和程序以为的对不上，按下与移动不给它；松开照给，免得它以为键还按着。
        if mouse.kind != 1 && self.scrolled(w) {
            if mouse.kind == 0 && mouse.button == 1 && self.on_hint(w, &mouse) {
                self.follow(w, fx);
            }
            return;
        }
        if let Some(win) = self.windows.get_mut(&w) {
            match mouse.kind {
                // 松开只在它的按下发给过程序时才给（点「有新输出」的那一下没有给）。
                1 if mouse.button < 4 => {
                    let bit = 1 << mouse.button;
                    if win.pressed & bit == 0 {
                        return;
                    }
                    win.pressed &= !bit;
                }
                0 if level > 0 && mouse.button < 4 => win.pressed |= 1 << mouse.button,
                _ => {}
            }
        }
        let wanted = match level {
            0 => false,
            1 => !moving,
            2 => !moving || mouse.button != 0,
            _ => true,
        };
        if !wanted {
            return;
        }
        if moving {
            // 移动不算「看过」，也不值得每次都查一遍已读。
            self.send_input(w, pane_input::Event::Mouse(mouse), fx);
        } else {
            self.input(w, pane_input::Event::Mouse(mouse), fx);
        }
    }

    fn on_hint(&self, w: WindowId, mouse: &MouseInput) -> bool {
        let Some((cols, rows)) = self
            .mirror(w)
            .and_then(ScreenMirror::grid)
            .map(|g| self.windows[&w].visible(g))
            .map(|(cols, rows)| (u32::from(cols), u32::from(rows)))
        else {
            return false;
        };
        let width = label_cells(new_output()).len() as u32;
        self.windows[&w].behind && mouse.y + 1 == rows && width <= cols && mouse.x >= cols - width
    }

    /// 发给窗口正在显示的、活着的 pane；不改已读状态。
    fn send_input(&self, w: WindowId, ev: pane_input::Event, fx: &mut Vec<Effect>) {
        if self.conn != ConnState::Connected {
            return;
        }
        let Some(id) = self.windows.get(&w).and_then(|w| w.selected.as_deref()) else {
            return;
        };
        if !self.pane(id).is_some_and(|p| p.alive) {
            return;
        }
        fx.push(Effect::Send(Frame::PaneInput(PaneInput {
            pane: id.into(),
            event: Some(ev),
        })));
    }

    fn on_screen(&mut self, frame: ScreenFrameIn, fx: &mut Vec<Effect>) {
        let pane = match &frame {
            ScreenFrameIn::Snapshot(s) => s.pane.clone(),
            ScreenFrameIn::Delta(d) => d.pane.clone(),
        };
        // 断开期间到的帧属于旧连接（窗口层排队里剩下的）：不能落进镜像。窗口层另外保证
        // 新连接的 `Connected` 之后不再投递旧连接的帧（计划 3 的连接代次）。
        if self.conn != ConnState::Connected {
            return;
        }
        let picked = self.picked(&pane);
        let Some(mirror) = self.mirrors.get_mut(&pane) else {
            return; // 已经退订
        };
        let applied = match &frame {
            ScreenFrameIn::Snapshot(s) => mirror.apply_snapshot(s),
            ScreenFrameIn::Delta(d) => mirror.apply_delta(d),
        };
        match applied {
            Applied::Ok => {
                let written = match &frame {
                    ScreenFrameIn::Snapshot(_) => false,
                    ScreenFrameIn::Delta(d) => d
                        .ops
                        .iter()
                        .any(|op| matches!(op.op, Some(delta_op::Op::Rows(_)))),
                };
                let moved = match &frame {
                    ScreenFrameIn::Snapshot(_) => None,
                    ScreenFrameIn::Delta(d) => Some(d.changed_history.as_slice()),
                };
                self.check_selections(&pane, picked, moved, fx);
                self.keep_place(&pane, written, fx);
                let range = self.mirrors.get(&pane).and_then(ScreenMirror::history);
                let mut finding = Vec::new();
                for (id, w) in &mut self.windows {
                    if w.selected.as_deref() == Some(pane.as_str())
                        && let (Some((_, f)), Some(range)) = (&mut w.find, range)
                    {
                        f.on_frame(range);
                        let m = self.mirrors.get(&pane);
                        f.scope_finished(|id| m.is_some_and(|m| m.has_finished(id)));
                        finding.push(*id);
                    }
                }
                for w in finding {
                    self.run_find(w, None, fx);
                    self.ask_scope(w, fx);
                }
                let hovering: Vec<WindowId> = self
                    .windows
                    .iter()
                    .filter(|(_, w)| w.hover.is_some() && w.selected.as_deref() == Some(&pane))
                    .map(|(id, _)| *id)
                    .collect();
                for w in hovering {
                    self.find_link(w, fx);
                }
                for (id, w) in &self.windows {
                    if w.selected.as_deref() == Some(pane.as_str()) {
                        fx.push(Effect::RedrawCanvas(*id));
                    }
                }
            }
            Applied::NeedSnapshot => self.subscribe(&pane, fx),
            Applied::Ignored => {}
        }
    }

    /// 连接着时发订阅（daemon 回一份快照），并记下快照已经要过。
    fn subscribe(&mut self, pane: &str, fx: &mut Vec<Effect>) {
        if self.conn != ConnState::Connected {
            return;
        }
        fx.push(Effect::Send(Frame::Subscribe(Subscribe {
            pane: pane.into(),
            unsubscribe: false,
            theme: self.theme.clone(),
            images: true,
        })));
        if let Some(m) = self.mirrors.get_mut(pane) {
            m.mark_requested();
        }
    }

    /// 这个窗口是它所显示 pane 的尺寸归属者时（有焦点，或者是唯一显示它的窗口），
    /// 把 pane 改成画布尺寸（负责人决定 A）。
    fn resize_if_owner(&self, w: WindowId, fx: &mut Vec<Effect>) {
        if self.conn != ConnState::Connected {
            return;
        }
        let Some(win) = self.windows.get(&w) else {
            return;
        };
        let Some(id) = win.selected.as_deref() else {
            return;
        };
        let shared = self
            .windows
            .iter()
            .any(|(other, o)| *other != w && o.selected.as_deref() == Some(id));
        if (self.focused == Some(w) || !shared) && win.cols > 0 && win.rows > 0 {
            fx.push(Effect::Send(Frame::PaneResize(PaneResize {
                pane: id.into(),
                cols: u32::from(win.cols),
                rows: u32::from(win.rows),
                cell_width: u32::from(win.cell.0),
                cell_height: u32::from(win.cell.1),
            })));
        }
    }

    fn on_connected(&mut self, s: Snapshot, fx: &mut Vec<Effect>) {
        let same_instance = self.instance.as_deref() == Some(s.instance.as_str());
        let mut panes: Vec<PaneView> = s.panes.iter().map(PaneView::from_state).collect();
        if same_instance {
            // 同一个 daemon：计数可比，取较大者（快照可能比 PaneActivity 旧）。
            for p in &mut panes {
                if let Some(old) = self.pane(&p.id) {
                    p.out_seq = p.out_seq.max(old.out_seq);
                }
            }
        } else {
            // 新实例：计数从头开始，旧的已看值没有意义，当作都看过。
            // 终端是重放出来的，行号也从头编：翻看的位置、选区都不作数了。
            for win in self.windows.values_mut() {
                (win.top, win.behind, win.selection) = (None, false, None);
                (win.current, win.copied, win.bookmark) = (None, None, None);
                win.find = None;
                win.seen = panes.iter().map(|p| (p.id.clone(), p.out_seq)).collect();
            }
        }
        panes.sort_by_key(|p| p.created);
        self.panes = panes;
        self.inbox = s.attention;
        self.repos = s.repos;
        self.worktrees = s.worktrees;
        self.workspaces = s.workspaces;
        self.saved_windows = s.windows;
        self.feed = s.feed;
        self.feed.sort_by_key(|f| f.id);
        self.reconcile_notices(same_instance, fx);
        self.inbox_marked.clear();
        self.inbox.sort_by_key(|i| std::cmp::Reverse(i.id));
        // 新快照是准的：之前发过的 MarkSeen 可能随断线丢了。
        self.marked.clear();
        self.instance = Some(s.instance);
        self.epoch = s.epoch;
        self.conn = ConnState::Connected;
        self.backoff = BACKOFF_START;
        // 还在的 pane 重新订阅（新快照会到）；已经不在的丢掉镜像。
        let alive: Vec<String> = self
            .mirrors
            .keys()
            .filter(|id| self.pane(id).is_some())
            .cloned()
            .collect();
        self.mirrors.retain(|id, _| alive.contains(id));
        for id in &alive {
            if let Some(m) = self.mirrors.get_mut(id) {
                m.reset();
            }
            self.subscribe(id, fx);
        }
        self.prune_selections(fx);
        // 断线前在等的：来了就选上；没来的不会再来了。
        self.settle_awaiting(fx);
        self.awaiting.clear();
        self.pending_new.clear();
        self.pending_marks.clear();
        let waiting: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(_, x)| x.waiting && !x.leaving)
            .map(|(w, _)| *w)
            .collect();
        for w in waiting {
            self.give_up_waiting(w, fx);
        }
        self.ensure_selections(fx);
        let windows: Vec<WindowId> = self.windows.keys().copied().collect();
        for w in windows {
            self.resize_if_owner(w, fx);
        }
        self.after_status_change(fx);
        fx.push(Effect::RedrawSidebar);
    }

    fn on_patch(&mut self, patch: StatePatch, fx: &mut Vec<Effect>) {
        self.epoch = patch.epoch;
        for op in patch.ops {
            match op.op {
                Some(state_op::Op::UpsertPane(p)) => {
                    let mut view = PaneView::from_state(&p);
                    match self.panes.iter_mut().find(|x| x.id == view.id) {
                        Some(slot) => {
                            if slot.status.is_some() && view.status.is_none() {
                                self.cleared.insert(view.id.clone());
                            }
                            // 补丁里的 out_seq 可能落后于 PaneActivity。
                            view.out_seq = view.out_seq.max(slot.out_seq);
                            *slot = view;
                        }
                        None => self.panes.push(view),
                    }
                }
                Some(state_op::Op::UpsertAttention(a)) => {
                    // 看过了（回到 working、被点开、被标已读）：撤掉弹过的通知（规格 5.7）。
                    if a.read && self.noticed.remove(&a.id) {
                        fx.push(Effect::Unnotice(format!("item-{}", a.id)));
                    }
                    match self.inbox.iter_mut().find(|x| x.id == a.id) {
                        Some(slot) => *slot = a,
                        None => {
                            let at = self.inbox.partition_point(|x| x.id > a.id);
                            self.inbox.insert(at, a);
                        }
                    }
                }
                Some(state_op::Op::RemoveAttention(r)) => {
                    if self.noticed.remove(&r.id) {
                        fx.push(Effect::Unnotice(format!("item-{}", r.id)));
                    }
                    self.inbox.retain(|x| x.id != r.id);
                }
                Some(state_op::Op::UpsertFeed(f)) => {
                    match self.feed.iter_mut().find(|x| x.id == f.id) {
                        Some(slot) => *slot = f,
                        None => {
                            let at = self.feed.partition_point(|x| x.id < f.id);
                            self.feed.insert(at, f);
                        }
                    }
                }
                Some(state_op::Op::RemoveFeed(r)) => self.feed.retain(|x| x.id != r.id),
                Some(state_op::Op::Notify(n)) => self.on_notify(n, fx),
                Some(state_op::Op::OpenWindow(w)) => fx.push(Effect::OpenWindow(w)),
                // 审查窗口由应用层转给它的模型（S3b）。
                Some(state_op::Op::ReviewChanged(_)) => {}
                // 仓库与 worktree（S3c）：侧栏按它们分组。
                Some(state_op::Op::UpsertRepo(r)) => {
                    match self.repos.iter_mut().find(|x| x.root == r.root) {
                        Some(slot) => *slot = r,
                        None => self.repos.push(r),
                    }
                }
                Some(state_op::Op::RemoveRepo(r)) => self.repos.retain(|x| x.root != r.root),
                Some(state_op::Op::UpsertWorkspace(w)) => {
                    match self.workspaces.iter_mut().find(|x| x.id == w.id) {
                        Some(slot) => *slot = w,
                        None => self.workspaces.push(w),
                    }
                }
                Some(state_op::Op::RemoveWorkspace(r)) => self.workspaces.retain(|x| x.id != r.id),
                Some(state_op::Op::Windows(w)) => self.saved_windows = w.windows,
                Some(state_op::Op::UpsertWorktree(w)) => {
                    match self.worktrees.iter_mut().find(|x| x.id == w.id) {
                        Some(slot) => *slot = w,
                        None => self.worktrees.push(w),
                    }
                }
                Some(state_op::Op::RemoveWorktree(r)) => {
                    self.worktrees.retain(|x| x.id != r.id);
                }
                Some(state_op::Op::RemovePane(r)) => {
                    self.panes.retain(|p| p.id != r.id);
                    self.marked.remove(&r.id);
                    self.inbox_marked.remove(&r.id);
                    self.cleared.remove(&r.id);
                }
                None => {}
            }
        }
        self.panes.sort_by_key(|p| p.created);
        self.prune_selections(fx);
        self.settle_awaiting(fx);
        self.ensure_selections(fx);
        self.after_status_change(fx);
        fx.push(Effect::RedrawSidebar);
    }

    /// 重连后按新快照对账（重连追平时补丁被折进快照，`Notify` 与已读变化都看不到）：
    /// 弹过的通知里，条目已读、没了、或 daemon 换了实例（条目 id 从头编）的撤掉；
    /// 断线期间新出现的未读条目按同样的规则补弹（太旧的由窗口层丢掉）。
    fn reconcile_notices(&mut self, same_instance: bool, fx: &mut Vec<Effect>) {
        let inbox = &self.inbox;
        let gone: Vec<u64> = self
            .noticed
            .iter()
            .copied()
            .filter(|id| !same_instance || !inbox.iter().any(|i| i.id == *id && !i.read))
            .collect();
        for id in gone {
            self.noticed.remove(&id);
            fx.push(Effect::Unnotice(format!("item-{id}")));
        }
        let missed: Vec<term_proto::msg::NotifyEvent> = self
            .inbox
            .iter()
            .rev()
            .filter(|i| !i.read)
            .filter_map(|i| {
                use term_proto::msg::{AttentionKind, AttentionOrigin};
                let background_only = match AttentionKind::try_from(i.kind).ok()? {
                    AttentionKind::Blocked | AttentionKind::Error | AttentionKind::FeedRequest => {
                        false
                    }
                    AttentionKind::TurnDone => true,
                    AttentionKind::Notification | AttentionKind::Unspecified => return None,
                };
                // 与 daemon 的 `inbox::notice_for` 同一套标题规则。
                let mut title = if i.title.is_empty() {
                    "Berth".to_string()
                } else {
                    i.title.clone()
                };
                if i.origin == AttentionOrigin::TerminalOutput as i32 {
                    title = tr!("终端输出：{title}", title = title);
                }
                Some(term_proto::msg::NotifyEvent {
                    item_id: i.id,
                    pane: i.pane.clone(),
                    title,
                    body: i.body.clone(),
                    background_only,
                    unix_ms: i.created_unix_ms,
                })
            })
            .collect();
        for n in missed {
            self.on_notify(n, fx);
        }
    }

    /// daemon 说该通知：条目还没读、应用不在前台或这个 pane 没人在看时才弹（规格 5.7）。
    fn on_notify(&mut self, n: term_proto::msg::NotifyEvent, fx: &mut Vec<Effect>) {
        if !self.inbox.iter().any(|i| i.id == n.item_id && !i.read) {
            return;
        }
        // 已经弹着的不再弹一次（回放、重连后的补弹）。
        if self.noticed.contains(&n.item_id) {
            return;
        }
        if let Some(w) = self.focused {
            if n.background_only {
                return;
            }
            if self.windows.get(&w).and_then(|x| x.selected.as_deref()) == Some(n.pane.as_str()) {
                return;
            }
        }
        self.noticed.insert(n.item_id);
        fx.push(Effect::Notice {
            id: format!("item-{}", n.item_id),
            title: n.title,
            body: n.body,
            unix_ms: n.unix_ms,
        });
    }

    /// 状态可能变了：agent pane 的输出计数记成看过（状态清掉后不冒输出未读点）；
    /// 有焦点的窗口正看着的 pane 标为已读。
    fn after_status_change(&mut self, fx: &mut Vec<Effect>) {
        for p in self.panes.iter().filter(|p| p.status.is_some()) {
            for win in self.windows.values_mut() {
                win.seen.insert(p.id.clone(), p.out_seq);
            }
        }
        // daemon 已经体现的标记记为落地；状态没了的丢掉。
        let panes = &self.panes;
        self.marked.retain(|id, (turn, landed)| {
            match panes
                .iter()
                .find(|p| &p.id == id)
                .and_then(|p| p.status.as_ref())
            {
                Some(s) => {
                    *landed |= s.seen_turn >= *turn;
                    true
                }
                None => false,
            }
        });
        if let Some(w) = self.focused {
            self.mark_seen(w, false, false, fx);
        }
    }

    /// 窗口 `w` 选中的 agent pane 有未读且（`force` 或窗口有焦点）：发 `MarkSeen`。
    /// 同一个 turn 在途时不重发；`rearm`（用户主动去看）时已落地的可以再发。
    fn mark_seen(&mut self, w: WindowId, force: bool, rearm: bool, fx: &mut Vec<Effect>) {
        if !force && self.focused != Some(w) {
            return;
        }
        let Some(id) = self.windows.get(&w).and_then(|x| x.selected.clone()) else {
            return;
        };
        let turn = self
            .pane(&id)
            .and_then(|p| p.status.as_ref())
            .filter(|s| s.unread())
            .map(|s| s.turn)
            .filter(|turn| {
                !self
                    .marked
                    .get(&id)
                    .is_some_and(|(m, landed)| m >= turn && !(rearm && *landed))
            });
        // 这个 pane 在收件箱里有没发过的未读条目（普通 shell pane 的通知也算看过，审查 I4）。
        let inbox = self
            .inbox
            .iter()
            .filter(|i| i.pane == id && !i.read)
            .map(|i| i.id)
            .max()
            .filter(|m| *m > self.inbox_marked.get(&id).copied().unwrap_or(0));
        if turn.is_none() && inbox.is_none() {
            return;
        }
        let cmd = command_envelope::Command::MarkSeen(MarkSeen {
            pane: id.clone(),
            unseen: false,
        });
        if self.command(cmd, fx).is_some() {
            if let Some(turn) = turn {
                self.marked.insert(id.clone(), (turn, false));
            }
            if let Some(m) = inbox {
                self.inbox_marked.insert(id, m);
            }
        }
    }

    fn on_activity(&mut self, a: PaneActivity, fx: &mut Vec<Effect>) {
        let Some(p) = self.panes.iter_mut().find(|p| p.id == a.pane) else {
            return;
        };
        p.out_seq = p.out_seq.max(a.out_seq);
        let out_seq = p.out_seq;
        let agent = p.status.is_some() || self.cleared.remove(&a.pane);
        // 旁边那一栏正显示着它：这个系统窗口里的都算看过。
        let hosts: Vec<WindowId> = self
            .windows
            .values()
            .filter(|w| w.selected.as_deref() == Some(a.pane.as_str()))
            .map(|w| w.host)
            .collect();
        for win in self.windows.values_mut() {
            if agent || hosts.contains(&win.host) {
                win.seen.insert(a.pane.clone(), out_seq);
            }
        }
        fx.push(Effect::RedrawSidebar);
    }

    /// 刚开的 pane：已经在了就选中，还没有就等它出现。
    fn await_pane(&mut self, window: WindowId, pane: String, fx: &mut Vec<Effect>) {
        match self.pane(&pane).is_some() {
            true => self.set_selection(window, Some(pane), fx),
            false => self.awaiting.push((window, pane)),
        }
    }

    fn settle_awaiting(&mut self, fx: &mut Vec<Effect>) {
        // 新建确认先到、pane 后到：出现时选中。
        let ready: Vec<(WindowId, String)> = self
            .awaiting
            .iter()
            .filter(|(_, id)| self.pane(id).is_some())
            .cloned()
            .collect();
        let panes = &self.panes;
        self.awaiting
            .retain(|(_, id)| !panes.iter().any(|p| &p.id == id));
        for (w, id) in ready {
            self.set_selection(w, Some(id), fx);
        }
    }

    /// 选中的 pane 已经不在：清掉（之后由 `ensure_selections` 改选）；系统窗口里还有别的栏时收起这一栏。
    fn prune_selections(&mut self, fx: &mut Vec<Effect>) {
        let gone: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(_, w)| {
                w.selected
                    .as_deref()
                    .is_some_and(|id| self.pane(id).is_none())
            })
            .map(|(id, _)| *id)
            .collect();
        for w in &gone {
            // 机器重启后恢复出来的顶替了它：接着看新的。
            let old = self.windows[w].selected.clone();
            let new = self
                .panes
                .iter()
                .find(|p| !p.replaces.is_empty() && Some(&p.replaces) == old.as_ref())
                .map(|p| p.id.clone());
            self.set_selection(*w, new, fx);
        }
        for w in gone {
            if self.windows[&w].selected.is_some() {
                continue;
            }
            // 这个系统窗口剩下的最后一栏留着。
            if self.siblings(w).next().is_some() {
                self.leave(w, fx);
            }
        }
    }

    /// 没有选中的窗口选第一个 pane。
    fn ensure_selections(&mut self, fx: &mut Vec<Effect>) {
        let Some(first) = self.panes.first().map(|p| p.id.clone()) else {
            return;
        };
        let empty: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|(_, w)| w.selected.is_none() && !w.waiting)
            .map(|(id, _)| *id)
            .collect();
        for w in empty {
            self.set_selection(w, Some(first.clone()), fx);
        }
    }

    /// 改变一个窗口显示的 pane；选中即把它的输出记为已看。
    fn set_selection(&mut self, w: WindowId, pane: Option<String>, fx: &mut Vec<Effect>) {
        if let Some(id) = &pane {
            self.recent.retain(|r| r != id);
            self.recent.push(id.clone());
        }
        let out_seq = pane
            .as_deref()
            .and_then(|id| self.pane(id))
            .map(|p| p.out_seq);
        let Some(win) = self.windows.get_mut(&w) else {
            return;
        };
        let host = win.host;
        if let (Some(id), Some(seq)) = (pane.as_ref(), out_seq) {
            // 旁边的几栏也算看过（侧栏是一个窗口一份）。
            for win in self.windows.values_mut().filter(|x| x.host == host) {
                win.seen.insert(id.clone(), seq);
            }
        }
        let Some(win) = self.windows.get_mut(&w) else {
            return;
        };
        if win.selected == pane {
            return;
        }
        let old = std::mem::replace(&mut win.selected, pane.clone());
        win.waiting &= pane.is_none();
        win.sticky = None;
        (win.top, win.behind, win.selection) = (None, false, None);
        (win.current, win.copied, win.bookmark) = (None, None, None);
        win.find = None;
        let pointed = win.link.take().is_some();
        win.hover = None;
        if pointed {
            fx.push(Effect::LinkPointer {
                window: w,
                on: false,
            });
        }
        // 这个窗口不再翻看旧 pane：它的缓存跟着收。
        if let Some(old) = &old {
            self.fetch_history(old, fx);
        }
        // 没有别的窗口显示旧 pane 了：退订（pane 已不在时只丢镜像）。
        if let Some(old) = old
            && !self
                .windows
                .values()
                .any(|o| o.selected.as_deref() == Some(old.as_str()))
        {
            self.mirrors.remove(&old);
            if self.pane(&old).is_some() && self.conn == ConnState::Connected {
                fx.push(Effect::Send(Frame::Subscribe(Subscribe {
                    pane: old,
                    unsubscribe: true,
                    theme: None,
                    images: false,
                })));
            }
        }
        if let Some(new) = pane {
            if !self.mirrors.contains_key(&new) {
                self.mirrors.insert(new.clone(), ScreenMirror::new());
                self.subscribe(&new, fx);
            }
            self.resize_if_owner(w, fx);
        }
        // 自动选中（新窗口、新建、改选）也可能把未读的 agent pane 摆到用户眼前。
        self.mark_seen(w, false, false, fx);
        fx.push(Effect::RedrawCanvas(w));
        fx.push(Effect::RedrawSidebar);
    }
}
