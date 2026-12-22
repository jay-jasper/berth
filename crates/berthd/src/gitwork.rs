//! git 工作线程（S3a 规格 5.6）：拥有回合引擎，所有 git 操作在这一个线程上排队执行（天然串行），
//! 结果作为消息回到 daemon 的状态线程。

use berth_i18n::tr;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};

use term_proto::msg::{Reason, Rejected, TurnsReply, response};
use tokio::sync::mpsc::UnboundedSender;

use crate::daemon::ToDaemon;
use crate::turns::{Base, Engine, ReviewOp, TurnsError};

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
        /// `dir` 是用户明确给的（`--dir`）：回合也在那里找，不用 pane 记住的工作区。
        explicit_dir: bool,
    },
    Turns {
        conn: u64,
        req_id: u64,
        pane: String,
        dir: PathBuf,
        explicit_dir: bool,
    },
    Forget {
        pane: String,
    },
    Maintain {
        alive: Vec<String>,
        now_ms: u64,
    },
    /// 在 git 线程上跑一段代码（S3c：worktree 的多步流程），它返回的续体回到状态线程执行。
    Call(Box<dyn FnOnce(&mut Engine) -> crate::daemon::Cont + Send>),
    /// 审查操作（S3b）。`conn` 为 None：没有人在等回复（排队的发送到期投递）。
    Review {
        conn: Option<u64>,
        req_id: u64,
        pane: Option<String>,
        dir: PathBuf,
        explicit_dir: bool,
        op: ReviewOp,
        agent_working: bool,
        intent: ReviewIntent,
    },
}

/// 审查操作的结果拿去做什么。
#[derive(Clone, Debug)]
pub(crate) enum ReviewIntent {
    /// 回复请求方（`message` 覆盖回复里的文字）。
    Reply { message: Option<String> },
    /// 组装好的一批要投递给这个 pane。
    Deliver { pane: String, no_submit: bool },
}

/// 一个任务完成（或崩了）之后要通知谁。
pub(crate) enum ReplyTo {
    /// 等这次快照的 hook。
    Hook(u64),
    Request {
        conn: u64,
        req_id: u64,
    },
    Nobody,
}

impl GitJob {
    pub(crate) fn reply_to(&self) -> ReplyTo {
        match self {
            GitJob::Begin { token: Some(t), .. } | GitJob::End { token: Some(t), .. } => {
                ReplyTo::Hook(*t)
            }
            GitJob::Diff { conn, req_id, .. } | GitJob::Turns { conn, req_id, .. } => {
                ReplyTo::Request {
                    conn: *conn,
                    req_id: *req_id,
                }
            }
            GitJob::Review {
                conn: Some(conn),
                req_id,
                ..
            } => ReplyTo::Request {
                conn: *conn,
                req_id: *req_id,
            },
            _ => ReplyTo::Nobody,
        }
    }
}

/// 任务没能给出答复时（崩了、线程没了）替它答：hook 放行，请求回一个错误。
pub(crate) fn answer_failure(reply: &ReplyTo, tx: &UnboundedSender<ToDaemon>, why: &str) {
    match reply {
        ReplyTo::Hook(token) => {
            let _ = tx.send(ToDaemon::GitDone { token: *token });
        }
        ReplyTo::Request { conn, req_id } => {
            let _ = tx.send(ToDaemon::GitReply {
                conn: *conn,
                req_id: *req_id,
                resp: response::Resp::Error(Rejected {
                    cmd_id: *req_id,
                    reason: Reason::Internal as i32,
                    message: why.to_string(),
                    epoch: 0,
                }),
            });
        }
        ReplyTo::Nobody => {}
    }
}

/// 跑一个任务；它崩了就替它答复，线程继续（审查 I3）。
fn guarded(reply: &ReplyTo, tx: &UnboundedSender<ToDaemon>, f: impl FnOnce()) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).is_err() {
        log::error!("git job panicked");
        answer_failure(reply, tx, tr!("git 任务出错了"));
    }
}

fn rejected(req_id: u64, e: &TurnsError) -> response::Resp {
    let reason = match e {
        TurnsError::Unavailable(_) => Reason::Unsupported,
        TurnsError::NotARepo | TurnsError::NoSuchTurn | TurnsError::NotFound(_) => Reason::NotFound,
        TurnsError::Conflict(_) => Reason::Busy,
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
                let reply = job.reply_to();
                guarded(&reply, &tx, || run(&mut engine, job, &tx));
            }
        })
        .expect("spawn git thread");
    jobs
}

fn run(engine: &mut Engine, job: GitJob, tx: &UnboundedSender<ToDaemon>) {
    match job {
        GitJob::Call(f) => {
            let cont = f(engine);
            let _ = tx.send(ToDaemon::Continue(cont));
        }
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
            explicit_dir,
        } => {
            let result = if explicit_dir {
                engine.diff_in(pane.as_deref(), &dir, &base, stat_only)
            } else {
                engine.diff(pane.as_deref(), &dir, &base, stat_only)
            };
            let resp = match result {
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
            explicit_dir,
        } => {
            let result = if explicit_dir {
                engine.turns_in(&pane, &dir)
            } else {
                engine.turns(&pane, &dir)
            };
            let resp = match result {
                Ok(turns) => response::Resp::Turns(TurnsReply { turns }),
                Err(e) => rejected(req_id, &e),
            };
            let _ = tx.send(ToDaemon::GitReply { conn, req_id, resp });
        }
        GitJob::Forget { pane } => engine.forget_pane(&pane),
        GitJob::Review {
            conn,
            req_id,
            pane,
            dir,
            explicit_dir,
            op,
            agent_working,
            intent,
        } => {
            let result = engine
                .review(
                    pane.as_deref(),
                    &dir,
                    explicit_dir,
                    op,
                    agent_working,
                    crate::daemon::now_unix_ms(),
                )
                .map_err(|e| match rejected(req_id, &e) {
                    response::Resp::Error(r) => r,
                    _ => unreachable!("rejected() always builds an error"),
                });
            let _ = tx.send(ToDaemon::ReviewDone {
                conn,
                req_id,
                pane,
                dir,
                explicit_dir,
                result,
                intent,
            });
        }
        GitJob::Maintain { alive, now_ms } => engine.maintain(&alive, now_ms),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc::unbounded_channel;

    #[test]
    fn a_panicking_job_still_answers() {
        // 审查 I3：任务崩了也要给等着的人一个答复，线程继续干活。
        let (tx, mut rx) = unbounded_channel();
        guarded(&ReplyTo::Request { conn: 7, req_id: 9 }, &tx, || {
            panic!("boom")
        });
        match rx.try_recv().unwrap() {
            ToDaemon::GitReply { conn, req_id, resp } => {
                assert_eq!((conn, req_id), (7, 9));
                assert!(
                    matches!(resp, response::Resp::Error(r) if r.reason == Reason::Internal as i32)
                );
            }
            _ => panic!("expected a reply"),
        }
        guarded(&ReplyTo::Hook(3), &tx, || panic!("boom"));
        assert!(matches!(
            rx.try_recv().unwrap(),
            ToDaemon::GitDone { token: 3 }
        ));
        guarded(&ReplyTo::Nobody, &tx, || panic!("boom"));
        assert!(rx.try_recv().is_err());
        // 正常的任务不多发东西
        guarded(&ReplyTo::Hook(4), &tx, || {});
        assert!(rx.try_recv().is_err());
    }
}
