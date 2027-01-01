//! 每种消息的完整样本：schema 快照与黄金字节测试的输入，daemon 的测试也会用。
//!
//! 约定（保证扫描结果稳定）：
//! - 用**不带 `..Default::default()` 的结构体字面量**写全所有字段：以后加字段时这里编译不过，
//!   逼着补样本；
//! - 所有标量取非默认值（proto3 不编码默认值，否则这一行会从快照里消失）；
//! - 字符串以 `~` 开头、字节以 `0xFF` 开头：这两个字节的线类型非法，扫描器不会把它们误当成嵌套消息；
//! - 含 oneof 的消息，每个变体一个样本，名字形如 `"Command.NewPane"`。
//!
//! 演进：`v1()` 是冻结的 S1 样本。以后给消息加字段时，`v1()` 里给新字段补默认值（不改已有值），
//! `all()` 改为 `v1()` 加上覆盖新字段的样本。

use crate::frame_msg::Frame;
use crate::msg::*;

fn s(v: &str) -> String {
    format!("~{v}")
}

fn b(v: &[u8]) -> Vec<u8> {
    let mut out = vec![0xFF];
    out.extend_from_slice(v);
    out
}

fn pane_state() -> PaneState {
    PaneState {
        id: s("p1"),
        argv: vec![s("zsh"), s("-l")],
        cwd: s("/tmp"),
        cols: 120,
        rows: 40,
        title: s("title"),
        exit_code: Some(3),
        attached: true,
        created_unix_ms: 1_796_000_000_000,
        holder: s("berthd-p1"),
        alive: true,
        // S1b 新增；v1 样本保持 0（不编码），黄金字节不变。
        out_seq: 0,
        status: None,
        // S3c 新增；v1 样本为空。
        worktree: String::new(),
        // S5c 新增；v1 样本为空。
        now_in: String::new(),
        // S6c 新增。
        restorable: false,
        resume: String::new(),
        replaces: String::new(),
        // S6d 新增。
        ports: Vec::new(),
        // pane 命名新增。
        name: String::new(),
        summary: String::new(),
        // 休眠新增。
        asleep: false,
        // 编排新增。
        tasks: String::new(),
        // 外部浏览器新增。
        browser: String::new(),
        // ACP 卡片流新增。
        chat: false,
    }
}

fn rejected() -> Rejected {
    Rejected {
        cmd_id: 9,
        reason: Reason::NotFound as i32,
        message: s("no such pane"),
        epoch: 12,
    }
}

fn command(c: command_envelope::Command) -> Frame {
    Frame::Command(CommandEnvelope {
        cmd_id: 7,
        base_epoch: 41,
        command: Some(c),
    })
}

fn input(e: pane_input::Event) -> Frame {
    Frame::PaneInput(PaneInput {
        pane: s("p1"),
        event: Some(e),
    })
}

