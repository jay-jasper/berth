//! daemon 收到的请求（`Request`）：按种类分派（从 daemon.rs 搬来，只搬代码）。

use crate::daemon::*;
use berth_i18n::tr;
use std::path::PathBuf;
use term_proto::frame_msg::Frame;
use term_proto::msg::*;

impl Daemon {
    pub(crate) fn on_request(&mut self, conn: u64, req: Request) {
        let resp = match req.req {
            Some(request::Req::Capture(c)) => match self.find(&c.pane) {
                Ok(id) => response::Resp::CaptureText(
                    self.panes
                        .get(&id)
                        .and_then(|rt| rt.term.as_ref())
                        .map(|t| t.capture_with(c.lines, c.keep_blank))
                        .unwrap_or_default(),
                ),
                Err((reason, message)) => response::Resp::Error(Rejected {
                    cmd_id: req.req_id,
                    reason: reason as i32,
                    message,
                    epoch: self.state.epoch(),
                }),
            },
            Some(request::Req::Diff(d)) => {
                use crate::turns::Base;
                use diff_request::Base as B;
                let base = match d.base {
                    Some(B::Turn(n)) => Base::Turn(n),
                    Some(B::SinceTurn(n)) => Base::SinceTurn(n),
                    Some(B::Uncommitted(_)) => Base::Uncommitted,
                    Some(B::Reference(r)) => Base::Ref(r),
                    Some(B::LatestTurn(_)) | None => Base::LatestTurn,
                };
                match self.git_target(&d.pane, &d.dir) {
                    Ok((pane, dir)) => {
                        self.git_job(crate::gitwork::GitJob::Diff {
                            conn,
                            req_id: req.req_id,
                            pane,
                            dir,
                            base,
                            stat_only: d.stat_only,
                            explicit_dir: !d.dir.is_empty(),
                        });
                        return;
                    }
                    Err((reason, message)) => response::Resp::Error(Rejected {
                        cmd_id: req.req_id,
                        reason: reason as i32,
                        message,
                        epoch: self.state.epoch(),
                    }),
                }
            }
            Some(request::Req::Prompt(p)) => match self.on_prompt(conn, req.req_id, &p) {
                Some(resp) => resp,
                // 等这一轮做完再回（`prompt_waiters`）。
                None => return,
            },
            Some(request::Req::Task(t)) => self.on_task(conn, req.req_id, t),
            Some(request::Req::Chat(c)) => self.on_chat(conn, req.req_id, c),
            Some(request::Req::Browser(b)) => match self.on_browser(conn, req.req_id, b) {
                Some(resp) => resp,
                None => return,
            },
            Some(request::Req::Commands(c)) => return self.on_commands(conn, req.req_id, c),
            Some(request::Req::PutFile(f)) => {
                if self.conn_kinds.get(&conn) == Some(&ClientKind::App) {
                    return self.put_file(conn, req.req_id, f.data);
                }
                self.reject(req.req_id, Reason::Unsupported, tr!("只有窗口能附图片"))
            }
            Some(request::Req::Open(o)) => self.on_open(o),
            Some(request::Req::Explain(e)) => match self.find(&e.pane) {
                Ok(id) => response::Resp::Explain(self.explain(id)),
                Err((reason, message)) => self.reject(req.req_id, reason, message),
            },
            Some(request::Req::Prompts(p)) => {
                // 全局的，再加这个 pane 所在仓库的（同名仓库的优先）。
                let mut dirs: Vec<PathBuf> =
                    berth_client::prompts::global_dir().into_iter().collect();
                if p.pane.is_empty()
                    && !p.dir.is_empty()
                    && let Some(root) = self.state.repo_root(&p.dir)
                {
                    dirs.push(berth_client::prompts::repo_dir(std::path::Path::new(&root)));
                }
                if !p.pane.is_empty() {
                    match self.find(&p.pane) {
                        Ok(id) => {
                            let dir = self.pane_dir(&id, None);
                            if let Some(root) = self.state.repo_root(&dir.to_string_lossy()) {
                                dirs.push(berth_client::prompts::repo_dir(std::path::Path::new(
                                    &root,
                                )));
                            }
                        }
                        Err((reason, message)) => {
                            let r = self.reject(req.req_id, reason, message);
                            self.send(
                                conn,
                                Frame::Response(Response {
                                    req_id: req.req_id,
                                    resp: Some(r),
                                }),
                            );
                            return;
                        }
                    }
                }
                // 读文件不占 daemon 线程。
                let tx = self.tx.clone();
                let req_id = req.req_id;
                std::thread::spawn(move || {
                    let items = berth_client::prompts::load(&dirs)
                        .into_iter()
                        .map(|p| term_proto::msg::PromptItem {
                            name: p.name,
                            description: p.description,
                            body: p.body,
                        })
                        .collect();
                    let resp = response::Resp::Prompts(term_proto::msg::PromptsReply { items });
                    let f: Cont = Box::new(move |d: &mut Daemon| {
                        d.send(
                            conn,
                            Frame::Response(Response {
                                req_id,
                                resp: Some(resp),
                            }),
                        );
                    });
                    let _ = tx.send(ToDaemon::Continue(f));
                });
                return;
            }
            Some(request::Req::RemoteControl(r)) => self.on_remote_control(conn, req.req_id, r),
            Some(request::Req::Stats(_)) => response::Resp::Stats(self.stats_reply()),
            Some(request::Req::History(h)) => {
                let limit = (h.limit as usize).clamp(1, 2000);
                response::Resp::History(term_proto::msg::HistoryReply {
                    entries: self.history.search(&h.query, limit),
                })
            }
            // 让这台机器上的 agent 写一条命令（不占 daemon 线程；最多等 60 秒）。
            Some(request::Req::WriteCommand(w)) => {
                let dir = match self.find(&w.pane) {
                    Ok(id) => self.pane_dir(&id, None),
                    Err(_) => PathBuf::new(),
                };
                self.read_config();
                let agent = self.config.ai_agent.clone();
                let tx = self.tx.clone();
                let req_id = req.req_id;
                std::thread::spawn(move || {
                    let (command, error) = match berth_client::agent_cmd::write_command_with_agent(
                        &agent,
                        &w.ask,
                        &dir.display().to_string(),
                    ) {
                        Ok(c) => (c, String::new()),
                        Err(e) => (String::new(), e),
                    };
                    let resp = response::Resp::WriteCommand(term_proto::msg::WriteCommandReply {
                        command,
                        error,
                    });
                    let f: Cont = Box::new(move |d: &mut Daemon| {
                        d.send(
                            conn,
                            Frame::Response(Response {
                                req_id,
                                resp: Some(resp),
                            }),
                        );
                    });
                    let _ = tx.send(ToDaemon::Continue(f));
                });
                return;
            }
            // AI 供应商：在这台机器上跑 `berth ai`（要连网、要等：放到线程里）。
            Some(request::Req::Ai(a)) => {
                let tx = self.tx.clone();
                let req_id = req.req_id;
                std::thread::spawn(move || {
                    let reply = crate::ai::run(&a);
                    let f: Cont = Box::new(move |d: &mut Daemon| {
                        d.send(
                            conn,
                            Frame::Response(Response {
                                req_id,
                                resp: Some(response::Resp::Ai(reply)),
                            }),
                        );
                    });
                    let _ = tx.send(ToDaemon::Continue(f));
                });
                return;
            }
            // 失败的 CI：在这台机器上跑 gh 取日志，交给 pane 里的 agent。
            Some(request::Req::CiFix(c)) => {
                let id = match self.find(&c.pane) {
                    Ok(id) => id,
                    Err((reason, message)) => {
                        let resp = Some(response::Resp::Error(Rejected {
                            cmd_id: req.req_id,
                            reason: reason as i32,
                            message,
                            epoch: self.state.epoch(),
                        }));
                        return self.send(
                            conn,
                            Frame::Response(Response {
                                req_id: req.req_id,
                                resp,
                            }),
                        );
                    }
                };
                let dir = self.pane_dir(&id, None);
                let tx = self.tx.clone();
                let req_id = req.req_id;
                std::thread::spawn(move || {
                    let found = berth_client::ci::latest_failure(&dir);
                    let f: Cont = Box::new(move |d: &mut Daemon| {
                        let reply = match found {
                            Ok(Some(text)) => {
                                let p = term_proto::msg::PromptRequest {
                                    pane: id,
                                    text,
                                    ..Default::default()
                                };
                                match d.prompt_for_web(&p) {
                                    response::Resp::Error(e) => term_proto::msg::CiFixReply {
                                        sent: false,
                                        message: e.message,
                                    },
                                    _ => term_proto::msg::CiFixReply {
                                        sent: true,
                                        message: tr!("已把失败日志交给 agent").into(),
                                    },
                                }
                            }
                            Ok(None) => term_proto::msg::CiFixReply {
                                sent: false,
                                message: tr!("这个分支最近没有失败的 CI").into(),
                            },
                            Err(e) => term_proto::msg::CiFixReply {
                                sent: false,
                                message: e,
                            },
                        };
                        d.send(
                            conn,
                            Frame::Response(Response {
                                req_id,
                                resp: Some(response::Resp::CiFix(reply)),
                            }),
                        );
                    });
                    let _ = tx.send(ToDaemon::Continue(f));
                });
                return;
            }
            Some(request::Req::Complete(c)) => {
                let dir = match self.find(&c.pane) {
                    Ok(id) => self.pane_dir(&id, None),
                    Err(_) => std::env::var_os("HOME")
                        .map(PathBuf::from)
                        .unwrap_or_default(),
                };
                // 读目录、跑 git 不占 daemon 线程。
                let tx = self.tx.clone();
                let req_id = req.req_id;
                std::thread::spawn(move || {
                    let (from, items) = crate::complete::complete(&c.text, c.caret as usize, &dir);
                    let resp = response::Resp::Complete(term_proto::msg::CompleteReply {
                        from: u32::try_from(from).unwrap_or(0),
                        items,
                    });
                    let f: Cont = Box::new(move |d: &mut Daemon| {
                        d.send(
                            conn,
                            Frame::Response(Response {
                                req_id,
                                resp: Some(resp),
                            }),
                        );
                    });
                    let _ = tx.send(ToDaemon::Continue(f));
                });
                return;
            }
            Some(request::Req::Issues(i)) => {
                // gh 在 daemon 这台机器上跑（不占 daemon 线程）。
                let tx = self.tx.clone();
                let req_id = req.req_id;
                std::thread::spawn(move || {
                    let resp = match crate::prs::issues(std::path::Path::new(&i.dir), i.number) {
                        Ok(issues) => {
                            response::Resp::Issues(term_proto::msg::IssuesReply { issues })
                        }
                        Err(message) => response::Resp::Error(Rejected {
                            cmd_id: req_id,
                            reason: Reason::Internal as i32,
                            message,
                            epoch: 0,
                        }),
                    };
                    let f: Cont = Box::new(move |d: &mut Daemon| {
                        d.send(
                            conn,
                            Frame::Response(Response {
                                req_id,
                                resp: Some(resp),
                            }),
                        );
                    });
                    let _ = tx.send(ToDaemon::Continue(f));
                });
                return;
            }
            Some(request::Req::Files(f)) => match self.find(&f.pane) {
                Ok(id) => {
                    self.list_files(conn, req.req_id, self.pane_dir(&id, None));
                    return;
                }
                Err((reason, message)) => self.reject(req.req_id, reason, message),
            },
            Some(request::Req::Blame(b)) => match self.git_target(&b.pane, &b.dir) {
                Ok((Some(pane), dir)) => return self.blame(conn, req.req_id, pane, dir, b),
                Ok((None, _)) => self.reject(req.req_id, Reason::Invalid, tr!("要指定 --pane")),
                Err((reason, message)) => self.reject(req.req_id, reason, message),
            },
            Some(request::Req::Turns(t)) => match self.git_target(&t.pane, &t.dir) {
                Ok((Some(pane), dir)) => {
                    self.git_job(crate::gitwork::GitJob::Turns {
                        conn,
                        req_id: req.req_id,
                        pane,
                        dir,
                        explicit_dir: !t.dir.is_empty(),
                    });
                    return;
                }
                Ok((None, _)) => response::Resp::Error(Rejected {
                    cmd_id: req.req_id,
                    reason: Reason::Invalid as i32,
                    message: tr!("要指定 --pane").into(),
                    epoch: self.state.epoch(),
                }),
                Err((reason, message)) => response::Resp::Error(Rejected {
                    cmd_id: req.req_id,
                    reason: reason as i32,
                    message,
                    epoch: self.state.epoch(),
                }),
            },
            Some(request::Req::Review(r)) => match self.on_review(conn, req.req_id, r) {
                Some(err) => err,
                None => return,
            },
            Some(request::Req::Worktree(w)) => {
                self.on_worktree(conn, req.req_id, w);
                return;
            }
            None => response::Resp::Error(Rejected {
                cmd_id: req.req_id,
                reason: Reason::Unsupported as i32,
                message: "unknown request".into(),
                epoch: self.state.epoch(),
            }),
        };
        self.send(
            conn,
            Frame::Response(Response {
                req_id: req.req_id,
                resp: Some(resp),
            }),
        );
    }
}
