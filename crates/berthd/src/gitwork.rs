//! git 工作线程（S3a 规格 5.6）：拥有回合引擎，所有 git 操作在这一个线程上排队执行（天然串行），
//! 结果作为消息回到 daemon 的状态线程。

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};

use term_proto::msg::{Reason, Rejected, TurnsReply, response};
use tokio::sync::mpsc::UnboundedSender;

use crate::daemon::ToDaemon;
use crate::turns::{Base, Engine, TurnsError};

pub(crate) enum GitJob {
    /// 一轮开始。`token`：有 hook 在等这次快照的话，完成后通知。
    Begin {
        pane: String,
        agent: String,
        dir: PathBuf,
        now_ms: u64,
        token: Option<u64>,
    },
    End {
        pane: String,
        dir: PathBuf,
        now_ms: u64,
        token: Option<u64>,
    },
    /// 只有完成信号的 agent 完成了一轮。
    Complete {
        pane: String,
        agent: String,
        dir: PathBuf,
        now_ms: u64,
    },
    /// 这个 pane 开着的回合的基准没赶上 hook 回复。
    MarkLate {
        pane: String,
    },
    Diff {
        conn: u64,
        req_id: u64,
        pane: Option<String>,
        dir: PathBuf,
        base: Base,
        stat_only: bool,
    },
    Turns {
        conn: u64,
        req_id: u64,
        pane: String,
        dir: PathBuf,
    },
    Forget {
        pane: String,
    },
    Maintain {
        alive: Vec<String>,
        now_ms: u64,
    },
}

fn rejected(req_id: u64, e: &TurnsError) -> response::Resp {
    let reason = match e {
        TurnsError::Unavailable(_) => Reason::Unsupported,
        TurnsError::NotARepo | TurnsError::NoSuchTurn => Reason::NotFound,
        TurnsError::NeedPane => Reason::Invalid,
        TurnsError::Git(_) => Reason::Internal,
    };
    response::Resp::Error(Rejected {
        cmd_id: req_id,
        reason: reason as i32,
        message: e.to_string(),
        epoch: 0,
    })
}

/// 起工作线程；返回投递任务的一端。
pub(crate) fn spawn(data_dir: PathBuf, tx: UnboundedSender<ToDaemon>) -> Sender<GitJob> {
    let (jobs, rx): (Sender<GitJob>, Receiver<GitJob>) = channel();
    std::thread::Builder::new()
        .name("berthd-git".into())
        .spawn(move || {
            // 在这个线程上找 git（可能要起一个进程）。
            let mut engine = Engine::new(data_dir);
            for job in rx {
                run(&mut engine, job, &tx);
            }
        })
        .expect("spawn git thread");
    jobs
}

fn run(engine: &mut Engine, job: GitJob, tx: &UnboundedSender<ToDaemon>) {
    match job {
        GitJob::Begin {
            pane,
            agent,
            dir,
            now_ms,
            token,
        } => {
            if let Err(e) = engine.begin(&pane, &agent, &dir, now_ms) {
                log::debug!("turn begin {pane}: {e}");
            }
            if let Some(token) = token {
                let _ = tx.send(ToDaemon::GitDone { token });
            }
        }
        GitJob::End {
            pane,
            dir,
            now_ms,
            token,
        } => {
            if let Err(e) = engine.end(&pane, &dir, now_ms, false) {
                log::debug!("turn end {pane}: {e}");
            }
            if let Some(token) = token {
                let _ = tx.send(ToDaemon::GitDone { token });
            }
        }
        GitJob::Complete {
            pane,
            agent,
            dir,
            now_ms,
        } => {
            if let Err(e) = engine.complete(&pane, &agent, &dir, now_ms) {
                log::debug!("turn complete {pane}: {e}");
            }
        }
        GitJob::MarkLate { pane } => engine.mark_late(&pane),
        GitJob::Diff {
            conn,
            req_id,
            pane,
            dir,
            base,
            stat_only,
        } => {
            let resp = match engine.diff(pane.as_deref(), &dir, &base, stat_only) {
                Ok(reply) => response::Resp::Diff(reply),
                Err(e) => rejected(req_id, &e),
            };
            let _ = tx.send(ToDaemon::GitReply { conn, req_id, resp });
        }
        GitJob::Turns {
            conn,
            req_id,
            pane,
            dir,
        } => {
            let resp = match engine.turns(&pane, &dir) {
                Ok(turns) => response::Resp::Turns(TurnsReply { turns }),
                Err(e) => rejected(req_id, &e),
            };
            let _ = tx.send(ToDaemon::GitReply { conn, req_id, resp });
        }
        GitJob::Forget { pane } => engine.forget_pane(&pane),
        GitJob::Maintain { alive, now_ms } => engine.maintain(&alive, now_ms),
    }
}