/// 冻结的 S1 样本（见模块说明）。
fn v1() -> Vec<(&'static str, Frame)> {
    vec![
        (
            "Hello",
            Frame::Hello(Hello {
                proto_major: 1,
                proto_minor: 2,
                client_id: s("client"),
                resume: Some(Resume {
                    instance: s("inst"),
                    epoch: 5,
                }),
                client_kind: ClientKind::Attach as i32,
                platform: Platform::MacOs as i32,
            }),
        ),
        (
            "HelloAck",
            Frame::HelloAck(HelloAck {
                instance: s("inst"),
                epoch: 6,
                daemon_version: s("0.1.0"),
                proto_minor: 3,
                rejected: s("too old"),
                // S6e 新增；v1 样本为空。
                warnings: Vec::new(),
            }),
        ),
        (
            "HelloAck.warnings",
            Frame::HelloAck(HelloAck {
                instance: s("inst"),
                epoch: 6,
                daemon_version: s("0.1.0"),
                proto_minor: 3,
                rejected: String::new(),
                warnings: vec![s("linger")],
            }),
        ),
        // S6c：重启后恢复。
        (
            "Command.Restore",
            command(command_envelope::Command::Restore(Restore {
                restore: vec![s("p1")],
                discard: vec![s("p2")],
                auto: vec![s("claude")],
            })),
        ),
        (
            "Command.SaveLayout",
            command(command_envelope::Command::SaveLayout(SaveLayout {
                windows: vec![sample_layout()],
            })),
        ),
        (
            "Command.OpenLayout",
            command(command_envelope::Command::OpenLayout(OpenLayout {
                window: Some(sample_layout()),
            })),
        ),
        (
            "StatePatch.OpenWindow",
            Frame::StatePatch(StatePatch {
                ops: vec![StateOp {
                    op: Some(state_op::Op::OpenWindow(sample_layout())),
                }],
                ..Default::default()
            }),
        ),
        (
            "Snapshot.layouts",
            Frame::Snapshot(Snapshot {
                workspaces: vec![],
                windows: vec![],
                layouts: vec![sample_layout()],
                ..Default::default()
            }),
        ),
        (
            "StatePatch.UpsertPane.replaces",
            Frame::StatePatch(StatePatch {
                ops: vec![StateOp {
                    op: Some(state_op::Op::UpsertPane(PaneState {
                        id: s("p2"),
                        replaces: s("p1"),
                        ..Default::default()
                    })),
                }],
                ..Default::default()
            }),
        ),
        (
            "Command.RespawnPane",
            command(command_envelope::Command::RespawnPane(RespawnPane {
                pane: s("p1"),
                argv: vec![s("claude")],
                cwd: s("/w"),
                env: vec![EnvVar {
                    key: b"K".to_vec(),
                    value: b"V".to_vec(),
                }],
                kill: true,
            })),
        ),
        (
            "StatePatch.UpsertPane.restorable",
            Frame::StatePatch(StatePatch {
                ops: vec![StateOp {
                    op: Some(state_op::Op::UpsertPane(PaneState {
                        restorable: true,
                        resume: s("codex"),
                        ..pane_state()
                    })),
                }],
                ..Default::default()
            }),
        ),
        // S6d：worktree 的 PR。
        (
            "StatePatch.UpsertWorktree.pr",
            Frame::StatePatch(StatePatch {
                ops: vec![StateOp {
                    op: Some(state_op::Op::UpsertWorktree(WorktreeState {
                        pr: Some(PrState {
                            number: 12,
                            state: s("OPEN"),
                            draft: true,
                            url: s("https://github.com/o/r/pull/12"),
                            passed: 3,
                            failed: 1,
                            pending: 2,
                            failed_names: vec![s("test (ubuntu)")],
                        }),
                        ..worktree_state()
                    })),
                }],
                ..Default::default()
            }),
        ),
        // S6d：端口与 `berth open`。
        (
            "StatePatch.UpsertPane.ports",
            Frame::StatePatch(StatePatch {
                ops: vec![StateOp {
                    op: Some(state_op::Op::UpsertPane(PaneState {
                        ports: vec![ListenPort {
                            port: 5173,
                            addr: s("127.0.0.1"),
                            name: s("node"),
                        }],
                        ..pane_state()
                    })),
                }],
                ..Default::default()
            }),
        ),
        // pane 命名：用户起的名字与 agent 总结的名字。
        (
            "StatePatch.UpsertPane.name",
            Frame::StatePatch(StatePatch {
                ops: vec![StateOp {
                    op: Some(state_op::Op::UpsertPane(PaneState {
                        name: s("api 重构"),
                        summary: s("fix login"),
                        ..pane_state()
                    })),
                }],
                ..Default::default()
            }),
        ),
        (
            "StatePatch.UpsertPane.asleep",
            Frame::StatePatch(StatePatch {
                ops: vec![StateOp {
                    op: Some(state_op::Op::UpsertPane(PaneState {
                        id: s("p1"),
                        asleep: true,
                        ..Default::default()
                    })),
                }],
                ..Default::default()
            }),
        ),
        (
            "StatePatch.UpsertPane.tasks",
            Frame::StatePatch(StatePatch {
                ops: vec![StateOp {
                    op: Some(state_op::Op::UpsertPane(PaneState {
                        id: s("w1"),
                        tasks: s("1 件活 · 在做 task 3"),
                        ..Default::default()
                    })),
                }],
                ..Default::default()
            }),
        ),
        (
            "StatePatch.UpsertPane.browser",
            Frame::StatePatch(StatePatch {
                ops: vec![StateOp {
                    op: Some(state_op::Op::UpsertPane(PaneState {
                        id: s("w1"),
                        browser: s("http://localhost:5173/"),
                        ..Default::default()
                    })),
                }],
                ..Default::default()
            }),
        ),
        (
            "Request.Open",
            Frame::Request(Request {
                req_id: 8,
                req: Some(request::Req::Open(OpenRequest {
                    pane: s("p1"),
                    url: s("http://localhost:5173/"),
                })),
            }),
        ),
        (
            "Response.Open",
            Frame::Response(Response {
                req_id: 8,
                resp: Some(response::Resp::Open(OpenReply { delivered: true })),
            }),
        ),
        // S5d 计划 3：状态解释。
        (
            "Request.Explain",
            Frame::Request(Request {
                req_id: 7,
                req: Some(request::Req::Explain(ExplainRequest { pane: s("p1") })),
            }),
        ),
        (
            "Response.Explain",
            Frame::Response(Response {
                req_id: 7,
                resp: Some(response::Resp::Explain(ExplainReply {
                    pane: s("p1"),
                    state: AgentState::Blocked as i32,
                    kind: AgentBlockedKind::Permission as i32,
                    source: StatusSource::Hook as i32,
                    rule: s("hook"),
                    why: s("因为"),
                    decided_ms_ago: 1200,
                    heard: vec![Heard {
                        source: s("hook"),
                        what: s("Stop"),
                        ms_ago: 5,
                    }],
                    waiting: 1,
                    recheck_ms: Some(3000),
                    foreground: s("claude"),
                    bracketed_paste: true,
                    refusal: s("不能"),
                })),
            }),
        ),
        // S5d 计划 2：Compose 框。
        (
            "Request.Prompt",
            Frame::Request(Request {
                req_id: 5,
                req: Some(request::Req::Prompt(PromptRequest {
                    pane: s("p1"),
                    text: s("做\n这个"),
                    no_submit: true,
                    ..Default::default()
                })),
            }),
        ),
        (
            "Request.Files",
            Frame::Request(Request {
                req_id: 6,
                req: Some(request::Req::Files(FilesRequest { pane: s("p1") })),
            }),
        ),
        (
            "Request.Blame",
            Frame::Request(Request {
                req_id: 9,
                req: Some(request::Req::Blame(BlameRequest {
                    pane: s("p1"),
                    dir: s("/repo"),
                    path: s("src/a.rs"),
                    turn: 3,
                    head: s("c0ffee"),
                })),
            }),
        ),
        (
            "Response.Blame",
            Frame::Response(Response {
                req_id: 9,
                resp: Some(response::Resp::Blame(BlameReply {
                    lines: vec![0, 3, -1],
                })),
            }),
        ),
        (
            "Request.Task",
            Frame::Request(Request {
                req_id: 10,
                req: Some(request::Req::Task(TaskRequest {
                    op: Some(task_request::Op::Send(TaskSend {
                        task: 3,
                        pane: s("w1"),
                    })),
                })),
            }),
        ),
        (
            "Response.Task",
            Frame::Response(Response {
                req_id: 10,
                resp: Some(response::Resp::Task(TaskReply {
                    id: 0,
                    tasks: vec![TaskInfo {
                        id: 3,
                        run: s("p1"),
                        text: s("fix the build"),
                        coordinator: s("p1"),
                        created_unix_ms: 1_700_000_000_000,
                        quiet: false,
                        dispatches: vec![DispatchInfo {
                            id: 7,
                            pane: s("w1"),
                            state: DispatchState::Done as i32,
                            result: s("done: 2 files"),
                            created_unix_ms: 1_700_000_000_500,
                            finished_unix_ms: 1_700_000_060_000,
                            note: String::new(),
                        }],
                    }],
                })),
            }),
        ),
        (
            "Request.Browser",
            Frame::Request(Request {
                req_id: 11,
                req: Some(request::Req::Browser(BrowserRequest {
                    pane: s("p1"),
                    snapshot_after: true,
                    op: Some(browser_request::Op::Fill(BrowserFill {
                        r#ref: s("e12"),
                        text: s("hello"),
                    })),
                })),
            }),
        ),
        (
            "Response.Browser",
            Frame::Response(Response {
                req_id: 11,
                resp: Some(response::Resp::Browser(BrowserReply {
                    text: s("ok"),
                    snapshot: s("- textbox \"Name\" [ref=e12]"),
                    url: s("http://localhost:5173/"),
                    title: s("App"),
                    picked: s("<button class=\"go\">Go</button>"),
                    picked_image: s("/tmp/pick.png"),
                })),
            }),
        ),
        (
            "Request.Chat",
            Frame::Request(Request {
                req_id: 12,
                req: Some(request::Req::Chat(ChatRequest {
                    op: Some(chat_request::Op::New(ChatNew {
                        cwd: s("/repo"),
                        argv: vec![s("gemini"), s("--acp")],
                        title: s("chat"),
                        from_pane: String::new(),
                    })),
                })),
            }),
        ),
        (
            "Request.ChatContinue",
            Frame::Request(Request {
                req_id: 13,
                req: Some(request::Req::Chat(ChatRequest {
                    op: Some(chat_request::Op::Continue(s("c1"))),
                })),
            }),
        ),
        (
            "Request.ChatFrom",
            Frame::Request(Request {
                req_id: 14,
                req: Some(request::Req::Chat(ChatRequest {
                    op: Some(chat_request::Op::New(ChatNew {
                        cwd: s("/repo"),
                        argv: vec![s("claude-code-acp")],
                        title: String::new(),
                        from_pane: s("p1"),
                    })),
                })),
            }),
        ),
        (
            "Response.Chat",
            Frame::Response(Response {
                req_id: 12,
                resp: Some(response::Resp::Chat(ChatReply {
                    pane: s("c1"),
                    cards: vec![ChatCard {
                        index: 2,
                        seq: 9,
                        kind: ChatCardKind::Permission as i32,
                        title: s("Edit src/a.rs"),
                        text: s("allow once / reject"),
                        status: s("pending"),
                        feed: 4,
                    }],
                    seq: 9,
                    busy: true,
                    ended: String::new(),
                    ready: true,
                    queued: 1,
                    turns: 3,
                })),
            }),
        ),
        (
            "StatePatch.UpsertPane.chat",
            Frame::StatePatch(StatePatch {
                ops: vec![StateOp {
                    op: Some(state_op::Op::UpsertPane(PaneState {
                        id: s("c1"),
                        chat: true,
                        ..Default::default()
                    })),
                }],
                ..Default::default()
            }),
        ),
        (
            "Request.Commands",
            Frame::Request(Request {
                req_id: 8,
                req: Some(request::Req::Commands(CommandsRequest {
                    pane: s("p1"),
                    dir: s("/repo"),
                    from_pane: s("p2"),
                    run: Some(RunCommand {
                        name: s("测试"),
                        source: s("repo"),
                        args: vec![CommandValue {
                            name: s("crate"),
                            value: s("berthd"),
                        }],
                        approve: s("ab"),
                    }),
                })),
            }),
        ),
        (
            "Response.Commands",
            Frame::Response(Response {
                req_id: 8,
                resp: Some(response::Resp::Commands(CommandsReply {
                    commands: vec![SavedCommand {
                        name: s("测试"),
                        run: s("cargo test -p {{crate}}"),
                        source: s("repo"),
                        args: vec![CommandArg {
                            name: s("crate"),
                            options: vec![s("berthd")],
                            default: Some(s("berthd")),
                        }],
                    }],
                    warnings: vec![s("w")],
                    pane: s("p3"),
                    pending: Some(RepoCommand {
                        kind: s("command:测试"),
                        text: s("cargo test -p {{crate}}"),
                        hash: s("ab"),
                    }),
                })),
            }),
        ),
        (
            "Request.PutFile",
            Frame::Request(Request {
                req_id: 7,
                req: Some(request::Req::PutFile(PutFileRequest {
                    data: b"GIF89a".to_vec(),
                })),
            }),
        ),
        (
            "Response.PutFile",
            Frame::Response(Response {
                req_id: 7,
                resp: Some(response::Resp::PutFile(PutFileReply {
                    path: s("/data/attached/img-1.gif"),
                })),
            }),
        ),
        (
            "Response.Prompt",
            Frame::Response(Response {
                req_id: 5,
                resp: Some(response::Resp::Prompt(PromptReply::default())),
            }),
        ),
        (
            "Response.Files",
            Frame::Response(Response {
                req_id: 6,
                resp: Some(response::Resp::Files(FilesReply {
                    paths: vec![s("src/a b.rs")],
                    truncated: true,
                })),
            }),
        ),
        // S5d 计划 1：撤销关闭。
        (
            "Command.ClosePane.undo",
            command(command_envelope::Command::ClosePane(ClosePane {
                pane: s("p1"),
                undo: true,
                ..Default::default()
            })),
        ),
        (
            "Command.Hook.teams",
            command(command_envelope::Command::Hook(Hook {
                teams: true,
                ..Default::default()
            })),
        ),
        (
            "Command.SleepPane",
            command(command_envelope::Command::SleepPane(SleepPane {
                pane: s("p1"),
            })),
        ),
        (
            "Command.WakePane",
            command(command_envelope::Command::WakePane(WakePane {
                pane: s("p1"),
            })),
        ),
        (
            "Command.UndoClose",
            command(command_envelope::Command::UndoClose(UndoClose {
                pane: s("p1"),
            })),
        ),
        (
            "CommandReply.Ack.undo_secs",
            Frame::CommandReply(CommandReply {
                reply: Some(command_reply::Reply::Ack(Ack {
                    cmd_id: 9,
                    undo_secs: 60,
                    ..Default::default()
                })),
            }),
        ),
        // S5c 计划 1：落在哪个 pane 的当前目录。
        (
            "Command.NewPane.near",
            command(command_envelope::Command::NewPane(NewPane {
                near: s("p0"),
                ..Default::default()
            })),
        ),
        (
            "Command.NewPane",
            command(command_envelope::Command::NewPane(NewPane {
                argv: vec![s("zsh")],
                cwd: s("/home"),
                cols: 80,
                rows: 24,
                env: vec![EnvVar {
                    key: b(b"LANG"),
                    value: b(b"C.UTF-8"),
                }],
                worktree: String::new(),
                title: String::new(),
                near: String::new(),
                tab: String::new(),
            })),
        ),
        (
            "Command.ClosePane",
            command(command_envelope::Command::ClosePane(ClosePane {
                undo: false,
                pane: s("p1"),
                grace_ms: 2000,
            })),
        ),
        (
            "Command.SetTitle",
            command(command_envelope::Command::SetTitle(SetTitle {
                pane: s("p1"),
                title: s("hi"),
            })),
        ),
        (
            "Command.ClaimSizeOwner",
            command(command_envelope::Command::ClaimSizeOwner(ClaimSizeOwner {
                pane: s("p1"),
                take: true,
            })),
        ),
        (
            "CommandReply.Ack",
            Frame::CommandReply(CommandReply {
                reply: Some(command_reply::Reply::Ack(Ack {
                    undo_secs: 0,
                    cmd_id: 7,
                    epoch: 42,
                    pane: s("p2"),
                    // S2a 新增；v1 样本为空（不编码）。
                    output: String::new(),
                })),
            }),
        ),
        (
            "CommandReply.Rejected",
            Frame::CommandReply(CommandReply {
                reply: Some(command_reply::Reply::Rejected(rejected())),
            }),
        ),
        (
            "StatePatch.UpsertPane",
            Frame::StatePatch(StatePatch {
                epoch: 43,
                ops: vec![StateOp {
                    op: Some(state_op::Op::UpsertPane(pane_state())),
                }],
            }),
        ),
        (
            "StatePatch.RemovePane",
            Frame::StatePatch(StatePatch {
                epoch: 44,
                ops: vec![StateOp {
                    op: Some(state_op::Op::RemovePane(RemovePane { id: s("p1") })),
                }],
            }),
        ),
        (
            "Snapshot",
            Frame::Snapshot(Snapshot {
                workspaces: vec![],
                windows: vec![],
                layouts: vec![],
                repos: Vec::new(),
                worktrees: Vec::new(),
                feed: Vec::new(),
                attention: Vec::new(),
                instance: s("inst"),
                epoch: 45,
                panes: vec![pane_state()],
            }),
        ),
        ("Ping", Frame::Ping(Ping { nonce: 11 })),
        ("Pong", Frame::Pong(Pong { nonce: 11 })),
        ("Bye", Frame::Bye(Bye {})),
        (
            "PaneInput.Key",
            input(pane_input::Event::Key(KeyInput {
                key: NamedKey::F as i32,
                ch: 'x' as u32,
                f: 5,
                shift: true,
                alt: true,
                ctrl: true,
                // S4a 新增的字段；v1 样本为空（不编码），黄金字节不变。
                ..Default::default()
            })),
        ),
        ("PaneInput.Text", input(pane_input::Event::Text(s("ls")))),
        ("PaneInput.Raw", input(pane_input::Event::Raw(b(b"\x1b[A")))),
        (
            "PaneResize",
            Frame::PaneResize(PaneResize {
                pane: s("p1"),
                cols: 100,
                rows: 30,
                // S4a 新增；v1 样本为 0。
                ..Default::default()
            }),
        ),
        (
            "Request.Capture",
            Frame::Request(Request {
                req_id: 3,
                req: Some(request::Req::Capture(Capture {
                    pane: s("p1"),
                    lines: 10,
                    // 后加的字段：旧样本不带（字节不变）。
                    keep_blank: false,
                })),
            }),
        ),
        (
            "Response.CaptureText",
            Frame::Response(Response {
                req_id: 3,
                resp: Some(response::Resp::CaptureText(s("$ ls"))),
            }),
        ),
        (
            "Response.Error",
            Frame::Response(Response {
                req_id: 4,
                resp: Some(response::Resp::Error(rejected())),
            }),
        ),
        (
            "Attach",
            Frame::Attach(Attach {
                pane: s("p1"),
                cols: 90,
                rows: 25,
                force: true,
            }),
        ),
        (
            "AttachReply",
            Frame::AttachReply(AttachReply {
                accepted: true,
                reason: Reason::Busy as i32,
                message: s("busy"),
            }),
        ),
        (
            "AttachOutput",
            Frame::AttachOutput(AttachOutput {
                bytes: b(b"\x1b[31mred"),
            }),
        ),
        ("Detach", Frame::Detach(Detach {})),
        (
            "Detached",
            Frame::Detached(Detached {
                reason: DetachReason::TakenOver as i32,
            }),
        ),
    ]
}

