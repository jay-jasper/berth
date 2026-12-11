//! 命令行定义（S1 规格 5.7，docs/10 的子集）。

use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "berth", version, about = "Berth：终端与 agent 的工作台")]
pub struct Cli {
    #[command(subcommand)]
    pub cmd: Cmd,
}

#[derive(Subcommand)]
pub enum Cmd {
    /// 管理本机 daemon
    Daemon {
        #[command(subcommand)]
        action: DaemonCmd,
    },
    /// 在当前终端里使用一个 pane（连按两次脱离键脱离）
    Attach {
        pane: String,
        /// 接管正在被别人 attach 的 pane
        #[arg(long)]
        force: bool,
        /// 脱离键，形如 ^\\（默认）或 ^X；1 秒内连按两次脱离
        #[arg(long, default_value = "^\\")]
        detach_key: String,
    },
    /// agent 的 hook 调用：上报事件（从 stdin 或最后一个参数读事件 JSON）；总是成功
    Hook {
        event: String,
        #[arg(long)]
        agent: String,
        /// 事件 JSON（Codex 的 notify 这样传）；没有就读 stdin
        payload: Option<String>,
        /// 等 Feed 的回答（权限、计划、提问；最多 140 秒）
        #[arg(long)]
        wait: bool,
    },
    /// 看改动：默认是最近一轮期间工作区的变化（S3a）
    Diff {
        #[arg(long)]
        pane: Option<String>,
        /// 在这个目录的仓库里找（pane 已关闭、或不经 pane 时）
        #[arg(long)]
        dir: Option<String>,
        /// 第 N 轮
        #[arg(long)]
        turn: Option<u64>,
        /// 从第 N 轮开始到现在
        #[arg(long)]
        since_turn: Option<u64>,
        /// 仓库 HEAD 对比当前工作区
        #[arg(long)]
        uncommitted: bool,
        /// 与这个分支 / 提交的 merge-base 对比当前工作区
        #[arg(long)]
        base: Option<String>,
        /// 只列文件与增删行数
        #[arg(long)]
        stat: bool,
        #[arg(long)]
        json: bool,
    },
    /// 审查：批注、发给 agent、按块回滚（S3b）
    Review {
        #[command(subcommand)]
        action: ReviewCmd,
    },
    /// 列出一个 pane 的回合
    Turns {
        #[arg(long)]
        pane: Option<String>,
        #[arg(long)]
        dir: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Feed：列出与回答 agent 的权限、计划、提问请求
    Feed {
        #[command(subcommand)]
        action: FeedCmd,
    },
    /// 给 agent 安装教它使用 berth 的 skill（写 ~/.claude/skills/berth/SKILL.md 等）
    Skill {
        #[command(subcommand)]
        action: SkillCmd,
    },
    /// 收件箱：列出（新到旧）；子命令标记已读 / 未读
    Inbox {
        #[command(subcommand)]
        action: Option<InboxCmd>,
        /// 只列未读
        #[arg(long)]
        unread: bool,
        #[arg(long)]
        json: bool,
        /// 列完之后继续打印新到的条目
        #[arg(long)]
        follow: bool,
    },
    /// 往收件箱加一条通知（--pane 缺省取 $BERTH_PANE_ID）
    Notify {
        #[arg(long)]
        pane: Option<String>,
        title: String,
        body: Option<String>,
    },
    /// Berth 的 pane 里 agent 包装脚本调用的入口（S2a；不直接使用）
    #[command(hide = true)]
    Shim {
        agent: String,
        #[arg(last = true)]
        args: Vec<std::ffi::OsString>,
    },
    /// 列出 pane
    Ls {
        #[arg(long)]
        json: bool,
    },
    /// 管理 pane
    Pane {
        #[command(subcommand)]
        action: PaneCmd,
    },
}

#[derive(Subcommand)]
pub enum DaemonCmd {
    /// 启动（已在运行时什么也不做）
    Start,
    /// 停止（pane 里的进程继续运行）
    Stop,
    /// 运行状态
    Status {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
pub enum PaneCmd {
    /// 新建 pane（默认运行 $SHELL / %COMSPEC%），打印 PaneId
    New {
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// COLSxROWS；缺省取当前终端尺寸
        #[arg(long)]
        size: Option<String>,
        #[arg(last = true)]
        cmd: Vec<String>,
    },
    /// 关闭 pane（结束其进程树）
    Close {
        pane: String,
        /// 宽限时间，如 500ms、2s
        #[arg(long, default_value = "2s")]
        grace: String,
    },
    /// 向 pane 输入
    Send {
        pane: String,
        #[arg(long, group = "src")]
        text: Option<String>,
        /// 读完标准输入后发送
        #[arg(long, group = "src")]
        stdin: bool,
        /// 十六进制字节
        #[arg(long, group = "src")]
        raw: Option<String>,
        /// 末尾追加回车
        #[arg(long)]
        enter: bool,
    },
    /// 当前屏幕文本
    Capture {
        pane: String,
        /// 只取最后 N 行（0 = 整屏）
        #[arg(long, default_value_t = 0)]
        lines: u32,
    },
    /// 改变 pane 尺寸
    Resize { pane: String, size: String },
}

#[derive(Subcommand)]
pub enum InboxCmd {
    /// 标为已读
    Read { pane: String },
    /// 标为未读（回退一轮）
    Unread { pane: String },
}

#[derive(Subcommand)]
pub enum SkillCmd {
    /// 安装（默认 claude，以及已配置的 codex）
    Install {
        #[arg(long)]
        agent: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum FeedCmd {
    /// 列出挂起的请求
    Ls {
        #[arg(long)]
        json: bool,
    },
    /// 回答：allow（权限、计划批准、提问）、always（总是允许）、deny（拒绝、驳回）
    Answer {
        id: u64,
        decision: String,
        /// 拒绝 / 驳回时给 agent 的话
        #[arg(long)]
        message: Option<String>,
        /// 提问的回答：'问题=选项[,选项…]'，可重复
        #[arg(long = "answer")]
        answers: Vec<String>,
    },
}

#[derive(Subcommand)]
pub enum ReviewCmd {
    /// 加一条批注（草稿）
    Annotate {
        #[arg(long)]
        file: String,
        #[arg(long)]
        line: Option<u32>,
        /// 起-止，如 3-7
        #[arg(long)]
        lines: Option<String>,
        #[arg(long)]
        whole_file: bool,
        #[arg(long)]
        text: String,
        #[arg(long)]
        pane: Option<String>,
        #[arg(long)]
        dir: Option<String>,
        /// 批注针对的基准（决定代码片段从哪里取；默认最近一轮，没有 pane 时是未提交）
        #[arg(long)]
        turn: Option<u64>,
        #[arg(long)]
        uncommitted: bool,
        #[arg(long)]
        base: Option<String>,
    },
    /// 列出批注与回滚记录
    Ls {
        #[arg(long)]
        json: bool,
        #[arg(long)]
        pane: Option<String>,
        #[arg(long)]
        dir: Option<String>,
    },
    /// 改一条批注的正文（回到草稿）
    Edit {
        id: u64,
        #[arg(long)]
        text: String,
        #[arg(long)]
        pane: Option<String>,
        #[arg(long)]
        dir: Option<String>,
    },
    /// 删除一条批注
    Rm {
        id: u64,
        #[arg(long)]
        pane: Option<String>,
        #[arg(long)]
        dir: Option<String>,
    },
    /// 标为已解决（--undo 取消）
    Resolve {
        id: u64,
        #[arg(long)]
        undo: bool,
        #[arg(long)]
        pane: Option<String>,
        #[arg(long)]
        dir: Option<String>,
    },
    /// 把草稿与未解决的批注一次发给 pane 里的 agent（--cancel 取消排队中的发送）
    Send {
        /// 只粘贴，不回车
        #[arg(long)]
        no_submit: bool,
        #[arg(long)]
        cancel: bool,
        #[arg(long)]
        pane: Option<String>,
    },
    /// 回滚一个改动块（第 K 块，从 1 开始）
    Revert {
        #[arg(long)]
        file: String,
        #[arg(long)]
        hunk: u32,
        /// 只检查能不能干净地回滚
        #[arg(long)]
        check: bool,
        #[arg(long)]
        pane: Option<String>,
        #[arg(long)]
        dir: Option<String>,
        #[arg(long)]
        turn: Option<u64>,
        #[arg(long)]
        uncommitted: bool,
        #[arg(long)]
        base: Option<String>,
    },
    /// 撤销最近一次回滚
    Undo {
        #[arg(long)]
        pane: Option<String>,
        #[arg(long)]
        dir: Option<String>,
    },
}
