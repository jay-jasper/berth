//! 参数化快捷命令（规格 E）：列出当前仓库 `berth.toml` 里的与用户 `config.toml` 里的，在新的 pane 里跑一条。
//! 仓库的命令来自提交者：第一次运行、以及改过之后，要用户看过全文批准（和 worktree 命令同一份批准记录）。

use berth_i18n::tr;
use std::path::{Path, PathBuf};

use berth_client::commands::Command;
use term_proto::frame_msg::Frame;
use term_proto::msg::{
    CommandArg, CommandsReply, CommandsRequest, NewPane, Reason, Rejected, Response, SavedCommand,
    response,
};

use crate::daemon::{Daemon, home};
use crate::repoconf::RepoCommand;
use crate::worktrees::{Fail, Scan, canon, proto_cmd, scan, with_git};

const REPO: &str = "repo";
const USER: &str = "user";

/// 批准的是全文：命令与每个参数的规定（选项、缺省值）。
fn approval(c: &Command) -> RepoCommand {
    RepoCommand::new(&format!("command:{}", c.name), &c.full_text())
}

fn info(source: &str, c: &Command) -> SavedCommand {
    SavedCommand {
        name: c.name.clone(),
        run: c.run.clone(),
        source: source.into(),
        args: c
            .args
            .iter()
            .map(|a| CommandArg {
                name: a.name.clone(),
                options: a.options.clone(),
                default: a.default.clone(),
            })
            .collect(),
    }
}

/// `dir` 在这个仓库的哪个 worktree 里：(id, 路径)。
fn worktree_of(s: &Scan, dir: &Path) -> Option<(String, String)> {
    let dir = canon(dir);
    s.wts
        .iter()
        .filter(|w| dir.starts_with(canon(Path::new(&w.path))))
        .max_by_key(|w| w.path.len())
        .map(|w| (w.id.clone(), w.path.clone()))
}

impl Daemon {
    pub(crate) fn on_commands(&mut self, conn: u64, req_id: u64, r: CommandsRequest) {
        if !r.from_pane.is_empty() {
            self.claim(conn, r.from_pane.clone());
        }
        let target = match r.pane.is_empty() && r.dir.is_empty() {
            // 窗口里没有选中 pane（远端窗口不知道这边的主目录在哪）。
            true => Ok((None, PathBuf::from(home()))),
            false => self.git_target(&r.pane, &r.dir),
        };
        let dir = match target {
            Ok((_, dir)) if dir.is_absolute() => dir,
            Ok(_) => {
                let e = (Reason::Invalid, tr!("要给绝对路径").into());
                return self.commands_reply(conn, req_id, Err(e));
            }
            Err(e) => return self.commands_reply(conn, req_id, Err(e)),
        };
        self.git_call(move |engine| {
            // 在这个线程上看：断了的网络盘会卡住。
            let here = dir.join(".").is_dir();
            // 只看不记：列一下命令不该把仓库加进侧栏。不在仓库里、没有 git：只有自己的命令。
            let found = with_git(engine, |g| scan(g, &dir));
            let in_repo = || dir.ancestors().any(|d| d.join(".git").exists());
            let problem = match &found {
                Err((_, why)) if in_repo() => tr!("仓库的命令读不了：{why}", why = why),
                _ => String::new(),
            };
            Box::new(move |d: &mut Daemon| {
                let reply = match here {
                    true => d.commands(conn, &r, dir, found.ok(), problem),
                    false => Err((Reason::NotFound, tr!("这个目录不在了").into())),
                };
                d.commands_reply(conn, req_id, reply);
            })
        });
    }