/// `Frame` 的变体序号：没有通配分支，新增变体时这里编译不过，提醒补样本。
fn variant(f: &Frame) -> usize {
    match f {
        Frame::Hello(_) => 0,
        Frame::HelloAck(_) => 1,
        Frame::Command(_) => 2,
        Frame::CommandReply(_) => 3,
        Frame::StatePatch(_) => 4,
        Frame::Snapshot(_) => 5,
        Frame::Ping(_) => 6,
        Frame::Pong(_) => 7,
        Frame::Bye(_) => 8,
        Frame::PaneInput(_) => 9,
        Frame::PaneResize(_) => 10,
        Frame::Request(_) => 11,
        Frame::Response(_) => 12,
        Frame::Attach(_) => 13,
        Frame::AttachReply(_) => 14,
        Frame::AttachOutput(_) => 15,
        Frame::Detach(_) => 16,
        Frame::Detached(_) => 17,
        Frame::ScreenSnapshot(_) => 18,
        Frame::ScreenDelta(_) => 19,
        Frame::Subscribe(_) => 20,
        Frame::PaneActivity(_) => 21,
        Frame::ImageFetch(_) => 22,
        Frame::ImageData(_) => 23,
        Frame::HistoryFetch(_) => 24,
        Frame::HistoryRows(_) => 25,
        Frame::TextFetch(_) => 26,
        Frame::TextData(_) => 27,
        Frame::ClipboardWrite(_) => 28,
        Frame::CommandFetch(_) => 29,
        Frame::CommandInfo(_) => 30,
        Frame::FindFetch(_) => 31,
        Frame::FindHits(_) => 32,
        Frame::OpenUrl(_) => 33,
    }
}
const VARIANTS: usize = 34;

fn command_mark() -> CommandMark {
    CommandMark {
        id: 12,
        exit: Some(-1),
        running: true,
        // 后加的字段：旧样本不带（字节不变）。
        duration_ms: None,
    }
}

fn history_range() -> HistoryRange {
    HistoryRange {
        first: 10,
        end: 2000,
        epoch: 2,
    }
}

fn repo_command() -> RepoCommand {
    RepoCommand {
        kind: s("setup"),
        text: s("make"),
        hash: s("ab"),
    }
}

fn repo_state() -> RepoState {
    RepoState {
        root: s("/r"),
        id: s("r1"),
        warnings: vec![s("w")],
    }
}

fn worktree_state() -> WorktreeState {
    WorktreeState {
        id: s("r1:t1"),
        repo: s("/r"),
        path: s("/r.worktrees/x"),
        branch: s("x"),
        head: s("abc"),
        main: true,
        status: s("todo"),
        comment: s("c"),
        by_berth: true,
        progress: Some(WorktreeProgress {
            step: s("复制"),
            done: 1,
            total: 2,
            error: s("e"),
        }),
        pending: vec![repo_command()],
        notes: vec![s("n")],
        pr: None,
    }
}

