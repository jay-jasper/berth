//! 窗口与 daemon 的连接（S1b 计划 3）：连接线程读帧、翻译成界面事件，经调用方给的投递函数
//! 交给 UI 线程；写帧在 UI 线程直接写。

use berth_client::client::{Client, ClientWriter};
use berth_client::launch::ensure_daemon;
use berth_client::paths::Paths;
use berth_ui_model::model::{Event, ScreenFrameIn};
use term_proto::frame_msg::Frame;
use term_proto::msg::{ClientKind, ImageData, Snapshot, command_reply};

/// daemon 发来的一帧对界面模型意味着什么；与模型无关的帧是 None。
pub fn frame_to_event(f: Frame) -> Option<Event> {
    match f {
        Frame::StatePatch(p) => Some(Event::Patch(p)),
        Frame::ScreenSnapshot(s) => Some(Event::Screen(ScreenFrameIn::Snapshot(s))),
        Frame::ScreenDelta(d) => Some(Event::Screen(ScreenFrameIn::Delta(d))),
        Frame::PaneActivity(a) => Some(Event::Activity(a)),
        Frame::HistoryRows(h) => Some(Event::History(h)),
        Frame::TextData(t) => Some(Event::SelectionText(t)),
        Frame::CommandInfo(c) => Some(Event::CommandFound(c)),
        Frame::FindHits(h) => Some(Event::Found(h)),
        Frame::ClipboardWrite(c) => Some(Event::ProgramClipboard(c)),
        Frame::OpenUrl(o) => Some(Event::OpenUrl(o)),
        Frame::CommandReply(r) => match r.reply {
            Some(command_reply::Reply::Ack(a)) => Some(Event::CommandAck {
                cmd_id: a.cmd_id,
                pane: a.pane,
                undo_secs: a.undo_secs,
            }),
            Some(command_reply::Reply::Rejected(r)) => {
                log::warn!("command {} rejected: {}", r.cmd_id, r.message);
                Some(Event::CommandRejected {
                    cmd_id: r.cmd_id,
                    message: r.message,
                })
            }
            None => None,
        },
        _ => None,
    }
}

/// 连接线程投递给 UI 线程的消息。
pub enum ConnMsg {
    Connected {
        snapshot: Snapshot,
        writer: ClientWriter,
        /// daemon 握手时说的要告诉用户的事（远端没开 linger）。
        warnings: Vec<String>,
    },
    Event(Event),
    /// 一块图片的字节。
    Image(ImageData),
    /// 连接断了（只投递一次）。
    Lost,
    /// 没连上。`retry`：等一会儿再试有用（认证失败、版本不对、远端没装 Berth 这类不重试）。
    Failed {
        text: String,
        retry: bool,
    },
}

/// 在新线程里连接（`autostart` 时先确保 daemon 在运行）。每条消息都带发起时的 `generation`：
/// UI 线程丢弃代次不是当前值的消息，旧连接排队里剩下的帧落不到新连接上。
pub fn spawn_connect(
    generation: u64,
    paths: Paths,
    base: Option<Snapshot>,
    autostart: bool,
    deliver: impl Fn(u64, ConnMsg) + Send + 'static,
) {
    std::thread::spawn(move || {
        if autostart && let Err(e) = ensure_daemon(&paths) {
            deliver(
                generation,
                ConnMsg::Failed {
                    text: e,
                    retry: true,
                },
            );
            return;
        }
        let client = match base {
            Some(b) => Client::connect_resume(&paths, ClientKind::App, b),
            None => Client::connect(&paths, ClientKind::App),
        };
        run(generation, client, deliver);
    });
}