    fn commands(
        &mut self,
        conn: u64,
        r: &CommandsRequest,
        dir: PathBuf,
        repo: Option<Scan>,
        problem: String,
    ) -> Result<CommandsReply, Fail> {
        // 改了配置不用重启。
        self.read_config();
        let mine = self.config.commands.clone();
        let theirs = repo.as_ref().map(|s| &s.conf.commands[..]).unwrap_or(&[]);
        let Some(run) = &r.run else {
            let mut commands: Vec<SavedCommand> = mine.iter().map(|c| info(USER, c)).collect();
            commands.extend(theirs.iter().map(|c| info(REPO, c)));
            // 自己配置里写错的命令也说一声。
            let mine = self.config_warnings.iter();
            let mut warnings: Vec<String> = mine
                .filter(|w| w.starts_with("commands "))
                .map(|w| tr!("config.toml：{w}", w = w))
                .collect();
            warnings.extend(repo.iter().flat_map(|s| s.conf.warnings.clone()));
            warnings.extend(Some(problem).filter(|p| !p.is_empty()));
            return Ok(CommandsReply {
                commands,
                warnings,
                ..Default::default()
            });
        };
        let find = |source: &str, list: &[Command]| {
            (run.source.is_empty() || run.source == source)
                .then(|| list.iter().find(|c| c.name == run.name).cloned())
                .flatten()
        };
        // 重名时自己的在前：仓库不能顶替用户自己的命令。
        let (c, repo) = match (find(USER, &mine), find(REPO, theirs), repo) {
            (Some(c), ..) => (c, None),
            (None, Some(c), Some(s)) => (c, Some(s)),
            _ => {
                let mut why = tr!("没有命令「{name}」", name = run.name);
                if !problem.is_empty() {
                    why += &tr!("（{problem}）", problem = problem);
                }
                return Err((Reason::NotFound, why));
            }
        };
        let given: Vec<(String, String)> = run
            .args
            .iter()
            .map(|a| (a.name.clone(), a.value.clone()))
            .collect();
        let values = c.values(&given).map_err(|why| (Reason::Invalid, why))?;
        let mut np = NewPane {
            title: c.name.clone(),
            cwd: dir.to_string_lossy().into_owned(),
            ..Default::default()
        };
        if let Some(s) = &repo {
            let ask = approval(&c);
            if !self.approvals().approved(&s.id, &ask) {
                // 看过的必须就是现在这一份。
                if run.approve != ask.hash {
                    return Ok(CommandsReply {
                        pending: Some(proto_cmd(&ask)),
                        ..Default::default()
                    });
                }
                self.may_approve(conn)?;
                self.approvals()
                    .approve(&s.id, &[ask])
                    .map_err(|e| (Reason::Internal, tr!("批准记录写不了：{e}", e = e)))?;
            }
            // 仓库的命令在 worktree 的根目录跑。
            if let Some((id, path)) = worktree_of(s, &dir) {
                if self.resolve_worktree(&id).is_ok() {
                    np.worktree = id;
                }
                np.cwd = path;
            }
        }
        np.argv = argv(&c, values)?;
        let pane = self
            .new_pane(0, 0, np)
            .ok_or((Reason::SpawnFailed, tr!("pane 起不来").into()))?;
        Ok(CommandsReply {
            pane,
            ..Default::default()
        })
    }

    fn commands_reply(&self, conn: u64, req_id: u64, r: Result<CommandsReply, Fail>) {
        let resp = match r {
            Ok(reply) => response::Resp::Commands(reply),
            Err((reason, message)) => response::Resp::Error(Rejected {
                cmd_id: req_id,
                reason: reason as i32,
                message,
                epoch: self.state.epoch(),
            }),
        };
        let resp = Some(resp);
        self.send(conn, Frame::Response(Response { req_id, resp }));
    }
}

#[cfg(unix)]
fn argv(c: &Command, values: Vec<String>) -> Result<Vec<String>, Fail> {
    Ok(c.argv(&std::env::var("SHELL").unwrap_or_default(), values))
}

/// Windows：`cmd /C`，值加引号放进命令行（见 `Command::cmd_line`）。待 Windows 实机验收。
#[cfg(not(unix))]
fn argv(c: &Command, values: Vec<String>) -> Result<Vec<String>, Fail> {
    let line = c.cmd_line(values).map_err(|e| (Reason::Invalid, e))?;
    // /D：不跑 AutoRun；/V:OFF：不做 `!变量!` 展开；/S：只去掉外面那一对引号（berth-pty 原样放进去）。
    Ok(vec![
        "cmd".into(),
        "/D".into(),
        "/V:OFF".into(),
        "/S".into(),
        "/C".into(),
        line,
    ])
}