fn worktree_req(op: worktree_request::Op) -> Frame {
    Frame::Request(Request {
        req_id: 1,
        req: Some(request::Req::Worktree(WorktreeRequest {
            op: Some(op),
            from_pane: s("p1"),
        })),
    })
}

/// S1 计划 2 追加的样本（v1 之后的新增）。
fn attention_item() -> AttentionItem {
    AttentionItem {
        id: 1,
        pane: s("p1"),
        kind: AttentionKind::TurnDone as i32,
        title: s("t"),
        body: s("b"),
        origin: AttentionOrigin::Hook as i32,
        created_unix_ms: 5,
        read: true,
        turn: 2,
    }
}

fn feed_request() -> FeedRequest {
    FeedRequest {
        id: 1,
        pane: s("p1"),
        agent: s("claude"),
        kind: FeedKind::Question as i32,
        tool: s("AskUserQuestion"),
        summary: s("q"),
        questions: vec![FeedQuestion {
            question: s("q"),
            header: s("h"),
            options: vec![FeedOption {
                label: s("a"),
                description: s("d"),
            }],
            multi: true,
        }],
        can_always: true,
        deadline_unix_ms: 9,
    }
}

fn after_v1() -> Vec<(&'static str, Frame)> {
    // StopDaemon 是空消息：只有 oneof 标签本身进快照（`Command 14 len`）。
    vec![
        // 后加的布尔字段：值为 true 才写进字节，单独一份样本让结构快照看得到它们的标签。
        (
            "ScreenSnapshot.alt_screen",
            Frame::ScreenSnapshot(ScreenSnapshot {
                pane: s("p1"),
                alt_screen: true,
                cursor: Some(ScreenCursor {
                    explicit: true,
                    ..Default::default()
                }),
                ..Default::default()
            }),
        ),
        (
            "ScreenDelta.alt_screen",
            Frame::ScreenDelta(ScreenDelta {
                pane: s("p1"),
                alt_screen: true,
                ..Default::default()
            }),
        ),
        (
            "Command.SetWorkspaceLevel",
            command(command_envelope::Command::SetWorkspaceLevel(
                SetWorkspaceLevel {
                    workspace: s("wt:1"),
                    level: 2,
                },
            )),
        ),
        (
            "Request.Prompts",
            Frame::Request(Request {
                req_id: 30,
                req: Some(request::Req::Prompts(PromptsRequest {
                    pane: s("p1"),
                    dir: s("/repo"),
                })),
            }),
        ),
        (
            "Request.Complete",
            Frame::Request(Request {
                req_id: 33,
                req: Some(request::Req::Complete(CompleteRequest {
                    pane: s("p1"),
                    text: s("git che"),
                    caret: 7,
                })),
            }),
        ),
        (
            "Response.Complete",
            Frame::Response(Response {
                req_id: 33,
                resp: Some(response::Resp::Complete(CompleteReply {
                    from: 4,
                    items: vec![s("checkout ")],
                })),
            }),
        ),
        (
            "Request.History",
            Frame::Request(Request {
                req_id: 34,
                req: Some(request::Req::History(HistoryRequest {
                    query: s("git"),
                    limit: 50,
                })),
            }),
        ),
        (
            "Response.History",
            Frame::Response(Response {
                req_id: 34,
                resp: Some(response::Resp::History(HistoryReply {
                    entries: vec![HistoryEntry {
                        text: s("git status"),
                        cwd: s("/w"),
                        time_unix: 1,
                        exit: 0,
                    }],
                })),
            }),
        ),
        (
            "Request.WriteCommand",
            Frame::Request(Request {
                req_id: 37,
                req: Some(request::Req::WriteCommand(WriteCommandRequest {
                    pane: s("p1"),
                    ask: s("list big files"),
                })),
            }),
        ),
        (
            "Response.WriteCommand",
            Frame::Response(Response {
                req_id: 37,
                resp: Some(response::Resp::WriteCommand(WriteCommandReply {
                    command: s("du -sh * | sort -h"),
                    error: s("e"),
                })),
            }),
        ),
        (
            "Request.CiFix",
            Frame::Request(Request {
                req_id: 38,
                req: Some(request::Req::CiFix(CiFixRequest { pane: s("p1") })),
            }),
        ),
        (
            "Response.CiFix",
            Frame::Response(Response {
                req_id: 38,
                resp: Some(response::Resp::CiFix(CiFixReply {
                    sent: true,
                    message: s("ok"),
                })),
            }),
        ),
        (
            "Request.Ai",
            Frame::Request(Request {
                req_id: 39,
                req: Some(request::Req::Ai(AiRequest {
                    op: s("key-set"),
                    provider: s("openai"),
                    secret: s("example"),
                    base_url: s("https://example.invalid/v1"),
                })),
            }),
        ),
        (
            "Response.Ai",
            Frame::Response(Response {
                req_id: 39,
                resp: Some(response::Resp::Ai(AiReply {
                    json: s("{\"ok\":true}"),
                    error: s("e"),
                })),
            }),
        ),
        (
            "Request.PromptWait",
            Frame::Request(Request {
                req_id: 36,
                req: Some(request::Req::Prompt(PromptRequest {
                    pane: s("p1"),
                    text: s("go"),
                    no_submit: false,
                    wait: true,
                    timeout_ms: 30_000,
                })),
            }),
        ),
        (
            "Response.PromptWait",
            Frame::Response(Response {
                req_id: 36,
                resp: Some(response::Resp::Prompt(PromptReply {
                    turn: 2,
                    state: AgentState::Done as i32,
                    tail: s("done"),
                    timed_out: false,
                })),
            }),
        ),
        (
            "Request.Stats",
            Frame::Request(Request {
                req_id: 35,
                req: Some(request::Req::Stats(StatsRequest {})),
            }),
        ),
        (
            "Response.Stats",
            Frame::Response(Response {
                req_id: 35,
                resp: Some(response::Resp::Stats(StatsReply {
                    version: s("0.1.0"),
                    uptime_s: 60,
                    panes: 2,
                    conns: 1,
                    lagging_conns: 0,
                    handled: 1000,
                    inbound_queue: 3,
                    slowest_ms: 12,
                    slowest_kind: s("Frame(Command)"),
                    checkpoint_ms: 40,
                    pane_stats: vec![PaneStats {
                        pane: s("p1"),
                        history_bytes: 1 << 20,
                        history_limit: 16 << 20,
                        subscribers: 1,
                    }],
                })),
            }),
        ),
        (
            "Request.RemoteControl",
            Frame::Request(Request {
                req_id: 32,
                req: Some(request::Req::RemoteControl(RemoteControlRequest {
                    pair: true,
                    revoke: s("d1"),
                })),
            }),
        ),
        (
            "Response.RemoteControl",
            Frame::Response(Response {
                req_id: 32,
                resp: Some(response::Resp::RemoteControl(RemoteControlReply {
                    listen: s("192.168.1.5:7420"),
                    fingerprint: s("AB:CD"),
                    code: s("123456"),
                    devices: vec![RemoteDevice {
                        id: s("d1"),
                        name: s("phone"),
                        created_unix: 1,
                    }],
                })),
            }),
        ),
        (
            "Request.Issues",
            Frame::Request(Request {
                req_id: 31,
                req: Some(request::Req::Issues(IssuesRequest {
                    dir: s("/repo"),
                    number: 7,
                })),
            }),
        ),
        (
            "Response.Issues",
            Frame::Response(Response {
                req_id: 31,
                resp: Some(response::Resp::Issues(IssuesReply {
                    issues: vec![IssueInfo {
                        number: 7,
                        title: s("Crash"),
                        body: s("Steps"),
                        labels: vec![s("bug")],
                        url: s("https://github.com/o/r/issues/7"),
                        comments: vec![s("bob: same")],
                    }],
                })),
            }),
        ),
        (
            "Response.Prompts",
            Frame::Response(Response {
                req_id: 30,
                resp: Some(response::Resp::Prompts(PromptsReply {
                    items: vec![PromptItem {
                        name: s("review"),
                        description: s("Review a change"),
                        body: s("Review {{what}}."),
                    }],
                })),
            }),
        ),
        (
            "Command.StopDaemon",
            command(command_envelope::Command::StopDaemon(StopDaemon {})),
        ),
        // S4a 计划 4：按键的新字段、鼠标、焦点、单元格的像素大小。
        (
            "PaneInput.Key.Full",
            input(pane_input::Event::Key(KeyInput {
                key: NamedKey::Modifier as i32,
                ch: 'a' as u32,
                f: 3,
                shift: true,
                alt: true,
                ctrl: true,
                sup: true,
                hyper: true,
                meta: true,
                caps_lock: true,
                num_lock: true,
                kind: 2,
                text: 'A' as u32,
                shifted: 'A' as u32,
                base: 'q' as u32,
            })),
        ),
        (
            "PaneInput.Mouse",
            input(pane_input::Event::Mouse(MouseInput {
                kind: 2,
                button: 3,
                x: 12,
                y: 7,
                shift: true,
                alt: true,
                ctrl: true,
            })),
        ),
        ("PaneInput.Focus", input(pane_input::Event::Focus(true))),
        (
            "PaneResize.Cells",
            Frame::PaneResize(PaneResize {
                pane: s("p1"),
                cols: 100,
                rows: 30,
                cell_width: 9,
                cell_height: 18,
            }),
        ),
        // S1b 计划 1：屏幕同步的最小子集（docs/08 第 3.4 节）。
        (
            "ScreenSnapshot",
            Frame::ScreenSnapshot(ScreenSnapshot {
                // 后加的字段：旧样本不带（字节不变）。
                alt_screen: false,
                bookmarks: vec![],
                pane: s("p1"),
                seq: 3,
                size: Some(GridSize { cols: 80, rows: 24 }),
                rows: vec![row_patch()],
                cursor: Some(ScreenCursor {
                    x: 4,
                    y: 1,
                    shape: CursorShape::Bar as i32,
                    visible: true,
                    blink: true,
                    // 后加的字段：旧样本不带（字节不变）。
                    explicit: false,
                }),
                links: vec![link_def()],
                reverse_video: true,
                mouse: 3,
                key_release: true,
                colors: Some(screen_colors()),
                images: Some(image_table()),
                history: Some(history_range()),
                alternate_scroll: true,
                bracketed_paste: true,
            }),
        ),
        (
            "ScreenDelta",
            Frame::ScreenDelta(ScreenDelta {
                // 后加的字段：旧样本不带（字节不变）。
                alt_screen: false,
                bookmarks: None,
                pane: s("p1"),
                seq: 4,
                size: Some(GridSize { cols: 80, rows: 24 }),
                links: vec![link_def()],
                ops: vec![
                    DeltaOp {
                        op: Some(delta_op::Op::Rows(RowsOp {
                            rows: vec![row_patch()],
                        })),
                    },
                    DeltaOp {
                        op: Some(delta_op::Op::Cursor(ScreenCursor {
                            x: 1,
                            y: 2,
                            shape: CursorShape::Underline as i32,
                            visible: false,
                            blink: true,
                            // 后加的字段：旧样本不带（字节不变）。
                            explicit: false,
                        })),
                    },
                ],
                reverse_video: true,
                mouse: 3,
                key_release: true,
                colors: Some(screen_colors()),
                images: Some(image_table()),
                history: Some(history_range()),
                alternate_scroll: true,
                bracketed_paste: true,
                changed_history: vec![1998, 1999],
                finished: vec![command_mark()],
            }),
        ),
        // S4c 计划 2：取图片的字节。
        (
            "ImageFetch",
            Frame::ImageFetch(ImageFetch {
                pane: s("p1"),
                handle: 9,
                offset: 1 << 20,
            }),
        ),
        (
            "ImageData",
            Frame::ImageData(ImageData {
                pane: s("p1"),
                handle: 9,
                format: ImageFormat::Png as i32,
                width: 640,
                height: 480,
                total: 3 << 20,
                offset: 1 << 20,
                bytes: b(b"abc"),
            }),
        ),
        // S5a 计划 1：翻看历史。
        (
            "HistoryFetch",
            Frame::HistoryFetch(HistoryFetch {
                pane: s("p1"),
                epoch: 2,
                from: 1000,
                count: 120,
                only: vec![],
            }),
        ),
        (
            "HistoryRows",
            Frame::HistoryRows(HistoryRows {
                pane: s("p1"),
                epoch: 2,
                from: 1000,
                rows: vec![RowPatch {
                    y: 0,
                    wrapped: true,
                    runs: vec![Run {
                        text: s("old"),
                        link: 3,
                        ..Default::default()
                    }],
                    trailing_spacer: false,
                    command: Some(command_mark()),
                }],
                links: vec![LinkDef {
                    id: 3,
                    uri: s("https://example.com"),
                    name: s(""),
                }],
                images: image_table().placements,
            }),
        ),
        // S5a 计划 2：选区的文本。
        (
            "TextFetch",
            Frame::TextFetch(TextFetch {
                pane: s("p1"),
                epoch: 2,
                start_row: 1000,
                start_col: 3,
                end_row: 1200,
                end_col: 80,
                block: true,
            }),
        ),
        (
            "TextData",
            Frame::TextData(TextData {
                pane: s("p1"),
                text: s("a\nb"),
                truncated: true,
            }),
        ),
        // S5a 计划 3：程序写剪贴板。
        (
            "StatePatch.UpsertPane.now_in",
            Frame::StatePatch(StatePatch {
                ops: vec![StateOp {
                    op: Some(state_op::Op::UpsertPane(PaneState {
                        now_in: s("/tmp/a b"),
                        ..pane_state()
                    })),
                }],
                ..Default::default()
            }),
        ),
        (
            "CommandFetch",
            Frame::CommandFetch(CommandFetch {
                pane: s("p1"),
                epoch: 3,
                row: 1999,
                which: CommandWhich::Last as i32,
            }),
        ),
        (
            "CommandInfo",
            Frame::CommandInfo(CommandInfo {
                pane: s("p1"),
                epoch: 3,
                mark: Some(command_mark()),
                row: 1999,
                text: s("make test"),
                output: Some(OutputRange {
                    start_row: 2000,
                    start_col: 1,
                    end_row: 2010,
                    end_col: 7,
                }),
            }),
        ),
        (
            "FindFetch",
            Frame::FindFetch(FindFetch {
                pane: s("p1"),
                id: 9,
                epoch: 3,
                text: s("错误"),
                match_case: true,
                first: 100,
                end: u64::MAX,
                regex: false,
            }),
        ),
        (
            "FindFetch.regex",
            Frame::FindFetch(FindFetch {
                regex: true,
                ..Default::default()
            }),
        ),
        (
            "FindHits.error",
            Frame::FindHits(FindHits {
                error: s("unclosed group"),
                ..Default::default()
            }),
        ),
        (
            "HistoryFetch.only",
            Frame::HistoryFetch(HistoryFetch {
                only: vec![3, 900],
                ..Default::default()
            }),
        ),
        (
            "FindHits",
            Frame::FindHits(FindHits {
                pane: s("p1"),
                id: 9,
                epoch: 3,
                from: 100,
                hits: vec![OutputRange {
                    start_row: 120,
                    start_col: 4,
                    end_row: 121,
                    end_col: 2,
                }],
                error: String::new(),
            }),
        ),
        (
            "OpenUrl",
            Frame::OpenUrl(OpenUrl {
                pane: s("p1"),
                url: s("http://localhost:5173/"),
            }),
        ),
        (
            "ClipboardWrite",
            Frame::ClipboardWrite(ClipboardWrite {
                pane: s("p1"),
                text: s("copied"),
                primary: true,
            }),
        ),
        (
            "Subscribe",
            Frame::Subscribe(Subscribe {
                pane: s("p1"),
                unsubscribe: false,
                theme: Some(ThemeColors {
                    fg: 0xD8_D8_D8,
                    bg: 0x1E_1E_1E,
                    cursor: 0xE0_A0_30,
                }),
                images: true,
            }),
        ),
        (
            "Subscribe.unsubscribe",
            Frame::Subscribe(Subscribe {
                pane: s("p1"),
                unsubscribe: true,
                theme: None,
                images: false,
            }),
        ),
        (
            "PaneActivity",
            Frame::PaneActivity(PaneActivity {
                pane: s("p1"),
                out_seq: 77,
            }),
        ),
        (
            "PaneInput.Paste",
            input(pane_input::Event::Paste(s("pasted"))),
        ),
        // S2a 计划 1：agent 状态。
        (
            "Command.Hook",
            command(command_envelope::Command::Hook(Hook {
                teams: false,
                wait: false,
                agent: s("claude"),
                event: s("Stop"),
                payload: s("{}"),
            })),
        ),
        (
            "Command.MarkSeen",
            command(command_envelope::Command::MarkSeen(MarkSeen {
                pane: s("p1"),
                unseen: true,
            })),
        ),
        // S3c：仓库与 worktree。
        (
            "Snapshot.worktrees",
            Frame::Snapshot(Snapshot {
                workspaces: vec![],
                windows: vec![],
                layouts: vec![],
                instance: s("i"),
                epoch: 1,
                panes: vec![PaneState {
                    worktree: s("r1:t1"),
                    ..pane_state()
                }],
                attention: vec![],
                feed: vec![],
                repos: vec![repo_state()],
                worktrees: vec![worktree_state()],
            }),
        ),
        (
            "StatePatch.worktrees",
            Frame::StatePatch(StatePatch {
                epoch: 5,
                ops: vec![
                    StateOp {
                        op: Some(state_op::Op::UpsertRepo(repo_state())),
                    },
                    StateOp {
                        op: Some(state_op::Op::RemoveRepo(RemoveRepo { root: s("/r") })),
                    },
                    StateOp {
                        op: Some(state_op::Op::UpsertWorktree(worktree_state())),
                    },
                    StateOp {
                        op: Some(state_op::Op::RemoveWorktree(RemoveWorktree {
                            id: s("r1:t1"),
                        })),
                    },
                ],
            }),
        ),
        (
            "Command.NewPane.worktree",
            command(command_envelope::Command::NewPane(NewPane {
                argv: vec![s("sh")],
                worktree: s("r1:t1"),
                title: s("准备"),
                ..Default::default()
            })),
        ),
        (
            "Request.Worktree.List",
            worktree_req(worktree_request::Op::List(WorktreeList { repo: s("/r") })),
        ),
        (
            "Request.Worktree.New",
            worktree_req(worktree_request::Op::New(WorktreeNew {
                repo: s("/r"),
                branch: s("feat/x"),
                base: s("main"),
                no_setup: true,
            })),
        ),
        (
            "Request.Worktree.Retry",
            worktree_req(worktree_request::Op::Retry(WorktreeRetry {
                id: s("r1:t1"),
            })),
        ),
        (
            "Request.Worktree.Remove",
            worktree_req(worktree_request::Op::Remove(WorktreeRemove {
                id: s("r1:t1"),
                force: true,
                delete_branch: true,
                force_delete_branch: true,
                discard_local: true,
                confirmed: true,
                seen_dirty: vec![s("a.txt")],
                seen_local: vec![s(".env")],
                seen_unapproved: 1,
            })),
        ),
        (
            "Request.Worktree.Set",
            worktree_req(worktree_request::Op::Set(WorktreeSet {
                id: s("r1:t1"),
                status: Some(s("in-review")),
                comment: Some(s("c")),
            })),
        ),
        (
            "Request.Worktree.Approve",
            worktree_req(worktree_request::Op::Approve(WorktreeApprove {
                repo: s("/r"),
                list: true,
                revoke: true,
                hashes: vec![s("ab")],
            })),
        ),
        (
            "Request.Worktree.RepoAdd",
            worktree_req(worktree_request::Op::RepoAdd(RepoAdd { path: s("/r") })),
        ),
        (
            "Request.Worktree.RemoveCheck",
            worktree_req(worktree_request::Op::RemoveCheck(WorktreeRemoveCheck {
                id: s("r1:t1"),
            })),
        ),
        (
            "Request.Worktree.Skip",
            worktree_req(worktree_request::Op::Skip(WorktreeSkip { id: s("r1:t1") })),
        ),
        (
            "Request.Worktree.RepoForget",
            worktree_req(worktree_request::Op::RepoForget(RepoForget {
                root: s("/r"),
            })),
        ),
        (
            "Response.Worktree",
            Frame::Response(Response {
                req_id: 1,
                resp: Some(response::Resp::Worktree(WorktreeReply {
                    message: s("m"),
                    worktree: Some(Box::new(worktree_state())),
                    worktrees: vec![worktree_state()],
                    dirty: vec![s("a.txt")],
                    commands: vec![repo_command()],
                    output: s("o"),
                    local: vec![s(".env")],
                    merged: true,
                    panes: vec![s("p1")],
                    unapproved: 1,
                    warning: s("w"),
                })),
            }),
        ),
        // S3b：审查。
        (
            "Request.Review.List",
            Frame::Request(Request {
                req_id: 1,
                req: Some(request::Req::Review(ReviewRequest {
                    pane: s("p1"),
                    dir: s("/r"),
                    op: Some(review_request::Op::List(ReviewList {})),
                })),
            }),
        ),
        (
            "Request.Review.Annotate",
            Frame::Request(Request {
                req_id: 1,
                req: Some(request::Req::Review(ReviewRequest {
                    pane: s("p1"),
                    dir: s("/r"),
                    op: Some(review_request::Op::Annotate(ReviewAnnotate {
                        path: s("a.rs"),
                        scope: Some(ReviewScope {
                            kind: Some(review_scope::Kind::Lines(LineRange { start: 2, end: 5 })),
                        }),
                        text: s("t"),
                        base: Some(DiffRequest {
                            base: Some(diff_request::Base::Turn(2)),
                            ..Default::default()
                        }),
                    })),
                })),
            }),
        ),
        (
            "Request.Review.Annotate.line",
            Frame::Request(Request {
                req_id: 1,
                req: Some(request::Req::Review(ReviewRequest {
                    pane: s("p1"),
                    dir: s("/r"),
                    op: Some(review_request::Op::Annotate(ReviewAnnotate {
                        scope: Some(ReviewScope {
                            kind: Some(review_scope::Kind::Line(3)),
                        }),
                        ..Default::default()
                    })),
                })),
            }),
        ),
        (
            "Request.Review.Annotate.file",
            Frame::Request(Request {
                req_id: 1,
                req: Some(request::Req::Review(ReviewRequest {
                    pane: s("p1"),
                    dir: s("/r"),
                    op: Some(review_request::Op::Annotate(ReviewAnnotate {
                        scope: Some(ReviewScope {
                            kind: Some(review_scope::Kind::File(true)),
                        }),
                        ..Default::default()
                    })),
                })),
            }),
        ),
        (
            "Request.Review.Edit",
            Frame::Request(Request {
                req_id: 1,
                req: Some(request::Req::Review(ReviewRequest {
                    pane: s("p1"),
                    dir: s("/r"),
                    op: Some(review_request::Op::Edit(ReviewEdit {
                        id: 3,
                        text: s("x"),
                    })),
                })),
            }),
        ),
        (
            "Request.Review.Remove",
            Frame::Request(Request {
                req_id: 1,
                req: Some(request::Req::Review(ReviewRequest {
                    pane: s("p1"),
                    dir: s("/r"),
                    op: Some(review_request::Op::Remove(ReviewRemove { id: 3 })),
                })),
            }),
        ),
        (
            "Request.Review.Resolve",
            Frame::Request(Request {
                req_id: 1,
                req: Some(request::Req::Review(ReviewRequest {
                    pane: s("p1"),
                    dir: s("/r"),
                    op: Some(review_request::Op::Resolve(ReviewResolve {
                        id: 3,
                        resolved: true,
                    })),
                })),
            }),
        ),
        (
            "Request.Review.Send",
            Frame::Request(Request {
                req_id: 1,
                req: Some(request::Req::Review(ReviewRequest {
                    pane: s("p1"),
                    dir: s("/r"),
                    op: Some(review_request::Op::Send(ReviewSend { no_submit: true })),
                })),
            }),
        ),
        (
            "Request.Review.CancelSend",
            Frame::Request(Request {
                req_id: 1,
                req: Some(request::Req::Review(ReviewRequest {
                    pane: s("p1"),
                    dir: s("/r"),
                    op: Some(review_request::Op::CancelSend(ReviewCancelSend {})),
                })),
            }),
        ),
        (
            "Request.Review.Revert",
            Frame::Request(Request {
                req_id: 1,
                req: Some(request::Req::Review(ReviewRequest {
                    pane: s("p1"),
                    dir: s("/r"),
                    op: Some(review_request::Op::Revert(ReviewRevert {
                        base: Some(DiffRequest {
                            base: Some(diff_request::Base::Uncommitted(true)),
                            ..Default::default()
                        }),
                        path: s("a.rs"),
                        hunk: Some(HunkRef {
                            old_start: 1,
                            old_lines: 2,
                            new_start: 3,
                            new_lines: 4,
                        }),
                        check_only: true,
                        hunk_index: 2,
                    })),
                })),
            }),
        ),
        (
            "Request.Review.Undo",
            Frame::Request(Request {
                req_id: 1,
                req: Some(request::Req::Review(ReviewRequest {
                    pane: s("p1"),
                    dir: s("/r"),
                    op: Some(review_request::Op::Undo(ReviewUndo {})),
                })),
            }),
        ),
        (
            "Response.Review",
            Frame::Response(Response {
                req_id: 1,
                resp: Some(response::Resp::Review(ReviewReply {
                    annotations: vec![ReviewAnnotation {
                        id: 1,
                        path: s("a.rs"),
                        scope: Some(ReviewScope {
                            kind: Some(review_scope::Kind::Line(4)),
                        }),
                        text: s("t"),
                        snippet: s("c"),
                        base_label: s("b"),
                        state: AnnotationState::Sent as i32,
                        sent_ms: 9,
                        created_ms: 8,
                        pane: s("p1"),
                    }],
                    reverts: vec![ReviewRevertRecord {
                        id: 2,
                        path: s("b.rs"),
                        hunk: Some(HunkRef {
                            old_start: 1,
                            old_lines: 2,
                            new_start: 3,
                            new_lines: 4,
                        }),
                        at_ms: 5,
                        reported: true,
                        undone: true,
                    }],
                    pending_send: true,
                    message: s("m"),
                    root: s("/r"),
                    default_branch: s("main"),
                })),
            }),
        ),
        (
            "StatePatch.review_changed",
            Frame::StatePatch(StatePatch {
                epoch: 4,
                ops: vec![StateOp {
                    op: Some(state_op::Op::ReviewChanged(ReviewChanged { root: s("/r") })),
                }],
            }),
        ),
        // S3a：回合与 diff。
        (
            "Request.Diff",
            Frame::Request(Request {
                req_id: 1,
                req: Some(request::Req::Diff(DiffRequest {
                    pane: s("p1"),
                    dir: s("/r"),
                    base: Some(diff_request::Base::Turn(2)),
                    stat_only: true,
                })),
            }),
        ),
        (
            "Request.Diff.since",
            Frame::Request(Request {
                req_id: 1,
                req: Some(request::Req::Diff(DiffRequest {
                    base: Some(diff_request::Base::SinceTurn(2)),
                    ..Default::default()
                })),
            }),
        ),
        (
            "Request.Diff.latest",
            Frame::Request(Request {
                req_id: 1,
                req: Some(request::Req::Diff(DiffRequest {
                    base: Some(diff_request::Base::LatestTurn(true)),
                    ..Default::default()
                })),
            }),
        ),
        (
            "Request.Diff.uncommitted",
            Frame::Request(Request {
                req_id: 1,
                req: Some(request::Req::Diff(DiffRequest {
                    base: Some(diff_request::Base::Uncommitted(true)),
                    ..Default::default()
                })),
            }),
        ),
        (
            "Request.Diff.reference",
            Frame::Request(Request {
                req_id: 1,
                req: Some(request::Req::Diff(DiffRequest {
                    base: Some(diff_request::Base::Reference(s("main"))),
                    ..Default::default()
                })),
            }),
        ),
        (
            "Request.Turns",
            Frame::Request(Request {
                req_id: 1,
                req: Some(request::Req::Turns(TurnsRequest {
                    pane: s("p1"),
                    dir: s("/r"),
                })),
            }),
        ),
        (
            "Response.Diff",
            Frame::Response(Response {
                req_id: 1,
                resp: Some(response::Resp::Diff(DiffReply {
                    base_label: s("b"),
                    head_label: s("h"),
                    files: vec![DiffFile {
                        path: s("n"),
                        old_path: s("o"),
                        status: DiffFileStatus::Renamed as i32,
                        insertions: 2,
                        deletions: 1,
                        binary: true,
                    }],
                    patch: s("p"),
                    truncated: true,
                    uncaptured: vec![UncapturedFile {
                        path: s(".env"),
                        reason: s("secret"),
                        size: 9,
                    }],
                    low_precision: true,
                    overlaps: true,
                    stale: true,
                    interrupted: true,
                    turn: 4,
                    // 按轮标注新增；v1 样本为空。
                    head: String::new(),
                })),
            }),
        ),
        (
            "Response.Diff.head",
            Frame::Response(Response {
                req_id: 1,
                resp: Some(response::Resp::Diff(DiffReply {
                    turn: 2,
                    head: s("c0ffee"),
                    ..Default::default()
                })),
            }),
        ),
        (
            "Response.Turns",
            Frame::Response(Response {
                req_id: 1,
                resp: Some(response::Resp::Turns(TurnsReply {
                    turns: vec![TurnInfo {
                        n: 1,
                        agent: s("claude"),
                        root: s("/r"),
                        started_ms: 1,
                        ended_ms: 2,
                        open: true,
                        low_precision: true,
                        interrupted: true,
                        overlaps: true,
                        files_changed: 3,
                    }],
                })),
            }),
        ),
        // S2b 计划 3：系统通知。
        (
            "StatePatch.notify",
            Frame::StatePatch(StatePatch {
                epoch: 3,
                ops: vec![StateOp {
                    op: Some(state_op::Op::Notify(NotifyEvent {
                        item_id: 1,
                        pane: s("p1"),
                        title: s("t"),
                        body: s("b"),
                        background_only: true,
                        unix_ms: 5,
                    })),
                }],
            }),
        ),
        // S2b 计划 2：Feed。
        (
            "Command.AnswerFeed",
            command(command_envelope::Command::AnswerFeed(AnswerFeed {
                id: 7,
                decision: FeedDecision::AllowAlways as i32,
                answers: vec![FeedAnswer {
                    question: s("q"),
                    labels: vec![s("a")],
                }],
                message: s("m"),
            })),
        ),
        (
            "Command.SetFocus",
            command(command_envelope::Command::SetFocus(SetFocus {
                pane: s("p1"),
            })),
        ),
        (
            "Command.Hook.wait",
            command(command_envelope::Command::Hook(Hook {
                teams: false,
                agent: s("claude"),
                event: s("PermissionRequest"),
                payload: s("{}"),
                wait: true,
            })),
        ),
        (
            "Snapshot.feed",
            Frame::Snapshot(Snapshot {
                workspaces: vec![],
                windows: vec![],
                layouts: vec![],
                repos: Vec::new(),
                worktrees: Vec::new(),
                instance: s("i"),
                epoch: 1,
                panes: vec![],
                attention: vec![],
                feed: vec![feed_request()],
            }),
        ),
        (
            "StatePatch.feed",
            Frame::StatePatch(StatePatch {
                epoch: 2,
                ops: vec![
                    StateOp {
                        op: Some(state_op::Op::UpsertFeed(feed_request())),
                    },
                    StateOp {
                        op: Some(state_op::Op::RemoveFeed(RemoveFeed { id: 1 })),
                    },
                ],
            }),
        ),
        // S2b 计划 1：收件箱。
        (
            "Command.MarkRead",
            command(command_envelope::Command::MarkRead(MarkRead {
                ids: vec![3, 4],
                unread: true,
            })),
        ),
        (
            "Command.Notify",
            command(command_envelope::Command::Notify(Notify {
                pane: s("p1"),
                title: s("t"),
                body: s("b"),
            })),
        ),
        (
            "Command.ToggleBookmark",
            command(command_envelope::Command::ToggleBookmark(ToggleBookmark {
                pane: s("p1"),
                epoch: 3,
                row: 120,
            })),
        ),
        (
            "ScreenSnapshot.bookmarks",
            Frame::ScreenSnapshot(ScreenSnapshot {
                bookmarks: vec![7, 120],
                ..Default::default()
            }),
        ),
        (
            "ScreenDelta.bookmarks",
            Frame::ScreenDelta(ScreenDelta {
                bookmarks: Some(BookmarkTable { rows: vec![7] }),
                ..Default::default()
            }),
        ),
        (
            "Command.NotifyTest",
            command(command_envelope::Command::NotifyTest(NotifyTest {
                pane: s("p1"),
            })),
        ),
        (
            "Snapshot.attention",
            Frame::Snapshot(Snapshot {
                workspaces: vec![],
                windows: vec![],
                layouts: vec![],
                repos: Vec::new(),
                worktrees: Vec::new(),
                feed: Vec::new(),
                instance: s("i"),
                epoch: 1,
                panes: vec![],
                attention: vec![attention_item()],
            }),
        ),
        (
            "StatePatch.attention",
            Frame::StatePatch(StatePatch {
                epoch: 2,
                ops: vec![
                    StateOp {
                        op: Some(state_op::Op::UpsertAttention(attention_item())),
                    },
                    StateOp {
                        op: Some(state_op::Op::RemoveAttention(RemoveAttention { id: 1 })),
                    },
                ],
            }),
        ),
        (
            "CommandReply.Ack.output",
            Frame::CommandReply(CommandReply {
                reply: Some(command_reply::Reply::Ack(Ack {
                    undo_secs: 0,
                    cmd_id: 3,
                    epoch: 4,
                    pane: s("p1"),
                    output: s("context"),
                })),
            }),
        ),
        (
            "Snapshot.status",
            Frame::Snapshot(Snapshot {
                workspaces: vec![],
                windows: vec![],
                layouts: vec![],
                repos: Vec::new(),
                worktrees: Vec::new(),
                feed: Vec::new(),
                attention: Vec::new(),
                instance: s("inst"),
                epoch: 6,
                panes: vec![PaneState {
                    status: Some(PaneStatus {
                        state: AgentState::Blocked as i32,
                        kind: AgentBlockedKind::Permission as i32,
                        msg: s("Bash: rm"),
                        app: s("claude-code"),
                        source: StatusSource::Hook as i32,
                        turn: 3,
                        seen_turn: 2,
                        updated_unix_ms: 1_796_000_000_000,
                        progress: 40,
                    }),
                    ..pane_state()
                }],
            }),
        ),
        (
            "Snapshot.out_seq",
            Frame::Snapshot(Snapshot {
                workspaces: vec![],
                windows: vec![],
                layouts: vec![],
                repos: Vec::new(),
                worktrees: Vec::new(),
                feed: Vec::new(),
                attention: Vec::new(),
                instance: s("inst"),
                epoch: 5,
                panes: vec![PaneState {
                    out_seq: 9,
                    ..pane_state()
                }],
            }),
        ),
        (
            "Snapshot.workspaces",
            Frame::Snapshot(Snapshot {
                workspaces: vec![sample_workspace()],
                windows: vec![WindowView {
                    workspace: s("wt:w1"),
                    tab: s("t1"),
                }],
                instance: s("inst"),
                epoch: 6,
                ..Default::default()
            }),
        ),
        (
            "StatePatch.workspaces",
            Frame::StatePatch(StatePatch {
                epoch: 7,
                ops: vec![
                    StateOp {
                        op: Some(state_op::Op::UpsertWorkspace(sample_workspace())),
                    },
                    StateOp {
                        op: Some(state_op::Op::RemoveWorkspace(RemoveWorkspace {
                            id: s("dir:1"),
                        })),
                    },
                    StateOp {
                        op: Some(state_op::Op::Windows(SaveWindows {
                            windows: vec![WindowView {
                                workspace: s("wt:w1"),
                                tab: s("t2"),
                            }],
                        })),
                    },
                ],
            }),
        ),
        (
            "Command.TabNew",
            command(command_envelope::Command::TabNew(TabNew {
                workspace: s("wt:w1"),
                tab: Some(Tab {
                    kind: Some(tab::Kind::Review(ReviewTab { pane: s("p1") })),
                    ..Default::default()
                }),
                after: s("t1"),
                from_pane: s("p1"),
            })),
        ),
        (
            "Command.TabClose",
            command(command_envelope::Command::TabClose(TabClose {
                tab: s("t2"),
                from_pane: String::new(),
            })),
        ),
        (
            "Command.TabSelect",
            command(command_envelope::Command::TabSelect(TabSelect {
                workspace: s("wt:w1"),
                tab: s("t1"),
                from_pane: String::new(),
            })),
        ),
        (
            "Command.TabMove",
            command(command_envelope::Command::TabMove(TabMove {
                tab: s("t1"),
                index: 2,
                from_pane: String::new(),
            })),
        ),
        (
            "Command.TabSetLayout",
            command(command_envelope::Command::TabSetLayout(TabSetLayout {
                tab: s("t1"),
                layout: Some(sample_layout()),
            })),
        ),
        (
            "Command.TabRename",
            command(command_envelope::Command::TabRename(TabRename {
                tab: s("t1"),
                title: s("dev"),
                from_pane: String::new(),
            })),
        ),
        (
            "Command.SaveWindows",
            command(command_envelope::Command::SaveWindows(SaveWindows {
                windows: vec![WindowView {
                    workspace: s("wt:w1"),
                    tab: s("t1"),
                }],
            })),
        ),
        (
            "ScreenDelta.cursor.explicit",
            Frame::ScreenDelta(ScreenDelta {
                pane: s("p1"),
                seq: 5,
                ops: vec![DeltaOp {
                    op: Some(delta_op::Op::Cursor(ScreenCursor {
                        shape: CursorShape::Block as i32,
                        blink: true,
                        explicit: true,
                        ..Default::default()
                    })),
                }],
                ..Default::default()
            }),
        ),
        (
            "Request.Capture.keep_blank",
            Frame::Request(Request {
                req_id: 3,
                req: Some(request::Req::Capture(Capture {
                    pane: s("p1"),
                    lines: 10,
                    keep_blank: true,
                })),
            }),
        ),
        (
            "Command.NewPane.tab",
            command(command_envelope::Command::NewPane(NewPane {
                argv: vec![s("zsh")],
                tab: s("t1"),
                ..Default::default()
            })),
        ),
    ]
}