/// 经传输命令连远端（S6e）：`argv` 是 `ssh … berth daemon proxy --stdio` 或配置里的自定义命令。
pub fn spawn_connect_command(
    generation: u64,
    argv: Vec<String>,
    base: Option<Snapshot>,
    deliver: impl Fn(u64, ConnMsg) + Send + 'static,
) {
    std::thread::spawn(move || {
        let Some((program, args)) = argv.split_first() else {
            deliver(
                generation,
                ConnMsg::Failed {
                    text: "远端的传输命令是空的".into(),
                    retry: false,
                },
            );
            return;
        };
        let mut cmd = std::process::Command::new(program);
        cmd.args(args);
        let client = Client::connect_command(cmd, ClientKind::App, base, HANDSHAKE);
        run(generation, client, deliver);
    });
}

/// 远端握手最多等多久（ssh 自己连 10 秒，再加远端拉起 daemon 的时间）。
const HANDSHAKE: std::time::Duration = std::time::Duration::from_secs(20);

/// 连上了就一直收帧，断了投递 `Lost`。
fn run(
    generation: u64,
    client: Result<Client, berth_client::client::ClientError>,
    deliver: impl Fn(u64, ConnMsg),
) {
    use berth_client::client::ClientError;
    let client = match client {
        Ok(c) => c,
        Err(e) => {
            // 传输命令自己说了为什么（认证失败、找不到 berth）、版本不对：再试也一样。
            let retry = !matches!(e, ClientError::Transport(_) | ClientError::Refused(_));
            deliver(
                generation,
                ConnMsg::Failed {
                    text: e.to_string(),
                    retry,
                },
            );
            return;
        }
    };
    let warnings = client.warnings().to_vec();
    let (snapshot, writer, frames) = client.split();
    deliver(
        generation,
        ConnMsg::Connected {
            snapshot,
            writer,
            warnings,
        },
    );
    {
        for item in frames {
            match item {
                Ok(Frame::ImageData(d)) => deliver(generation, ConnMsg::Image(d)),
                Ok(f) => {
                    if let Some(ev) = frame_to_event(f) {
                        deliver(generation, ConnMsg::Event(ev));
                    }
                }
                Err(_) => break,
            }
        }
        deliver(generation, ConnMsg::Lost);
    }
}

/// UI 线程上的写端。写失败一次之后就不再写（调用方把第一次失败当作断开）。
pub struct Link {
    writer: Option<ClientWriter>,
}

impl Link {
    pub fn new(writer: ClientWriter) -> Link {
        Link {
            writer: Some(writer),
        }
    }

    /// 写一帧；连接已经坏了时返回 false。
    pub fn send(&mut self, f: &Frame) -> bool {
        let Some(w) = self.writer.as_ref() else {
            return false;
        };
        if w.send(f).is_ok() {
            return true;
        }
        self.writer = None;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use berth_ui_model::model::{Event, ScreenFrameIn};
    use term_proto::frame_msg::Frame;
    use term_proto::msg::{
        Ack, CommandReply, PaneActivity, Pong, ScreenDelta, StatePatch, command_reply,
    };

    #[test]
    fn frames_map_to_model_events() {
        assert!(matches!(
            frame_to_event(Frame::StatePatch(StatePatch::default())),
            Some(Event::Patch(_))
        ));
        assert!(matches!(
            frame_to_event(Frame::ScreenDelta(ScreenDelta::default())),
            Some(Event::Screen(ScreenFrameIn::Delta(_)))
        ));
        assert!(matches!(
            frame_to_event(Frame::PaneActivity(PaneActivity::default())),
            Some(Event::Activity(_))
        ));
        let ack = Frame::CommandReply(CommandReply {
            reply: Some(command_reply::Reply::Ack(Ack {
                undo_secs: 7,
                cmd_id: 4,
                epoch: 1,
                pane: "p".into(),
                output: String::new(),
            })),
        });
        assert_eq!(
            frame_to_event(ack),
            Some(Event::CommandAck {
                undo_secs: 7,
                cmd_id: 4,
                pane: "p".into()
            })
        );
        assert_eq!(frame_to_event(Frame::Pong(Pong { nonce: 1 })), None);
    }
}
