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
        /// 脱离键，形如 ^\（默认）或 ^X；1 秒内连按两次脱离
        #[arg(long, default_value = "^\\")]
        detach_key: String,
        /// 别的机器上的 pane：配置里 [[remote]] 的 name
        #[arg(long)]
        remote: Option<String>,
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
        /// 看这个 worktree 的（id、路径或分支名；默认看它未提交的改动）
        #[arg(long, conflicts_with = "dir")]
        worktree: Option<String>,
    },
    /// worktree：新建、列出、设状态、删除、批准仓库命令（S3c）
    Worktree {
        #[command(subcommand)]
        action: WorktreeCmd,
    },
    /// Berth 记住的仓库
    Repo {
        #[command(subcommand)]
        action: RepoCmd,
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
    /// agent 的状态
    Agent {
        #[command(subcommand)]
        action: AgentCmd,
    },
    /// 外部浏览器（Chromium 系，专用 profile）：每个 pane 一个标签页，给 agent 打开、看、点、填网页
    Browser {
        #[command(subcommand)]
        action: BrowserCmd,
        /// 哪个 pane 的标签页（缺省是运行它的 pane）
        #[arg(long, global = true)]
        pane: Option<String>,
        /// 做完附一份新的快照
        #[arg(long, global = true)]
        snapshot: bool,
        #[arg(long, global = true)]
        json: bool,
    },
    /// 从 GitHub issue 开工：列出开着的；建 worktree、起 agent、把 issue 交给它
    Issue {
        #[command(subcommand)]
        action: IssueCmd,
    },
    /// Pull request / CI：把分支上最近一次失败的 CI 日志交给 agent 去修
    Pr {
        #[command(subcommand)]
        action: PrCmd,
    },
    /// 局域网网页远程控制：状态、配对新设备、列出与吊销设备（要先在配置里写 [remote_control] listen）
    RemoteControl {
        #[command(subcommand)]
        action: RemoteControlCmd,
    },
    /// 一题多做：同一个需求交给几个 agent，各在自己的 worktree 里做；比较、检查、采用一份
    Try {
        #[command(subcommand)]
        action: TryCmd,
    },
    /// 提示词库：全局（配置目录的 prompts/）与仓库（.berth/prompts/）里的 .md
    Prompt {
        #[command(subcommand)]
        action: PromptCmd,
    },
    /// Chat pane（ACP 卡片流）：起一个 ACP agent（默认 gemini --acp），和它说话、看卡片
    Chat {
        #[command(subcommand)]
        action: ChatCmd,
    },
    /// 编排：把活派给别的 pane 里的 agent，收回执（做完了叫醒派活的 pane）
    Task {
        #[command(subcommand)]
        action: TaskCmd,
    },
    /// 布局模板：把一个窗口的分栏和每一栏跑什么存下来，到别的目录一键摆出来
    Layout {
        #[command(subcommand)]
        action: LayoutCmd,
    },
    /// 跑一条快捷命令（berth.toml 或 config.toml 的 [[commands]]）：berth run 名字 参数=值…；不写名字就列出来
    Run {
        #[arg(value_name = "NAME [ARG=VALUE]")]
        words: Vec<String>,
        /// 只列出来
        #[arg(long)]
        list: bool,
        /// 在哪个目录（缺省：当前目录）
        #[arg(long)]
        dir: Option<String>,
        /// 看过了，直接批准仓库的命令
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        json: bool,
    },
    /// 查 GitHub 上有没有更新的版本（只查，不下载）
    Update,
    /// 标签：一个工作区里的终端、改动、文件标签（在 pane 里运行时只能动它所在的工作区）
    Tab {
        #[command(subcommand)]
        action: TabCmd,
    },
    /// 工作区：worktree 或普通目录，各有自己的一排标签
    Workspace {
        #[command(subcommand)]
        action: WorkspaceCmd,
    },
    /// 界面主题：列出，或导入别家的主题文件（iTerm2、Ghostty、base16、Warp）
    Theme {
        #[command(subcommand)]
        action: ThemeCmd,
    },
    /// 界面风格（布局与造型）：列出、导入、导出风格文件
    Style {
        #[command(subcommand)]
        action: StyleCmd,
    },
    /// 状态变化的事件流（NDJSON，每行带 seq）：pane.added/removed/state/exited、attention.added、
    /// feed.added/answered、worktree.added/removed。连接断了输出 events_lost 并退出（退出码 5）
    Events {
        /// 只要这些类型（逗号分隔；`pane.*` 要一类）
        #[arg(long, value_delimiter = ',')]
        filter: Vec<String>,
    },
    /// MCP 服务端（stdio）：让 Claude Desktop、Cursor 这类 MCP 客户端驱动 Berth
    Mcp,
    /// 模型供应商与 agent 命令行：状态、模型列表、测试连接、key（都在这台机器上）
    Ai {
        #[command(subcommand)]
        action: AiCmd,
    },
    /// 内置的 API agent（ACP，stdio）：Chat pane 用 `berth chat new --api` 起它；供应商见 `berth ai status`
    AcpApi {
        /// 供应商（如 claude、openai、deepseek、ollama）
        #[arg(long)]
        provider: String,
        #[arg(long)]
        model: Option<String>,
        /// 想多深：low / medium / high / xhigh / max
        #[arg(long, default_value = "medium")]
        effort: String,
        /// 改接口地址（代理、私有部署）
        #[arg(long)]
        base_url: Option<String>,
    },
    /// 内置的 Claude API agent（等于 `berth acp-api --provider claude`）；凭证用 ANTHROPIC_API_KEY 或 ant auth login
    AcpClaude {
        #[arg(long, default_value = "claude-opus-5-6")]
        model: String,
        /// 想多深：low / medium / high / xhigh / max
        #[arg(long, default_value = "medium")]
        effort: String,
    },
    /// 机器可读的命令说明（JSON）：子命令、参数、默认值；给出路径只看那一个（如 `berth schema pane prompt`）
    Schema { path: Vec<String> },
    /// 诊断：版本、配置、daemon、skill、窗口的 GPU、崩溃记录、最近的错误（只读，不拉起 daemon）
    Doctor {
        /// 另外把几份日志的末尾一起写进这个文件（主目录、用户名换掉），发不发由你
        #[arg(long)]
        save: Option<std::path::PathBuf>,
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
        #[arg(required_unless_present = "test")]
        title: Option<String>,
        body: Option<String>,
        /// 不发通知：立刻用一条假通知跑一次配置里的 `[notify] command`，说明成没成
        #[arg(long, conflicts_with_all = ["title", "body"])]
        test: bool,
    },
    /// 用 Berth 打开链接（pane 里的 BROWSER 指向它）；没有 Berth 窗口时只开 http(s)
    Open {
        #[arg(required = true)]
        urls: Vec<String>,
    },
    /// Berth 的 pane 里 agent 包装脚本调用的入口（S2a；不直接使用）
    #[command(hide = true)]
    Shim {
        agent: String,
        #[arg(last = true)]
        args: Vec<std::ffi::OsString>,
    },
    /// 以 agent teams 模式启动 Claude Code：每个 teammate 开成一个 Berth pane（只能在 Berth 的 pane 里运行）
    ClaudeTeams {
        /// 原样交给 claude 的参数
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<std::ffi::OsString>,
    },
    /// `berth claude-teams` 里假 tmux 的入口（不直接使用）
    #[command(hide = true)]
    Tmux {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// 列出 pane
    Ls {
        #[arg(long)]
        json: bool,
        /// 只列这个 worktree 的（id、路径或分支名）
        #[arg(long)]
        worktree: Option<String>,
    },
    /// 管理 pane
    Pane {
        #[command(subcommand)]
        action: PaneCmd,
    },
    /// 在本机与远端之间复制文件或目录：berth cp ./a dev:~/x，berth cp dev:~/log ./
    Cp {
        /// 源…… 目标；远端的写成 <远端名>:<路径>（相对远端的 HOME）
        #[arg(required = true, num_args = 2..)]
        args: Vec<String>,
    },
    /// 把远端的端口转到本机：berth forward dev 3000[:8080]（前台运行，Ctrl-C 结束）
    Forward {
        /// 配置里 [[remote]] 的 name
        name: String,
        /// <远端端口>[:<本机端口>]
        port: String,
    },
    /// 远端机器（配置里的 [[remote]]）
    Remote {
        #[command(subcommand)]
        action: RemoteCmd,
    },
}

#[derive(Subcommand)]
pub enum RemoteCmd {
    /// 经 SSH 把同版本的 Berth 装到远端（~/.local/share/berth/bin/<版本>/）
    Install {
        /// 配置里 [[remote]] 的 name
        name: String,
        /// 远端包（berth-<版本>-<架构>-linux.tar.gz）；缺省用 app 里带的
        #[arg(long)]
        from: Option<PathBuf>,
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
    /// 运行状况：处理过多少消息、排着多少、最慢的一条、检查点耗时、各 pane 的历史占用
    Stats {
        #[arg(long)]
        json: bool,
    },
    /// 把 stdin/stdout 接到本机 daemon（远端用：`ssh host berth daemon proxy --stdio`；没在跑就先拉起）
    Proxy {
        #[arg(long, required = true)]
        stdio: bool,
        /// daemon 没在跑就退出（不替它启动）
        #[arg(long)]
        no_start: bool,
    },
}

#[derive(Subcommand)]
pub enum PrCmd {
    /// 这个 pane 所在分支最近一次失败的 CI：取失败日志的末尾交给 pane 里的 agent（用本机的 gh）
    Fix {
        pane: String,
        /// 等 agent 做完这一轮
        #[arg(long)]
        wait: bool,
    },
}

#[derive(Subcommand)]
pub enum PaneCmd {
    /// 新建 pane（默认运行 $SHELL / %COMSPEC%），打印 PaneId
    New {
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// 在这个 worktree 里开（id、路径或分支名）
        #[arg(long, conflicts_with = "cwd")]
        worktree: Option<String>,
        /// COLSxROWS；缺省取当前终端尺寸
        #[arg(long)]
        size: Option<String>,
        /// 放进这个终端标签（在它当前栏右边分）；不给就新开一个标签
        #[arg(long)]
        tab: Option<String>,
        #[arg(last = true)]
        cmd: Vec<String>,
    },
    /// 关闭 pane（结束其进程树）
    Close {
        pane: String,
        /// 宽限时间，如 500ms、2s
        #[arg(long, default_value = "2s")]
        grace: String,
        /// 先留一阵（配置 [pane] undo_close_secs），期间可以用 `berth pane undo-close` 恢复
        #[arg(long, conflicts_with = "grace")]
        undo: bool,
    },
    /// 恢复刚关掉的 pane（在窗口里关的、`close --undo` 关的）；不写是哪个就恢复最近的
    UndoClose { pane: Option<String> },
    /// 让闲着的 agent 休眠：停掉进程、省内存，画面留着；唤醒时接回会话。
    /// 有未读、排队的文字、监听的端口、窗口正显示着它时拒绝
    Sleep { pane: String },
    /// 唤醒休眠的 pane
    Wake { pane: String },
    /// 给 pane 起名字（侧栏里显示它，优先于程序设的标题）；名字给 "" 时清掉
    Rename { pane: String, name: String },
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
    /// 把一段话交给 pane 里的 agent（粘贴并回车）；--wait 等这一轮做完才返回（回合号、状态、最后几行）
    Prompt {
        pane: String,
        #[arg(long, group = "src")]
        text: Option<String>,
        /// 读完标准输入后发送
        #[arg(long, group = "src")]
        stdin: bool,
        /// 等 agent 做完这一轮（完成、出错或停下来等确认）
        #[arg(long)]
        wait: bool,
        /// 最多等多少秒（默认 600）
        #[arg(long, default_value_t = 600)]
        timeout: u32,
        #[arg(long)]
        json: bool,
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
pub enum BrowserCmd {
    /// 打开地址（http、https、file）
    Open { url: String },
    /// 无障碍树：每个能操作的元素带一个 ref（形如 e12），给 click / fill 用
    Snapshot,
    /// 点一个元素
    Click {
        #[arg(name = "REF")]
        target: String,
    },
    /// 往输入框里填字（先清空）；密码框要用户批准
    Fill {
        #[arg(name = "REF")]
        target: String,
        text: String,
    },
    /// 按一个键：Enter、Tab、Escape、ArrowDown……或者一个字
    Press { key: String },
    /// 在页面里运行 JavaScript，打印结果（要用户批准）
    Eval { js: String },
    /// 页面的控制台输出（上次取过之后的）
    Console,
    /// 截图，打印 PNG 的路径
    Screenshot {
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// 等你在浏览器里点一个元素，打印它的 HTML 与样式（Design Mode）
    Pick,
}

#[derive(Subcommand)]
pub enum AiCmd {
    /// 每家的状态：装没装、版本、有没有凭证（不显示 key，只显示末 4 位）
    Status {
        #[arg(long)]
        json: bool,
    },
    /// 列出这家能用的模型（调它免费的列模型接口）
    Models {
        provider: String,
        /// 改接口地址（代理、私有部署）
        #[arg(long)]
        base_url: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// 测试连接（只调列模型接口，不花钱）
    Test {
        provider: String,
        /// 改接口地址（代理、私有部署）
        #[arg(long)]
        base_url: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// 存、删 key（存在系统钥匙串）
    Key {
        #[command(subcommand)]
        action: AiKeyCmd,
    },
}

#[derive(Subcommand)]
pub enum AiKeyCmd {
    /// 存 key：从标准输入读一行（不接受命令行参数里的 key）；空行等于删除
    Set { provider: String },
    /// 删掉存着的 key
    Rm { provider: String },
}

#[derive(Subcommand)]
pub enum ChatCmd {
    /// 开一个 Chat pane，打印它的编号；命令不写就用 config.toml 的 [chat] agent
    New {
        #[arg(long)]
        cwd: Option<PathBuf>,
        #[arg(long)]
        title: Option<String>,
        /// 接着这个终端 pane 里 agent 的会话（agent 要支持 session/load），接上了把它关掉
        #[arg(long)]
        from: Option<String>,
        /// 用内置的 API agent（设置里给 Chat 选的那家，没选就是 Claude），不用 config.toml 里的其它 agent
        #[arg(long, conflicts_with = "argv")]
        api: bool,
        #[arg(last = true)]
        argv: Vec<String>,
    },
    /// 在终端里接着这个 Chat 的会话（agent 要支持 session/load），打印新的终端 pane；Chat 关掉
    Continue { pane: String },
    /// 说一句话（这一轮还在进行就排着）
    Send {
        pane: String,
        #[arg(long)]
        text: String,
        /// 等这一轮结束，打印这期间的卡片
        #[arg(long)]
        wait: bool,
    },
    /// 打印卡片
    Read {
        pane: String,
        /// 只要序号大于它的
        #[arg(long, default_value_t = 0)]
        after: u64,
        /// 一直看着，有新的就打印（Ctrl-C 结束）
        #[arg(long)]
        follow: bool,
        #[arg(long)]
        json: bool,
    },
    /// 取消这一轮
    Cancel { pane: String },
}

#[derive(Subcommand)]
pub enum IssueCmd {
    /// 列出开着的 issue（用这台机器上的 gh）
    Ls {
        /// 仓库里的任意目录（缺省：当前目录）
        #[arg(long)]
        repo: Option<String>,
    },
    /// 建 worktree（分支 issue-<编号>-…）、在里面起 agent（-- 后面的命令，缺省 claude），等它空闲把 issue 交给它；打印路径与 pane
    Start {
        number: u64,
        #[arg(long)]
        repo: Option<String>,
        #[arg(last = true)]
        argv: Vec<String>,
    },
}

#[derive(Subcommand)]
pub enum RemoteControlCmd {
    /// 地址与证书指纹
    Status,
    /// 打印一个 6 位配对码（5 分钟、一次有效）
    Pair,
    /// 列出配过对的设备
    Devices,
    /// 吊销一台设备
    Revoke { id: String },
}

#[derive(Subcommand)]
pub enum TryCmd {
    /// 开始：每个 agent 一个 worktree（分支 try-<名字>-<agent>），同一个需求派给每个；打印 agent、路径、pane
    Start {
        name: String,
        #[arg(long)]
        text: String,
        /// agent 的命令（可重复；一串参数用 JSON 写，如 '["codex","--full-auto"]'）；不写用配置的 [try] agents
        #[arg(long = "agent")]
        agents: Vec<String>,
        #[arg(long)]
        repo: Option<String>,
    },
    /// 比较：每份的派活状态、改了几个文件、加减几行
    Ls {
        name: String,
        #[arg(long)]
        repo: Option<String>,
    },
    /// 在每份里跑同一个检查命令（-- 后面），打印每份的结果
    Check {
        name: String,
        #[arg(long)]
        repo: Option<String>,
        /// 最多等多少秒
        #[arg(long, default_value_t = 600)]
        timeout: u64,
        #[arg(last = true, required = true)]
        argv: Vec<String>,
    },
    /// 采用一份：别的 worktree 连同分支删掉（有没提交的改动就停下，--force 照删）；打印留下的分支与合并的命令
    Adopt {
        name: String,
        agent: String,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        repo: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum PromptCmd {
    /// 列出（带 --pane 时加上那个 pane 所在仓库的）
    Ls {
        #[arg(long)]
        pane: Option<String>,
    },
    /// 打印一个提示词的正文；--set 名字=值 填参数
    Show {
        name: String,
        #[arg(long)]
        pane: Option<String>,
        #[arg(long)]
        set: Vec<String>,
    },
    /// 填好参数，交给 pane 里的 agent（参数没填完不送）
    Send {
        name: String,
        #[arg(long)]
        pane: String,
        #[arg(long)]
        set: Vec<String>,
    },
}

#[derive(Subcommand)]
pub enum TaskCmd {
    /// 开一件活，打印 task 编号。在 pane 里运行时，这个 pane 是协调者：回执到了往它里面送一行
    New {
        #[arg(long)]
        text: String,
        /// 归到哪一次编排（缺省是协调者 pane 的编号）
        #[arg(long)]
        run: Option<String>,
        /// 回执到了不往协调者里送
        #[arg(long)]
        quiet: bool,
    },
    /// 把活交给一个 pane（等它的 agent 空闲再送），打印 dispatch 编号
    Send {
        task: u64,
        #[arg(long)]
        to: String,
    },
    /// 交回执（只能在收这件活的 pane 里运行）
    Done {
        dispatch: u64,
        #[arg(long)]
        result: Option<String>,
        #[arg(long)]
        result_file: Option<PathBuf>,
    },
    /// 等这几件活有结果（交了回执、这一轮结束了没交、或者失败了）
    Wait {
        tasks: Vec<u64>,
        /// 有一件就返回
        #[arg(long)]
        any: bool,
        /// 最多等几秒
        #[arg(long)]
        timeout: Option<u64>,
        #[arg(long)]
        json: bool,
    },
    /// 列出
    Ls {
        #[arg(long)]
        run: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
pub enum LayoutCmd {
    /// 存下现在的窗口（在 pane 里运行时是它所在的窗口）；目录在 --dir（缺省当前目录）底下的存成相对的
    Save {
        name: String,
        #[arg(long)]
        dir: Option<String>,
    },
    /// 按模板开一个新窗口，每一栏新开一个 pane；相对的目录以 --dir（缺省当前目录）为准
    Open {
        name: String,
        #[arg(long)]
        dir: Option<String>,
    },
    Ls,
    Rm {
        name: String,
    },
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
pub enum WorktreeCmd {
    /// 新建：新分支 + 新目录，带上 .worktreeinclude 的本地文件，按 berth.toml 准备；打印路径
    New {
        #[arg(long)]
        branch: String,
        /// 仓库里的任意目录（缺省：当前目录）
        #[arg(long)]
        repo: Option<String>,
        /// 起点（缺省：仓库默认分支）
        #[arg(long)]
        base: Option<String>,
        /// 不运行 berth.toml 的 setup
        #[arg(long)]
        no_setup: bool,
        /// 等它建完（含 setup）
        #[arg(long)]
        wait: bool,
    },
    /// 从停下的那一步继续（失败之后、或批准了仓库命令之后）
    Retry {
        worktree: String,
        #[arg(long)]
        wait: bool,
    },
    /// 列出
    Ls {
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// 设工作区状态与备注
    Set {
        worktree: String,
        /// todo | in-progress | in-review | completed
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        comment: Option<String>,
    },
    /// 删除（分支默认保留）
    Rm {
        worktree: String,
        /// 有未提交的改动、archive 失败或没批准时也删
        #[arg(long)]
        force: bool,
        /// 连同分支一起删（未合并时 git 会拒绝）
        #[arg(long, conflicts_with = "force_delete_branch")]
        delete_branch: bool,
        /// 连同分支一起删，哪怕没合并
        #[arg(long)]
        force_delete_branch: bool,
        /// 放弃这个 worktree 里改过 / 新加的本地文件（.env 之类被 git 忽略的）
        #[arg(long)]
        discard_local: bool,
        /// 只看删除会丢什么（未提交的文件、本地文件、要关的 pane、archive 命令），不删
        #[arg(long)]
        check: bool,
    },
    /// 不运行这次新建剩下的仓库命令（setup、默认 pane），结束新建
    Skip { worktree: String },
    /// 批准仓库 berth.toml 里的命令：先列出来，确认后只批准列出的这几条（agent 不能批准）
    Approve {
        #[arg(long)]
        repo: Option<String>,
        /// 只列出等批准的命令
        #[arg(long, conflicts_with = "revoke")]
        list: bool,
        /// 撤销这个仓库的全部批准
        #[arg(long)]
        revoke: bool,
        /// 不再问一遍，直接批准列出的命令
        #[arg(long, short = 'y')]
        yes: bool,
    },
}

#[derive(Subcommand)]
pub enum RepoCmd {
    /// 让 Berth 记住一个仓库
    Add { path: String },
    /// 不再显示（不碰仓库本身）
    Rm { path: String },
    Ls {
        #[arg(long)]
        json: bool,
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
    /// 一个文件的每一行是哪一轮改的（本轮、第 N 轮，空着 = 回合之外）
    Blame {
        file: String,
        #[arg(long)]
        pane: Option<String>,
        #[arg(long)]
        dir: Option<String>,
        /// 看第几轮结束时的样子（缺省：现在的文件）
        #[arg(long)]
        turn: Option<u64>,
        #[arg(long)]
        json: bool,
    },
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

#[derive(Subcommand, Debug)]
pub enum AgentCmd {
    /// 说明一个 pane 的 agent 状态依据什么、现在能不能往里发文字。不含提示词与命令的内容
    Explain {
        /// 默认是当前 pane
        pane: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
pub enum ThemeCmd {
    /// 列出全部主题（* 是正在用的）
    Ls,
    /// 导入一个主题文件到配置目录的 themes/（按内容判断格式）
    Import {
        /// 主题文件
        file: std::path::PathBuf,
    },
}

#[derive(Subcommand)]
pub enum StyleCmd {
    /// 列出全部风格（* 是正在用的）
    Ls,
    /// 导入一个风格文件到配置目录的 styles/
    Import {
        /// 风格文件（.toml）
        file: std::path::PathBuf,
    },
    /// 把一个风格（内置的也行）存成文件；不给文件名就打到标准输出
    Export {
        /// 风格的名字
        name: String,
        /// 写到这个文件
        file: Option<std::path::PathBuf>,
    },
}

#[derive(Subcommand)]
pub enum TabCmd {
    /// 列出一个工作区的标签（* 是当前的）
    Ls {
        /// 哪个工作区（缺省：在 pane 里是它的工作区，否则按当前目录找）
        #[arg(long)]
        workspace: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// 新开一个终端标签（不给命令就是 shell），或 --review 开一个改动标签；打印标签 id 与 pane id
    New {
        #[arg(long)]
        workspace: Option<String>,
        /// 开一个看这个 pane 改动的标签
        #[arg(long, conflicts_with = "cmd")]
        review: Option<String>,
        #[arg(last = true)]
        cmd: Vec<String>,
    },
    /// 开一个只看的文件标签：路径，可以带 :行号
    Open {
        file: String,
        #[arg(long)]
        workspace: Option<String>,
    },
    /// 切到这个标签
    Select { tab: String },
    /// 关掉这个标签（终端标签里的 pane 一起关，能撤销）
    Close { tab: String },
    /// 给标签起名字（"" 清掉，回到自动的名字）
    Rename { tab: String, title: String },
}

#[derive(Subcommand)]
pub enum WorkspaceCmd {
    /// 列出全部工作区
    Ls {
        #[arg(long)]
        json: bool,
    },
    /// 改放手程度：careful（谨慎，缺省）、normal（常规：Chat 写文件不再问）、free（放手：开终端也不问、仓库命令不等批准）。pane 里不能改
    Level { workspace: String, level: String },
}