fn sample_workspace() -> Workspace {
    Workspace {
        id: s("wt:w1"),
        worktree: s("w1"),
        path: s("/r/w1"),
        // 新字段：缺省值不上线，旧样本的字节不变。
        level: 0,
        tabs: vec![
            Tab {
                id: s("t1"),
                title: String::new(),
                kind: Some(tab::Kind::Terminal(sample_layout())),
            },
            Tab {
                id: s("t2"),
                title: s("a.rs"),
                kind: Some(tab::Kind::File(FileTab {
                    path: s("/r/w1/a.rs"),
                    line: 3,
                })),
            },
        ],
        active: s("t1"),
    }
}

fn image_table() -> ImageTable {
    ImageTable {
        placements: vec![ImagePlacement {
            handle: 9,
            col: 3,
            row: -2,
            x: 0.5,
            y: 0.25,
            width: 10.0,
            height: 4.5,
            source_x: 1,
            source_y: 2,
            source_width: 100,
            source_height: 90,
            z: -1,
        }],
    }
}

fn screen_colors() -> ScreenColors {
    ScreenColors {
        fg: Some(0x11_22_33),
        bg: Some(0x44_55_66),
        cursor: Some(0x77_88_99),
        palette: vec![PaletteColor {
            index: 200,
            rgb: 0xAA_BB_CC,
        }],
        cleared: vec![7, 256],
    }
}

fn link_def() -> LinkDef {
    LinkDef {
        id: 7,
        uri: s("https://example.com/"),
        name: s("doc"),
    }
}

fn row_patch() -> RowPatch {
    RowPatch {
        y: 1,
        wrapped: true,
        runs: vec![
            Run {
                x: 0,
                text: s("ab"),
                style_id: 0,
                style: Some(ScreenStyle {
                    fg: Some(ScreenColor {
                        v: Some(screen_color::V::Indexed(1)),
                    }),
                    bg: Some(ScreenColor {
                        v: Some(screen_color::V::Rgb(0x10_20_30)),
                    }),
                    bold: true,
                    inverse: true,
                    // S4a 新增的属性。
                    faint: true,
                    italic: true,
                    blink: true,
                    hidden: true,
                    strike: true,
                    overline: true,
                    underline: 3,
                    underline_color: Some(ScreenColor {
                        v: Some(screen_color::V::Indexed(9)),
                    }),
                }),
                link: 7,
                clusters: vec![],
            },
            Run {
                x: 2,
                text: s("中"),
                style_id: 2,
                style: None,
                link: 0,
                clusters: vec![Cluster { bytes: 3, cells: 2 }],
            },
        ],
        trailing_spacer: true,
        command: Some(command_mark()),
    }
}

/// 当前协议的全部样本。
pub fn all() -> Vec<(&'static str, Frame)> {
    let mut samples = v1();
    samples.extend(after_v1());
    let mut seen = [false; VARIANTS];
    for (_, f) in &samples {
        seen[variant(f)] = true;
    }
    assert!(
        seen.iter().all(|&x| x),
        "every Frame variant needs a sample"
    );
    samples
}

/// 冻结的 S1 样本：黄金字节文件由它生成，以后的版本必须能解码成同样的值。
pub fn golden_v1() -> Vec<(&'static str, Frame)> {
    v1()
}

fn sample_layout() -> WindowLayout {
    let leaf = |pane: &str, size| LayoutNode {
        pane: pane.into(),
        size,
        ..Default::default()
    };
    WindowLayout {
        root: Some(LayoutNode {
            vertical: true,
            children: vec![leaf("p1", 300), leaf("p2", 200)],
            ..Default::default()
        }),
        focused: "p2".into(),
    }
}
