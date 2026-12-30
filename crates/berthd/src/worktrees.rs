//! 仓库与 worktree（S3c 规格 5.1–5.7）。
//!
//! 清单以 git 为准（`git worktree list`），Berth 只存元数据（状态、备注、创建者、新建进行到哪一步）。
//! git 操作在 git 线程上跑（`GitJob::Call`），耗时的复制与 `archive` 命令在各自的线程上跑（不堵住
//! git 线程上的 diff、回合、hook）；每一步做完带着结果回到状态线程。开 pane、关 pane、审批判断在
//! 状态线程上做。
//!
//! 仓库命令（`berth.toml` 里的）只有一条执行路径：`wt_approve_checked` 读磁盘上现在的文件、逐条核对
//! 批准记录，把核对过的**命令原文**存进 `WtRt::run`；之后 `wt_setup` / `wt_tabs` 只执行那份清单里的
//! 文字，并在执行前再核对一次。`archive` 同理（`wt_remove_checked`）。没有别的地方会执行仓库的命令。

use berth_i18n::tr;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use berth_git::{Git, GitError};
use term_proto::frame_msg::Frame;
use term_proto::msg::{
    ClientKind, NewPane, Reason, Rejected, RepoCommand as ProtoCommand, RepoState, Response,
    WorktreeApprove, WorktreeList, WorktreeNew, WorktreeProgress, WorktreeRemove, WorktreeReply,
    WorktreeRequest, WorktreeSet, WorktreeState, response, worktree_request,
};

use crate::approvals::Approvals;
use crate::daemon::{Cont, Daemon, ToDaemon};
use crate::gitwork::GitJob;
use crate::repoconf::{self, RepoCommand, RepoConf};
use crate::state::WtOp;
use crate::store::WorktreeMeta;
use crate::turns::Engine;

pub const STATUSES: [&str; 4] = ["todo", "in-progress", "in-review", "completed"];
/// 备注最多这么多字符。
pub const MAX_COMMENT: usize = 200;
/// `archive` 命令最多跑这么久。
const ARCHIVE_TIMEOUT: Duration = Duration::from_secs(300);
/// 删除前等 pane 退出最多这么久。
const PANE_CLOSE_WAIT: Duration = Duration::from_secs(10);
/// 窗口获得焦点触发的刷新，最多这么频繁。
const FOCUS_SCAN_EVERY: Duration = Duration::from_secs(5);
/// 命令输出留给回复的上限。
const OUTPUT_KEEP: usize = 4096;
/// 给 daemon 设这个环境变量：没有控制终端的命令行（脚本、CI）也可以批准仓库命令。
const APPROVE_WITHOUT_TTY: &str = "BERTH_APPROVE_WITHOUT_TTY";

pub(crate) type Fail = (Reason, String);

fn conflict(msg: impl Into<String>) -> Fail {
    (Reason::Busy, msg.into())
}

fn not_found(msg: impl Into<String>) -> Fail {
    (Reason::NotFound, msg.into())
}

fn git_fail(e: GitError) -> Fail {
    match e {
        GitError::NotARepo => not_found(tr!("不在 git 仓库里")),
        GitError::Failed { stderr, .. } if stderr.contains("not a git repository") => {
            not_found(tr!("不在 git 仓库里"))
        }
        GitError::Failed { stderr, .. } if !stderr.is_empty() => (Reason::Internal, stderr),
        other => (Reason::Internal, other.to_string()),
    }
}

/// `git worktree list` 里的一项，带着 Berth 的 id。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanWt {
    pub id: String,
    pub path: String,
    pub branch: String,
    pub head: String,
    pub main: bool,
}

/// 一次扫描的结果：一个仓库与它现在的全部 worktree。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scan {
    /// 主 checkout 的根（规范路径）。
    pub root: String,
    pub id: String,
    pub conf: RepoConf,
    pub wts: Vec<ScanWt>,
    /// git 列出的全部路径（原样与规范化的），包括这次定位不了的（目录暂时不在、盘没挂上）：
    /// 它们的元数据不能因为一次定位失败就删掉（审查 I8）。
    pub listed: BTreeSet<String>,
}

/// 扫描 `dir` 所在的仓库（git 线程上调用）。
pub fn scan(git: &Git, dir: &Path) -> Result<Scan, Fail> {
    if !dir.is_absolute() {
        return Err((Reason::Invalid, tr!("要给绝对路径").into()));
    }
    let list = berth_git::list_worktrees(git, dir).map_err(git_fail)?;
    let mut wts = Vec::new();
    let mut listed = BTreeSet::new();
    let mut root = None;
    let mut repo_id = String::new();
    for w in &list {
        listed.insert(w.path.display().to_string());
        listed.insert(canon(&w.path).display().to_string());
        // 目录已经不在的（prunable）与裸仓库的那一项定位不了：跳过。
        let Ok(loc) = berth_git::locate(git, &w.path) else {
            continue;
        };
        listed.insert(loc.root.display().to_string());
        if w.main {
            root = Some(loc.root.display().to_string());
            repo_id = loc.repo_id.clone();
        }
        wts.push(ScanWt {
            id: format!("{}:{}", loc.repo_id, loc.tree_key),
            path: loc.root.display().to_string(),
            branch: w.branch.clone().unwrap_or_default(),
            head: w.head.chars().take(12).collect(),
            main: w.main,
        });
    }
    let root = root.ok_or_else(|| not_found(tr!("找不到主 checkout（裸仓库？）")))?;
    let conf = repoconf::load(Path::new(&root));
    Ok(Scan {
        root,
        id: repo_id,
        conf,
        wts,
        listed,
    })
}

/// 一个 worktree 的运行时状态（不持久化）。
#[derive(Clone, Debug, Default)]
pub(crate) struct WtRt {
    pub progress: Option<WorktreeProgress>,
    /// 等用户批准的仓库命令。
    pub pending: Vec<RepoCommand>,
    /// 核对过批准记录的、这次新建要执行的命令原文。None：还没核对过（或 daemon 重启过）。
    pub run: Option<Vec<RepoCommand>>,
    /// 默认 pane 已经开过了。
    pub tabs_opened: bool,
    /// 后台的一步（复制）正在跑。
    pub busy: bool,
    /// 要告诉用户的事（只复制了一部分、共享目录没链接上）。
    pub notes: Vec<String>,
    /// git 还列着它，但目录找不到了。
    pub missing: bool,
    /// 分支的 PR（S6d，问 `gh` 得来）。
    pub pr: Option<term_proto::msg::PrState>,
}

fn step(text: &str) -> Option<WorktreeProgress> {
    Some(WorktreeProgress {
        step: text.into(),
        ..Default::default()
    })
}

pub(crate) fn proto_cmd(c: &RepoCommand) -> ProtoCommand {
    ProtoCommand {
        kind: c.kind.clone(),
        text: c.text.clone(),
        hash: c.hash.clone(),
    }
}

/// 扫描到的一项 + 元数据 + 运行时状态 → 给客户端的状态。
pub(crate) fn to_state(
    root: &str,
    w: &ScanWt,
    meta: Option<&WorktreeMeta>,
    rt: Option<&WtRt>,
) -> WorktreeState {
    let stage = meta.map_or("", |m| m.stage.as_str());
    let progress = match rt.and_then(|r| r.progress.clone()) {
        _ if rt.is_some_and(|r| r.missing) => Some(WorktreeProgress {
            step: tr!("目录不在了").into(),
            error: tr!(
                "这个 worktree 的目录找不到了（被移走或删掉了？）：把它恢复，或删除这条记录"
            )
            .into(),
            ..Default::default()
        }),
        Some(p) => Some(p),
        // 新建没做完、又没有运行时状态：daemon 重启过。
        None if !stage.is_empty() && rt.is_none() => Some(WorktreeProgress {
            step: tr!("新建").into(),
            error: tr!("新建被打断了（daemon 重启过）：可以重试或删除").into(),
            ..Default::default()
        }),
        None => None,
    };
    WorktreeState {
        id: w.id.clone(),
        repo: root.to_string(),
        path: w.path.clone(),
        branch: w.branch.clone(),
        head: w.head.clone(),
        main: w.main,
        status: meta
            .map(|m| m.status.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "todo".into()),
        comment: meta.map(|m| m.comment.clone()).unwrap_or_default(),
        by_berth: meta.is_some_and(|m| m.by_berth),
        progress,
        pending: rt
            .map(|r| r.pending.iter().map(proto_cmd).collect())
            .unwrap_or_default(),
        notes: rt.map(|r| r.notes.clone()).unwrap_or_default(),
        pr: rt.and_then(|r| r.pr.clone()),
    }
}

pub(crate) fn canon(dir: &Path) -> PathBuf {
    dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf())
}

/// `dir` 落在哪个 worktree 里（路径最长的那个）。
pub fn owner_of<'a>(
    dir: &Path,
    wts: impl Iterator<Item = &'a WorktreeState>,
) -> Option<&'a WorktreeState> {
    let dir = canon(dir);
    wts.filter(|w| dir.starts_with(canon(Path::new(&w.path))))
        .max_by_key(|w| w.path.len())
}

/// 用户给的 `key`（id、路径、或分支名）是哪个 worktree。`repo`：按分支名找时限定的仓库根。
pub fn resolve<'a>(
    key: &str,
    repo: Option<&str>,
    wts: impl Iterator<Item = &'a WorktreeState> + Clone,
) -> Result<&'a WorktreeState, Fail> {
    if key.is_empty() {
        return Err((Reason::Invalid, tr!("要指定 worktree").into()));
    }
    if let Some(w) = wts.clone().find(|w| w.id == key) {
        return Ok(w);
    }
    // 绝对路径：它落在哪个 worktree 里（在子目录里说 `.` 也算）。
    if Path::new(key).is_absolute() {
        return owner_of(Path::new(key), wts)
            .ok_or_else(|| not_found(tr!("这个目录不在已知的 worktree 里：{key}", key = key)));
    }
    let by_branch: Vec<&WorktreeState> = wts
        .filter(|w| w.branch == key && repo.is_none_or(|r| w.repo == r))
        .collect();
    match by_branch.as_slice() {
        [w] => Ok(w),
        [] => Err(not_found(tr!("没有这个 worktree：{key}", key = key))),
        _ => Err((
            Reason::Invalid,
            tr!(
                "有多个仓库的 worktree 叫 {key}：用路径或 id，或加 --repo",
                key = key
            ),
        )),
    }
}

/// 把几条命令串成一个 shell 调用。
fn shell_argv(cmds: &[String]) -> Vec<String> {
    let joined = cmds.join(" && ");
    if cfg!(windows) {
        vec!["cmd".into(), "/D".into(), "/S".into(), "/C".into(), joined]
    } else {
        vec!["/bin/sh".into(), "-c".into(), joined]
    }
}

/// 结束 `child` 和它的整个进程组（Unix；别的平台只结束它自己）。
fn kill_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        if let Ok(pid) = i32::try_from(child.id()) {
            // SAFETY: 只是给我们自己建的进程组发信号。
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// 在 `cwd` 里依次跑 `cmds`，最多 `timeout`：(成功, 输出的前 4 KB)。
/// 命令在自己的进程组里：超时时连同它起的子进程一起结束；它留在后台的子进程占着输出管道
/// 也不会让这里一直等（审查 I5）。
fn run_shell(cmds: &[String], cwd: &Path, timeout: Duration) -> (bool, String) {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let argv = shell_argv(cmds);
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (false, tr!("起不来：{e}", e = e)),
    };
    let buf = Arc::new(Mutex::new(Vec::<u8>::new()));
    let readers: Vec<_> = [
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .map(|mut s| {
        let buf = buf.clone();
        std::thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            while let Ok(n) = s.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                let mut b = buf.lock().unwrap_or_else(|e| e.into_inner());
                if b.len() < OUTPUT_KEEP * 2 {
                    b.extend_from_slice(&chunk[..n]);
                }
            }
        })
    })
    .collect();
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() >= deadline => {
                kill_tree(&mut child);
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => break None,
        }
    };
    // 命令结束了：再给输出一点时间收尾，不等留在后台的子进程关管道。
    let grace = Instant::now() + Duration::from_millis(500);
    while readers.iter().any(|r| !r.is_finished()) && Instant::now() < grace {
        std::thread::sleep(Duration::from_millis(20));
    }
    let raw = buf.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut out = String::from_utf8_lossy(&raw).into_owned();
    if out.len() > OUTPUT_KEEP {
        let mut end = OUTPUT_KEEP;
        while !out.is_char_boundary(end) {
            end -= 1;
        }
        out.truncate(end);
    }
    match status {
        Some(s) => (s.success(), out),
        None => (false, tr!("{out}\n（超时，已终止）", out = out)),
    }
}

/// 能不能批准仓库命令：先看是不是从 pane 里来的（自称窗口也不算：「窗口」是连接自己报的，pane 里的 agent 也能这么报）；
/// 再是窗口、用户自己的终端；没有终端的脚本要 daemon 设了 `BERTH_APPROVE_WITHOUT_TTY` 才行。
fn approve_decision(app: bool, caller: &Caller, without_tty: bool) -> Result<(), String> {
    match caller {
        Caller::Unknown => Err(tr!("查不到请求方的进程（它可能已经退出了）：不能批准").into()),
        Caller::Pane(_) => Err(tr!(
            "在 Berth 的 pane 里不能批准仓库命令（agent 也在 pane 里）：在 Berth 窗口里批准，或到别的终端里运行"
        )
        .into()),
        _ if app => Ok(()),
        Caller::Detached if !without_tty => Err(tr!(
            "批准仓库命令要在你自己的终端里运行，或在 Berth 窗口里点（脚本 / CI：给 daemon 设 BERTH_APPROVE_WITHOUT_TTY=1）"
        )
        .into()),
        _ => Ok(()),
    }
}

/// 能不能回答 Feed 请求（和 `approve_decision` 同一套）：查不到的、没有终端又不是窗口的（`setsid` 脱离 pane 的
/// agent）不许答，除非 daemon 设了 `BERTH_APPROVE_WITHOUT_TTY`。在 pane 里的返回那个 pane，由调用方接着判断。
pub(crate) fn answer_gate(
    app: bool,
    caller: &Caller,
    without_tty: bool,
) -> Result<Option<String>, String> {
    match caller {
        Caller::Pane(p) => Ok(Some(p.clone())),
        Caller::Unknown => Err(tr!("查不到回答方的进程（它可能已经退出了）").into()),
        Caller::Detached if !app && !without_tty => Err(tr!(
            "回答 Feed 要在 Berth 窗口里点，或在你自己的终端里运行（脚本：给 daemon 设 BERTH_APPROVE_WITHOUT_TTY=1）"
        )
        .into()),
        _ => Ok(None),
    }
}

/// 请求方是谁（规格 5.6、5.7 的限制用）。这是防误伤的护栏，不是对抗同用户恶意进程的安全边界。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Caller {
    /// 在这个 pane 的进程树里，或用着它的终端（被过继给 init 的后台进程也算）。
    Pane(String),
    /// 一个有控制终端、不属于任何 pane 的进程：用户自己在终端里敲的。
    Terminal,
    /// 查得到进程、没有控制终端、不在任何 pane 里（脚本、守护进程、窗口）。
    Detached,
    /// 查不到请求方：没有对端 pid，或那个进程已经没了（连上之后就退出、交给子进程接着发的）。谁也不信。
    Unknown,
}

/// daemon 里仓库与 worktree 的运行时数据。
#[derive(Default)]
pub(crate) struct Worktrees {
    /// 主 checkout 根 → 它的 `berth.toml`（最近一次扫描读到的；执行命令前总是重新读）。
    pub confs: HashMap<String, RepoConf>,
    /// (仓库根, worktree 路径) → 元数据（SQLite 里的镜像）。
    pub meta: HashMap<(String, String), WorktreeMeta>,
    pub rt: HashMap<String, WtRt>,
    pub approvals: Option<Approvals>,
    pub last_scan: Option<Instant>,
    /// 「准备」pane → 它在为哪个 worktree 跑 setup。
    pub setup_panes: HashMap<String, String>,
    /// 连接 → 它上报的自己所在的 pane（`WorktreeRequest.from_pane`）。
    pub claimed: HashMap<u64, String>,
    /// 正在删除的 worktree（同一个不同时删两次）。
    pub removing: HashSet<String>,
}

/// 新建时复制过来的本地文件 → 当时的内容哈希，存在 `data_dir/worktrees/<id>.json`：
/// 删除前据此判断哪些本地文件是在这个 worktree 里改过的。
fn copied_path(data_dir: &Path, id: &str) -> PathBuf {
    data_dir
        .join("worktrees")
        .join(format!("{}.json", id.replace(':', "-")))
}

fn load_copied(path: &Path) -> Option<BTreeMap<String, String>> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn save_copied(path: &Path, map: &BTreeMap<String, String>) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let body = serde_json::to_vec(map).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, path)
}

/// git 线程上的一步：拿到 git 就跑 `f`。
pub(crate) fn with_git<T>(
    engine: &Engine,
    f: impl FnOnce(&Git) -> Result<T, Fail>,
) -> Result<T, Fail> {
    let git = engine.git_ok().map_err(no_git)?;
    f(&git)
}

fn no_git(why: String) -> Fail {
    (Reason::Unsupported, tr!("git 不可用：{why}", why = why))
}

type AfterScan = Box<dyn FnOnce(&mut Daemon, Result<String, Fail>) + Send>;

impl Daemon {
    pub(crate) fn git_call(&self, f: impl FnOnce(&mut Engine) -> Cont + Send + 'static) {
        self.git_job(GitJob::Call(Box::new(f)));
    }

    /// 在自己的线程上跑一段耗时的活（复制文件、archive 命令），不占 git 线程；
    /// 它返回的续体回到状态线程执行。
    fn off_thread(&self, f: impl FnOnce(Result<Git, Fail>) -> Cont + Send + 'static) {
        let tx = self.tx.clone();
        self.git_call(move |engine| {
            let git = engine.git_ok().map_err(no_git);
            Box::new(move |_d: &mut Daemon| {
                std::thread::spawn(move || {
                    let cont = f(git);
                    let _ = tx.send(ToDaemon::Continue(cont));
                });
            })
        });
    }

    pub(crate) fn approvals(&mut self) -> &mut Approvals {
        let dir = self.paths.data_dir.clone();
        self.wt
            .approvals
            .get_or_insert_with(|| Approvals::load(&dir))
    }

    /// 启动时：读元数据，扫描记住的每个仓库。
    pub(crate) fn wt_init(&mut self) {
        match self.store.worktree_meta() {
            Ok(rows) => {
                for (repo, path, m) in rows {
                    self.wt.meta.insert((repo, path), m);
                }
            }
            Err(e) => log::error!("worktree meta: {e}"),
        }
        // 先同步扫一遍（在启动的阻塞线程上，还没开始接请求）：daemon 一起来，重启前的 worktree 就都认得，
        // 第一个请求不会因为扫描还没回来而说「没有这个 worktree」。
        if let Ok(git) = Git::probe() {
            for root in self.store.repos().unwrap_or_default() {
                if let Ok(s) = scan(&git, Path::new(&root)) {
                    self.apply_scan(s);
                }
            }
        }
        // 再走一遍正常的扫描：把捕获配置交给 git 线程，顺便忘掉已经不在的仓库。
        self.scan_known();
    }

    /// 重新扫描所有记住的仓库；目录已经不在的仓库不再记着。
    pub(crate) fn scan_known(&mut self) {
        self.wt.last_scan = Some(Instant::now());
        match self.store.repos() {
            Ok(roots) => {
                for root in roots {
                    let gone = root.clone();
                    self.scan_repo(
                        PathBuf::from(root),
                        Some(Box::new(move |d, r| {
                            if r.is_err() && !Path::new(&gone).exists() {
                                d.forget_repo(&gone);
                            }
                        })),
                    );
                }
            }
            Err(e) => log::error!("repos: {e}"),
        }
    }

    /// 窗口获得焦点：节流地刷新（外部的 `git worktree add` 能被看到）。
    pub(crate) fn scan_on_focus(&mut self) {
        if self
            .wt
            .last_scan
            .is_none_or(|t| t.elapsed() >= FOCUS_SCAN_EVERY)
        {
            self.scan_known();
        }
    }

    /// 扫描 `dir` 所在的仓库并入状态；`then` 拿到主 checkout 根或失败原因。
    pub(crate) fn scan_repo(&self, dir: PathBuf, then: Option<AfterScan>) {
        self.git_call(move |engine| {
            let result = with_git(engine, |g| scan(g, &dir));
            if let Ok(s) = &result {
                engine.set_capture(&s.id, s.conf.capture.clone());
            }
            Box::new(move |d: &mut Daemon| {
                let r = result.map(|s| {
                    let root = s.root.clone();
                    d.apply_scan(s);
                    root
                });
                if let Some(then) = then {
                    then(d, r);
                }
            })
        });
    }

    /// 把一次扫描并入状态：新增 / 变化的 worktree；git 已经不列出的删掉（连同元数据）。
    /// git 还列着、只是这次定位不了的（目录暂时不在）原样留着。
    pub(crate) fn apply_scan(&mut self, s: Scan) {
        if let Err(e) = self.store.add_repo(&s.root) {
            log::error!("save repo: {e}");
        }
        let mut ops = vec![WtOp::Repo(RepoState {
            root: s.root.clone(),
            id: s.id.clone(),
            warnings: s.conf.warnings.clone(),
        })];
        let present: BTreeSet<&str> = s.wts.iter().map(|w| w.id.as_str()).collect();
        let gone: Vec<String> = self
            .state
            .worktrees()
            .filter(|w| {
                w.repo == s.root && !present.contains(w.id.as_str()) && !s.listed.contains(&w.path)
            })
            .map(|w| w.id.clone())
            .collect();
        for id in gone {
            self.wt.rt.remove(&id);
            self.wt.setup_panes.retain(|_, v| *v != id);
            ops.push(WtOp::RemoveWorktree(id));
        }
        let stale: Vec<(String, String)> = self
            .wt
            .meta
            .keys()
            .filter(|(repo, path)| *repo == s.root && !s.listed.contains(path))
            .cloned()
            .collect();
        for key in stale {
            if let Err(e) = self.store.delete_worktree_meta(&key.0, &key.1) {
                log::error!("delete worktree meta: {e}");
            }
            self.wt.meta.remove(&key);
        }
        // git 还列着、这次定位不了的：标成「目录不在了」；又能定位了就去掉这个标记。
        let unlocatable: Vec<String> = self
            .state
            .worktrees()
            .filter(|w| w.repo == s.root && !present.contains(w.id.as_str()))
            .map(|w| w.id.clone())
            .collect();
        for w in &s.wts {
            if self
                .state
                .worktree(&w.id)
                .is_some_and(|old| old.branch != w.branch)
            {
                self.pr_branch_changed(&w.id);
            }
            if let Some(rt) = self.wt.rt.get_mut(&w.id) {
                rt.missing = false;
            }
            let meta = self.wt.meta.get(&(s.root.clone(), w.path.clone()));
            ops.push(WtOp::Worktree(Box::new(to_state(
                &s.root,
                w,
                meta,
                self.wt.rt.get(&w.id),
            ))));
        }
        self.wt.confs.insert(s.root.clone(), s.conf);
        let change = self.state.worktree_ops(ops);
        self.commit(change);
        for id in unlocatable {
            // 这次扫描里刚被删掉的不算。
            if self.state.worktree(&id).is_some() {
                self.wt.rt.entry(id.clone()).or_default().missing = true;
                self.wt_touch(&id);
            }
        }
        self.assign_panes();
    }

    /// 还没有归属（或归属的 worktree 已经不在）的 pane 按 cwd 重新算一次。
    fn assign_panes(&mut self) {
        let updates: Vec<(String, String)> = self
            .state
            .panes()
            // 关掉、等着恢复的也要知道归谁：删 worktree 时一起结束。
            .chain(self.closed.values().map(|c| &c.rec))
            .filter(|p| p.worktree.is_empty() || self.state.worktree(&p.worktree).is_none())
            .filter_map(|p| {
                let want = owner_of(Path::new(&p.cwd), self.state.worktrees())
                    .map(|w| w.id.clone())
                    .unwrap_or_default();
                (want != p.worktree).then(|| (p.id.clone(), want))
            })
            .collect();
        for (pane, wt) in updates {
            self.update_pane_worktree(&pane, wt);
        }
    }

    /// 新 pane 的 cwd 落在哪个已知的 worktree 里（没有为空）。
    pub(crate) fn worktree_of_dir(&self, cwd: &str) -> String {
        owner_of(Path::new(cwd), self.state.worktrees())
            .map(|w| w.id.clone())
            .unwrap_or_default()
    }

    /// `key`（id / 路径 / 分支名）→ worktree。
    pub(crate) fn resolve_worktree(&self, key: &str) -> Result<WorktreeState, Fail> {
        let all: Vec<&WorktreeState> = self.state.worktrees().collect();
        resolve(key, None, all.iter().copied()).cloned()
    }

    /// 重新生成一个 worktree 的状态（元数据或运行时状态变了之后）。
    pub(crate) fn wt_touch(&mut self, id: &str) {
        let Some(cur) = self.state.worktree(id).cloned() else {
            return;
        };
        let w = ScanWt {
            id: cur.id.clone(),
            path: cur.path.clone(),
            branch: cur.branch.clone(),
            head: cur.head.clone(),
            main: cur.main,
        };
        let meta = self.wt.meta.get(&(cur.repo.clone(), cur.path.clone()));
        let next = to_state(&cur.repo, &w, meta, self.wt.rt.get(id));
        let change = self
            .state
            .worktree_ops(vec![WtOp::Worktree(Box::new(next))]);
        self.commit(change);
    }

    fn wt_meta_update(&mut self, w: &WorktreeState, f: impl FnOnce(&mut WorktreeMeta)) {
        let key = (w.repo.clone(), w.path.clone());
        let m = self.wt.meta.entry(key).or_insert_with(|| WorktreeMeta {
            status: "todo".into(),
            ..Default::default()
        });
        f(m);
        if let Err(e) = self.store.save_worktree_meta(&w.repo, &w.path, m) {
            log::error!("save worktree meta: {e}");
        }
    }

    fn wt_reply(&self, conn: u64, req_id: u64, r: Result<WorktreeReply, Fail>) {
        let resp = match r {
            Ok(reply) => response::Resp::Worktree(reply),
            Err((reason, message)) => response::Resp::Error(Rejected {
                cmd_id: req_id,
                reason: reason as i32,
                message,
                epoch: self.state.epoch(),
            }),
        };
        self.send(
            conn,
            Frame::Response(Response {
                req_id,
                resp: Some(resp),
            }),
        );
    }

    /// 请求方是谁，四层判断，任何一层认出 pane 就算：
    /// 1. 它自己上报的（`berth` 命令行报告环境里的 `BERTH_PANE_ID`）——换了终端又断了父进程链
    ///    （`script`、`tmux`）时环境变量还在（复核发现后三层之外的这个缺口）；
    /// 2. 父进程链通到某个 pane 的根进程；
    /// 3. （Linux）daemon 自己读到它的环境里有 `BERTH_PANE_ID`；
    /// 4. 它的控制终端是某个 pane 的终端——`( cmd & )` 之类被过继给 init 的后台进程（审查 I1）。
    pub(crate) fn caller(&self, conn: u64) -> Caller {
        if let Some(pane) = self.wt.claimed.get(&conn) {
            return Caller::Pane(pane.clone());
        }
        let Some(&pid) = self.peer_pids.get(&conn) else {
            return Caller::Unknown;
        };
        // 连上的那个进程已经没了：查不到它是谁（pane 里的程序连上之后退出、让子进程接着发，就能躲开下面的判断）。
        if crate::procs::parent_pid(pid).is_none() {
            return Caller::Unknown;
        }
        let roots: HashMap<u32, String> = self
            .panes
            .iter()
            .filter_map(|(id, rt)| rt.root_pid.map(|p| (p, id.clone())))
            .collect();
        if let Some(pane) = crate::procs::owner_pane(pid, &roots, crate::procs::parent_pid) {
            return Caller::Pane(pane.clone());
        }
        if let Some(pane) = crate::procs::env_var(pid, "BERTH_PANE_ID") {
            return Caller::Pane(pane);
        }
        if cfg!(any(target_os = "linux", target_os = "macos")) {
            return match crate::procs::tty_of(pid) {
                Some(Some(tty)) => roots
                    .iter()
                    .find(|(root, _)| crate::procs::tty_of(**root) == Some(Some(tty)))
                    .map_or(Caller::Terminal, |(_, pane)| Caller::Pane(pane.clone())),
                _ => Caller::Detached,
            };
        }
        // 没有控制终端这个概念的平台：只有父进程链可用。
        Caller::Terminal
    }

    /// 在 pane 里的调用方只能动自己所在的 worktree。
    fn own_worktree_only(&self, conn: u64, w: &WorktreeState, what: &str) -> Result<(), Fail> {
        match self.caller(conn) {
            Caller::Pane(pane) if self.state.pane(&pane).is_none_or(|p| p.worktree != w.id) => {
                Err(conflict(tr!("在 pane 里{what}", what = what)))
            }
            _ => Ok(()),
        }
    }

    /// `dir` 属于哪个已知的仓库（主 checkout 根）。
    fn repo_of_dir(&self, dir: &str) -> Option<String> {
        let d = canon(Path::new(dir));
        if let Some(r) = self.state.repos().find(|r| canon(Path::new(&r.root)) == d) {
            return Some(r.root.clone());
        }
        owner_of(&d, self.state.worktrees()).map(|w| w.repo.clone())
    }

    /// 先重新扫描 `dir` 所在的仓库（`berth.toml` 以磁盘上现在的为准：批准的、要跑的都得是当前的命令），
    /// 再做 `f`。
    fn with_repo(
        &mut self,
        conn: u64,
        req_id: u64,
        dir: String,
        f: impl FnOnce(&mut Daemon, String) + Send + 'static,
    ) {
        if !Path::new(&dir).is_absolute() {
            return self.wt_reply(
                conn,
                req_id,
                Err((Reason::Invalid, tr!("要给绝对路径").into())),
            );
        }
        self.scan_repo(
            PathBuf::from(dir),
            Some(Box::new(move |d, r| match r {
                Ok(root) => f(d, root),
                Err(e) => d.wt_reply(conn, req_id, Err(e)),
            })),
        );
    }

    /// 请求方说自己在这个 pane 里。
    pub(crate) fn claim(&mut self, conn: u64, pane: String) {
        self.wt.claimed.insert(conn, pane);
    }

    pub(crate) fn on_worktree(&mut self, conn: u64, req_id: u64, r: WorktreeRequest) {
        use worktree_request::Op;
        if !r.from_pane.is_empty() {
            self.claim(conn, r.from_pane.clone());
        }
        match r.op {
            Some(Op::List(l)) => self.wt_list(conn, req_id, l),
            Some(Op::New(n)) => self.wt_new(conn, req_id, n),
            Some(Op::Retry(x)) => {
                let r = self
                    .resolve_worktree(&x.id)
                    .and_then(|w| self.wt_retry(conn, &w));
                self.wt_reply(conn, req_id, r);
            }
            Some(Op::Remove(x)) => self.wt_remove(conn, req_id, x),
            Some(Op::RemoveCheck(x)) => self.wt_remove_check(conn, req_id, x.id),
            Some(Op::Skip(x)) => {
                let r = self
                    .resolve_worktree(&x.id)
                    .and_then(|w| self.wt_skip(conn, &w));
                self.wt_reply(conn, req_id, r);
            }
            Some(Op::Set(s)) => {
                let r = self.wt_set(conn, s);
                self.wt_reply(conn, req_id, r);
            }
            Some(Op::Approve(a)) => self.wt_approve(conn, req_id, a),
            Some(Op::RepoAdd(a)) => {
                if !Path::new(&a.path).is_absolute() {
                    return self.wt_reply(
                        conn,
                        req_id,
                        Err((Reason::Invalid, tr!("要给绝对路径").into())),
                    );
                }
                self.scan_repo(
                    PathBuf::from(a.path),
                    Some(Box::new(move |d, r| {
                        let r = r.map(|root| WorktreeReply {
                            message: tr!("已添加 {root}", root = root),
                            worktrees: d
                                .state
                                .worktrees()
                                .filter(|w| w.repo == root)
                                .cloned()
                                .collect(),
                            ..Default::default()
                        });
                        d.wt_reply(conn, req_id, r);
                    })),
                );
            }
            Some(Op::RepoForget(f)) => {
                let r = match self.repo_of_dir(&f.root) {
                    Some(root) => {
                        self.forget_repo(&root);
                        Ok(WorktreeReply {
                            message: tr!("已移除 {root}（仓库与 worktree 都没动）", root = root),
                            ..Default::default()
                        })
                    }
                    None => Err(not_found(tr!("不认识这个仓库：{root}", root = f.root))),
                };
                self.wt_reply(conn, req_id, r);
            }
            None => self.wt_reply(
                conn,
                req_id,
                Err((Reason::Unsupported, "unknown worktree request".into())),
            ),
        }
    }

    /// 不再显示一个仓库（不碰仓库本身）。
    fn forget_repo(&mut self, root: &str) {
        if let Err(e) = self.store.remove_repo(root) {
            log::error!("remove repo: {e}");
        }
        let mut ops: Vec<WtOp> = self
            .state
            .worktrees()
            .filter(|w| w.repo == root)
            .map(|w| WtOp::RemoveWorktree(w.id.clone()))
            .collect();
        ops.push(WtOp::RemoveRepo(root.to_string()));
        self.wt.meta.retain(|(repo, _), _| repo != root);
        self.wt.confs.remove(root);
        let change = self.state.worktree_ops(ops);
        self.commit(change);
    }

    fn wt_list(&mut self, conn: u64, req_id: u64, l: WorktreeList) {
        // 先刷新再回答：外部的 `git worktree add / remove` 立刻能看到。
        if l.repo.is_empty() {
            let roots: Vec<String> = self.state.repos().map(|r| r.root.clone()).collect();
            return self.list_after(conn, req_id, roots, None);
        }
        if !Path::new(&l.repo).is_absolute() {
            return self.wt_reply(
                conn,
                req_id,
                Err((Reason::Invalid, tr!("要给绝对路径").into())),
            );
        }
        self.scan_repo(
            PathBuf::from(l.repo),
            Some(Box::new(move |d, r| match r {
                Ok(root) => d.list_after(conn, req_id, Vec::new(), Some(root)),
                Err(e) => d.wt_reply(conn, req_id, Err(e)),
            })),
        );
    }

    /// 依次扫描 `todo` 里的仓库，然后回答（`only`：只列这个仓库的）。
    fn list_after(&mut self, conn: u64, req_id: u64, mut todo: Vec<String>, only: Option<String>) {
        if let Some(next) = todo.pop() {
            return self.scan_repo(
                PathBuf::from(next),
                Some(Box::new(move |d, _| d.list_after(conn, req_id, todo, only))),
            );
        }
        let worktrees = self
            .state
            .worktrees()
            .filter(|w| only.as_ref().is_none_or(|r| &w.repo == r))
            .cloned()
            .collect();
        self.wt_reply(
            conn,
            req_id,
            Ok(WorktreeReply {
                worktrees,
                ..Default::default()
            }),
        );
    }

    // ---- 新建（规格 5.3） ----

    fn wt_new(&mut self, conn: u64, req_id: u64, n: WorktreeNew) {
        if !Path::new(&n.repo).is_absolute() {
            return self.wt_reply(
                conn,
                req_id,
                Err((Reason::Invalid, tr!("要给绝对路径").into())),
            );
        }
        if n.base.starts_with('-') {
            return self.wt_reply(
                conn,
                req_id,
                Err((Reason::Invalid, tr!("起点不合法：{base}", base = n.base))),
            );
        }
        let dir = PathBuf::from(&n.repo);
        self.git_call(move |engine| {
            let result = with_git(engine, |g| {
                let main = berth_git::main_root(g, &dir).map_err(git_fail)?;
                berth_git::check_branch_name(g, &main, &n.branch).map_err(|_| {
                    (
                        Reason::Invalid,
                        tr!("分支名不合法：{branch}", branch = n.branch),
                    )
                })?;
                if berth_git::branch_exists(g, &main, &n.branch).map_err(git_fail)? {
                    return Err(conflict(tr!("分支已经存在：{branch}", branch = n.branch)));
                }
                let path = berth_git::default_worktree_path(&main, &n.branch);
                if std::fs::symlink_metadata(&path).is_ok() {
                    return Err(conflict(tr!("路径已经存在：{path}", path = path.display())));
                }
                let base = if n.base.is_empty() {
                    berth_git::default_branch(g, &main)
                } else {
                    n.base.clone()
                };
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        (
                            Reason::Internal,
                            tr!("{parent}：{e}", parent = parent.display(), e = e),
                        )
                    })?;
                }
                berth_git::add_worktree(g, &main, &path, &n.branch, &base).map_err(git_fail)?;
                let s = scan(g, &main)?;
                let new_path = canon(&path).display().to_string();
                Ok((s, new_path))
            });
            if let Ok((s, _)) = &result {
                engine.set_capture(&s.id, s.conf.capture.clone());
            }
            Box::new(move |d: &mut Daemon| {
                let (s, new_path) = match result {
                    Ok(x) => x,
                    Err(e) => return d.wt_reply(conn, req_id, Err(e)),
                };
                let Some((id, path)) = s
                    .wts
                    .iter()
                    .find(|w| canon(Path::new(&w.path)).display().to_string() == new_path)
                    .map(|w| (w.id.clone(), w.path.clone()))
                else {
                    return d.wt_reply(
                        conn,
                        req_id,
                        Err((
                            Reason::Internal,
                            tr!("新建之后没有找到这个 worktree").into(),
                        )),
                    );
                };
                let meta = WorktreeMeta {
                    status: "todo".into(),
                    comment: String::new(),
                    by_berth: true,
                    created_ms: crate::daemon::now_unix_ms(),
                    stage: "copy".into(),
                    no_setup: n.no_setup,
                };
                if let Err(e) = d
                    .store
                    .add_repo(&s.root)
                    .and_then(|()| d.store.save_worktree_meta(&s.root, &path, &meta))
                {
                    log::error!("save worktree meta: {e}");
                }
                d.wt.meta.insert((s.root.clone(), path), meta);
                d.wt.rt.insert(
                    id.clone(),
                    WtRt {
                        progress: step(tr!("复制本地文件")),
                        ..Default::default()
                    },
                );
                d.apply_scan(s);
                d.wt_reply(
                    conn,
                    req_id,
                    Ok(WorktreeReply {
                        message: tr!("已新建").into(),
                        worktree: d.state.worktree(&id).cloned().map(Box::new),
                        ..Default::default()
                    }),
                );
                d.wt_copy(&id);
            })
        });
    }

    fn wt_stage(&mut self, id: &str, stage: &str, progress: Option<WorktreeProgress>) {
        if let Some(w) = self.state.worktree(id).cloned() {
            self.wt_meta_update(&w, |m| m.stage = stage.into());
        }
        self.wt.rt.entry(id.to_string()).or_default().progress = progress;
        self.wt_touch(id);
    }

    fn wt_fail(&mut self, id: &str, what: &str, why: String) {
        self.wt.rt.entry(id.to_string()).or_default().progress = Some(WorktreeProgress {
            step: what.into(),
            error: why,
            ..Default::default()
        });
        self.wt_touch(id);
    }

    /// 第 4、5 步：复制 `.worktreeinclude` 的文件，链接共享目录（在自己的线程上）。
    fn wt_copy(&mut self, id: &str) {
        let Some(w) = self.state.worktree(id).cloned() else {
            return;
        };
        self.wt.rt.entry(id.to_string()).or_default().busy = true;
        self.wt_stage(id, "copy", step(tr!("复制本地文件")));
        let (shared, cloned) = self
            .wt
            .confs
            .get(&w.repo)
            .map(|c| (c.shared_dirs.clone(), c.clone_dirs.clone()))
            .unwrap_or_default();
        let id = id.to_string();
        let manifest = copied_path(&self.paths.data_dir, &id);
        self.off_thread(move |git| {
            let (main, dst) = (PathBuf::from(&w.repo), PathBuf::from(&w.path));
            let result = git.and_then(|g| {
                // 先克隆整个目录：`.worktreeinclude` 里 `*.pem` 这类不带斜杠的模式会匹配到它里面的文件，
                // 先复制了那几个文件，目录就已经在了、克隆不了。
                let mut notes = Vec::new();
                for dir in &cloned {
                    if let Err(why) = berth_git::clone_dir(&g, &main, &dst, dir) {
                        notes.push(why);
                    }
                }
                let plan = berth_git::include_plan(&g, &main, &cloned).map_err(git_fail)?;
                let copied = berth_git::copy_included(&main, &dst, &plan, &mut |_| {})
                    .map_err(|e| (Reason::Internal, e.to_string()))?;
                // 记下复制过来时的内容：删除前据此判断哪些是在这个 worktree 里改过的。
                let hashes = berth_git::hash_files(&g, &dst, &copied).map_err(git_fail)?;
                let mut known = load_copied(&manifest).unwrap_or_default();
                known.extend(
                    copied
                        .iter()
                        .map(|p| p.to_string_lossy().into_owned())
                        .zip(hashes),
                );
                if let Err(e) = save_copied(&manifest, &known) {
                    notes.push(tr!(
                        "复制清单没存下来（删除时会和主 checkout 现在的文件比）：{e}",
                        e = e
                    ));
                }
                if plan.truncated {
                    notes.push(
                        tr!(".worktreeinclude 匹配的文件超出预算，只复制了一部分").to_string(),
                    );
                }
                for dir in &shared {
                    if let Err(why) = berth_git::link_shared(&g, &main, &dst, dir) {
                        notes.push(tr!("共享目录没有链接：{why}", why = why));
                    }
                }
                Ok(notes)
            });
            Box::new(move |d: &mut Daemon| {
                let rt = d.wt.rt.entry(id.clone()).or_default();
                rt.busy = false;
                match result {
                    Ok(notes) => {
                        rt.notes = notes;
                        d.wt_approve_step(&id);
                    }
                    Err((_, why)) => d.wt_fail(&id, tr!("复制本地文件"), why),
                }
            })
        });
    }

    /// 这个 worktree 新建时要跑的仓库命令（按最近一次读到的 `berth.toml`）。
    fn new_commands(&self, w: &WorktreeState) -> Vec<RepoCommand> {
        let Some(conf) = self.wt.confs.get(&w.repo) else {
            return Vec::new();
        };
        let no_setup = self
            .wt
            .meta
            .get(&(w.repo.clone(), w.path.clone()))
            .is_some_and(|m| m.no_setup);
        conf.commands_for_new()
            .into_iter()
            .filter(|c| !(no_setup && c.kind == "setup"))
            .collect()
    }

    /// 这个仓库的 `clone_dirs`（按最近一次读到的 `berth.toml`）。
    fn clone_dirs(&self, repo: &str) -> Vec<String> {
        let conf = self.wt.confs.get(repo);
        conf.map(|c| c.clone_dirs.clone()).unwrap_or_default()
    }

    fn repo_id(&self, root: &str) -> String {
        self.state
            .repo(root)
            .map(|r| r.id.clone())
            .unwrap_or_default()
    }

    /// 第 6 步：重新读 `berth.toml`，仓库命令都批准了才往下走，否则停在这里等用户。
    fn wt_approve_step(&mut self, id: &str) {
        let Some(w) = self.state.worktree(id).cloned() else {
            return;
        };
        let id = id.to_string();
        self.scan_repo(
            PathBuf::from(&w.repo),
            Some(Box::new(move |d, r| match r {
                Ok(_) => d.wt_approve_checked(&id),
                Err((_, why)) => d.wt_fail(&id, tr!("读 berth.toml"), why),
            })),
        );
    }

    /// 刚读过 `berth.toml`：逐条核对批准记录。全部批准 → 把这份命令原文记下来，之后只执行它们。
    fn wt_approve_checked(&mut self, id: &str) {
        let Some(w) = self.state.worktree(id).cloned() else {
            return;
        };
        // 等扫描的这一会儿里新建已经结束了（用户点了「不运行」）：不再往下走。
        if self.stage_of(&w).is_empty() {
            return;
        }
        let cmds = self.new_commands(&w);
        let repo_id = self.repo_id(&w.repo);
        let mut pending = self.approvals().pending(&repo_id, &cmds);
        // 放手的工作区：仓库命令这一次不等批准就跑；不写进批准记录（别的 worktree、档位改回之后照样问）。
        if !pending.is_empty() && self.state.workspaces.level_of_worktree(id) >= 2 {
            pending.clear();
        }
        let waiting = !pending.is_empty();
        let rt = self.wt.rt.entry(id.to_string()).or_default();
        rt.pending = pending;
        if waiting {
            rt.run = None;
            // setup 已经跑完、只差默认 pane 的，批准之后不再重跑 setup。
            let stage = if self.stage_of(&w) == "tabs" {
                "tabs"
            } else {
                "approve"
            };
            return self.wt_stage(id, stage, step(tr!("等你批准仓库命令")));
        }
        rt.run = Some(cmds);
        self.wt_setup(id);
    }

    /// 元数据里记的那一步。`setup` 那一步记成 `setup:<准备 pane 的 id>`（重启后按 id 认回它）。
    fn raw_stage(&self, w: &WorktreeState) -> String {
        self.wt
            .meta
            .get(&(w.repo.clone(), w.path.clone()))
            .map(|m| m.stage.clone())
            .unwrap_or_default()
    }

    /// 新建停在哪一步：`copy` / `approve` / `setup` / `tabs`，空 = 没有在新建。
    fn stage_of(&self, w: &WorktreeState) -> String {
        let raw = self.raw_stage(w);
        raw.split(':').next().unwrap_or_default().to_string()
    }

    /// 是不是某个 worktree 正在跑的「准备」pane（daemon 重启过也认得）。
    pub(crate) fn is_setup_pane(&self, id: &str) -> bool {
        let mut all = self.state.worktrees();
        all.any(|w| self.setup_pane_of(w).is_some_and(|p| p == id))
    }

    /// 这个 worktree 里还在跑 setup 的 pane：登记过的；或者（daemon 重启后登记丢了）元数据里记着的
    /// 那个 pane 还在、还没退出。
    fn setup_pane_of(&self, w: &WorktreeState) -> Option<String> {
        if let Some((pane, _)) = self.wt.setup_panes.iter().find(|(_, v)| **v == w.id) {
            return Some(pane.clone());
        }
        let raw = self.raw_stage(w);
        let pane = raw.strip_prefix("setup:")?;
        self.state
            .pane(pane)
            .filter(|p| p.alive && p.exit_code.is_none())
            .map(|p| p.id.clone())
    }

    /// 核对过的命令清单；清单里任何一条现在不再是批准状态（批准被撤销了）就不给。
    fn approved_run(&mut self, w: &WorktreeState) -> Option<Vec<RepoCommand>> {
        let run = self.wt.rt.get(&w.id)?.run.clone()?;
        let repo_id = self.repo_id(&w.repo);
        self.approvals()
            .pending(&repo_id, &run)
            .is_empty()
            .then_some(run)
    }

    /// 在这个 worktree 里开一个 pane；返回它的 id。
    fn wt_pane(&mut self, w: &WorktreeState, argv: Vec<String>, title: &str) -> Option<String> {
        self.new_pane(
            0,
            0,
            NewPane {
                argv,
                worktree: w.id.clone(),
                title: title.into(),
                ..Default::default()
            },
        )
    }

    /// 第 6 步（已批准）：在「准备」pane 里跑 setup。只执行核对过的清单里的命令。
    fn wt_setup(&mut self, id: &str) {
        let Some(w) = self.state.worktree(id).cloned() else {
            return;
        };
        // 没有核对过的清单（daemon 重启过、批准被撤销）：回到审批那一步重新核对。
        let Some(run) = self.approved_run(&w) else {
            return self.wt_approve_step(id);
        };
        if self.setup_pane_of(&w).is_some() {
            return;
        }
        let setup: Vec<String> = run
            .iter()
            .filter(|c| c.kind == "setup")
            .map(|c| c.text.clone())
            .collect();
        // setup 已经跑完了（停在开默认 pane 那一步）就不再跑。
        if setup.is_empty() || self.stage_of(&w) == "tabs" {
            if self.wt_tabs(id) {
                self.wt_stage(id, "", None);
            }
            return;
        }
        self.wt_stage(id, "setup", step(tr!("运行 setup")));
        match self.wt_pane(&w, shell_argv(&setup), tr!("准备")) {
            Some(pane) => {
                // 记下是哪个 pane 在跑：daemon 重启后还能认出它（不会再起一个，它跑完后接着往下走）。
                let stage = format!("setup:{pane}");
                self.wt_meta_update(&w, |m| m.stage = stage);
                self.wt.setup_panes.insert(pane, id.to_string());
                let immediately = self
                    .wt
                    .confs
                    .get(&w.repo)
                    .is_some_and(|c| c.agent_start_immediately);
                if immediately {
                    self.wt_tabs(id);
                }
            }
            None => self.wt_fail(id, tr!("运行 setup"), tr!("「准备」pane 起不来").into()),
        }
    }

    /// 第 7 步：默认 pane（只开一次）。只执行核对过的清单里的命令；清单不可用时不开，返回 false。
    fn wt_tabs(&mut self, id: &str) -> bool {
        let Some(w) = self.state.worktree(id).cloned() else {
            return false;
        };
        if self.wt.rt.get(id).is_some_and(|r| r.tabs_opened) {
            return true;
        }
        let Some(run) = self.approved_run(&w) else {
            self.wt_fail(
                id,
                tr!("打开默认 pane"),
                tr!("仓库命令的批准变了：重试以重新核对").into(),
            );
            return false;
        };
        self.wt.rt.entry(id.to_string()).or_default().tabs_opened = true;
        for c in &run {
            if let Some(title) = c.kind.strip_prefix("tab:") {
                self.wt_pane(&w, shell_argv(std::slice::from_ref(&c.text)), title);
            }
        }
        true
    }

    /// 一个 pane 退出了：是「准备」pane 的话，setup 结束。
    pub(crate) fn wt_pane_exited(&mut self, pane: &str, code: i32) {
        let id = match self.wt.setup_panes.remove(pane) {
            Some(id) => id,
            // daemon 重启后登记丢了：按元数据里记的 pane id 认。
            None => {
                let Some(w) = self
                    .state
                    .pane(pane)
                    .and_then(|p| self.state.worktree(&p.worktree))
                    .cloned()
                else {
                    return;
                };
                if self.setup_pane_of(&w).as_deref() != Some(pane) {
                    return;
                }
                w.id
            }
        };
        if code == 0 {
            // setup 做完了：记下来（之后重试不再重跑它），再开默认 pane——清单不在了就先回去核对。
            self.wt_stage(&id, "tabs", step(tr!("打开默认 pane")));
            self.wt_setup(&id);
        } else {
            self.wt_fail(
                &id,
                tr!("运行 setup"),
                tr!(
                    "setup 失败（退出码 {code}），输出在「准备」pane 里",
                    code = code
                ),
            );
        }
    }

    /// 从停下的那一步继续。仓库命令总是回到审批那一步重新读文件、重新核对，不直接执行。
    fn wt_retry(&mut self, conn: u64, w: &WorktreeState) -> Result<WorktreeReply, Fail> {
        self.own_worktree_only(conn, w, tr!("只能重试自己所在的 worktree"))?;
        let running =
            self.wt.rt.get(&w.id).is_some_and(|r| r.busy) || self.setup_pane_of(w).is_some();
        if running {
            return Err(conflict(tr!("这一步还在进行中")));
        }
        let stage = self.stage_of(w);
        self.wt.rt.entry(w.id.clone()).or_default();
        match stage.as_str() {
            "copy" => self.wt_copy(&w.id),
            "approve" | "setup" | "tabs" => {
                self.wt_stage(&w.id, &stage, step(tr!("核对仓库命令")));
                self.wt_approve_step(&w.id);
            }
            _ => return Err(conflict(tr!("这个 worktree 没有要继续的步骤"))),
        }
        Ok(WorktreeReply {
            message: tr!("已继续").into(),
            worktree: self.state.worktree(&w.id).cloned().map(Box::new),
            ..Default::default()
        })
    }

    /// 不运行这次新建剩下的仓库命令（setup、默认 pane），结束新建（窗口审批卡片上的「不运行」）。
    fn wt_skip(&mut self, conn: u64, w: &WorktreeState) -> Result<WorktreeReply, Fail> {
        self.own_worktree_only(conn, w, tr!("只能操作自己所在的 worktree"))?;
        if self.setup_pane_of(w).is_some() {
            return Err(conflict(tr!("setup 还在跑：等它结束，或关掉「准备」pane")));
        }
        if !matches!(self.stage_of(w).as_str(), "approve" | "setup" | "tabs") {
            return Err(conflict(tr!("这个 worktree 没有等着运行的仓库命令")));
        }
        let rt = self.wt.rt.entry(w.id.clone()).or_default();
        rt.pending.clear();
        rt.run = None;
        self.wt_stage(&w.id, "", None);
        Ok(WorktreeReply {
            message: tr!("没有运行仓库命令").into(),
            worktree: self.state.worktree(&w.id).cloned().map(Box::new),
            ..Default::default()
        })
    }

    // ---- 审批（规格 5.6） ----

    /// 这个请求方能不能批准仓库命令：窗口；或用户自己在终端里敲的命令行。
    pub(crate) fn may_approve(&self, conn: u64) -> Result<(), Fail> {
        let app = matches!(
            self.conn_kinds.get(&conn),
            Some(ClientKind::App | ClientKind::Approver)
        );
        let env = std::env::var_os(APPROVE_WITHOUT_TTY).is_some();
        approve_decision(app, &self.caller(conn), env).map_err(conflict)
    }

    fn wt_approve(&mut self, conn: u64, req_id: u64, a: WorktreeApprove) {
        let allowed = self.may_approve(conn);
        self.with_repo(conn, req_id, a.repo.clone(), move |d, root| {
            let conf = d.wt.confs.get(&root).cloned().unwrap_or_default();
            let mut all = conf.commands_for_new();
            all.extend(conf.archive_commands());
            let repo_id = d.repo_id(&root);
            let pending = d.approvals().pending(&repo_id, &all);
            if a.list {
                let message = if pending.is_empty() {
                    tr!("没有等批准的命令").into()
                } else {
                    tr!("{pending_len} 条命令等批准", pending_len = pending.len())
                };
                return d.wt_reply(
                    conn,
                    req_id,
                    Ok(WorktreeReply {
                        message,
                        commands: pending.iter().map(proto_cmd).collect(),
                        ..Default::default()
                    }),
                );
            }
            if let Err(e) = allowed {
                return d.wt_reply(conn, req_id, Err(e));
            }
            if a.revoke {
                let r = d
                    .approvals()
                    .revoke(&repo_id)
                    .map(|()| WorktreeReply {
                        message: tr!("已撤销这个仓库的全部批准").into(),
                        ..Default::default()
                    })
                    .map_err(|e| (Reason::Internal, tr!("批准记录写不了：{e}", e = e)));
                return d.wt_reply(conn, req_id, r);
            }
            // 只批准请求里点名的那几条（用户看过的），而且它们现在仍然等批准：
            // 看过之后文件被改了的话，新的文字哈希不同，不会被顺带批准（审查 C3）。
            if a.hashes.is_empty() {
                return d.wt_reply(
                    conn,
                    req_id,
                    Err((
                        Reason::Invalid,
                        tr!("要给出批准哪几条命令（先列出来看一遍）").into(),
                    )),
                );
            }
            let chosen: Vec<RepoCommand> = pending
                .iter()
                .filter(|c| a.hashes.contains(&c.hash))
                .cloned()
                .collect();
            let changed = a.hashes.len().saturating_sub(chosen.len());
            if let Err(e) = d.approvals().approve(&repo_id, &chosen) {
                return d.wt_reply(
                    conn,
                    req_id,
                    Err((Reason::Internal, tr!("批准记录写不了：{e}", e = e))),
                );
            }
            let mut message = tr!("已批准 {chosen_len} 条命令", chosen_len = chosen.len());
            if changed > 0 {
                message.push_str(&tr!(
                    "；另有 {changed} 条已经变了或不再等批准，没有批准（重新列出来看）",
                    changed = changed
                ));
            }
            d.wt_reply(
                conn,
                req_id,
                Ok(WorktreeReply {
                    message,
                    commands: chosen.iter().map(proto_cmd).collect(),
                    ..Default::default()
                }),
            );
            // 停在「等批准」的 worktree 接着做（各自重新读文件、重新核对）。
            let waiting: Vec<String> = d
                .state
                .worktrees()
                .filter(|w| w.repo == root && !w.pending.is_empty())
                .map(|w| w.id.clone())
                .collect();
            for id in waiting {
                d.wt_approve_step(&id);
            }
        });
    }

    // ---- 工作区状态（规格 5.7） ----

    fn wt_set(&mut self, conn: u64, s: WorktreeSet) -> Result<WorktreeReply, Fail> {
        let w = self.resolve_worktree(&s.id)?;
        if let Some(st) = &s.status
            && !STATUSES.contains(&st.as_str())
        {
            return Err((
                Reason::Invalid,
                tr!("状态只能是 {v}", v = STATUSES.join(" / ")),
            ));
        }
        if s.comment
            .as_ref()
            .is_some_and(|c| c.chars().count() > MAX_COMMENT)
        {
            return Err((
                Reason::Invalid,
                tr!("备注最多 {MAX_COMMENT} 个字符", MAX_COMMENT = MAX_COMMENT),
            ));
        }
        self.own_worktree_only(conn, &w, tr!("只能设置自己所在的 worktree"))?;
        self.wt_meta_update(&w, |m| {
            if let Some(st) = s.status {
                m.status = st;
            }
            if let Some(c) = s.comment {
                m.comment = c;
            }
        });
        self.wt_touch(&w.id);
        Ok(WorktreeReply {
            message: tr!("已更新").into(),
            worktree: self.state.worktree(&w.id).cloned().map(Box::new),
            ..Default::default()
        })
    }

    // ---- 删除（规格 5.4） ----

    fn wt_remove(&mut self, conn: u64, req_id: u64, rm: WorktreeRemove) {
        let w = match self.resolve_worktree(&rm.id) {
            Ok(w) => w,
            Err(e) => return self.wt_reply(conn, req_id, Err(e)),
        };
        if w.main {
            return self.wt_reply(
                conn,
                req_id,
                Err((Reason::Invalid, tr!("主 checkout 不能删除").into())),
            );
        }
        if let Err(e) = self.own_worktree_only(conn, &w, tr!("不能删除别的 worktree")) {
            return self.wt_reply(conn, req_id, Err(e));
        }
        // 重新读一次 berth.toml：要跑的 archive 得是现在文件里的。
        let repo = w.repo.clone();
        self.with_repo(conn, req_id, repo, move |d, _| {
            d.wt_remove_checked(conn, req_id, w, rm)
        });
    }

    /// 删除前看一眼会丢什么（只读：不关 pane、不跑 archive、不删任何东西）。
    fn wt_remove_check(&mut self, conn: u64, req_id: u64, key: String) {
        let w = match self.resolve_worktree(&key) {
            Ok(w) => w,
            Err(e) => return self.wt_reply(conn, req_id, Err(e)),
        };
        if w.main {
            return self.wt_reply(
                conn,
                req_id,
                Err((Reason::Invalid, tr!("主 checkout 不能删除").into())),
            );
        }
        let repo = w.repo.clone();
        self.with_repo(conn, req_id, repo, move |d, _| {
            let conf = d.wt.confs.get(&w.repo).cloned().unwrap_or_default();
            let archive = conf.archive_commands();
            let repo_id = d.repo_id(&w.repo);
            let unapproved = d.approvals().pending(&repo_id, &archive).len();
            let panes: Vec<String> = d
                .state
                .panes()
                .filter(|p| p.worktree == w.id)
                .map(|p| p.id.clone())
                .collect();
            let manifest = copied_path(&d.paths.data_dir, &w.id);
            let clone_dirs = d.clone_dirs(&w.repo);
            d.off_thread(move |git| {
                let (main, path) = (PathBuf::from(&w.repo), PathBuf::from(&w.path));
                let result = git.and_then(|g| {
                    let mut reply = WorktreeReply {
                        commands: archive.iter().map(proto_cmd).collect(),
                        unapproved: u32::try_from(unapproved).unwrap_or(u32::MAX),
                        panes,
                        ..Default::default()
                    };
                    if !w.branch.is_empty() {
                        let into = berth_git::default_branch(&g, &main);
                        reply.merged =
                            berth_git::is_merged(&g, &main, &w.branch, &into).unwrap_or(false);
                    }
                    // 目录已经不在了：没有文件可丢。
                    if path.is_dir() {
                        reply.dirty = berth_git::dirty_files(&g, &path, 20).map_err(git_fail)?;
                        let copied = load_copied(&manifest);
                        reply.local = berth_git::changed_local_files(
                            &g,
                            &main,
                            &path,
                            copied.as_ref(),
                            20,
                            &clone_dirs,
                        )
                        .map_err(git_fail)?;
                    }
                    Ok(reply)
                });
                Box::new(move |d: &mut Daemon| d.wt_reply(conn, req_id, result))
            });
        });
    }

    fn wt_remove_checked(&mut self, conn: u64, req_id: u64, w: WorktreeState, rm: WorktreeRemove) {
        let conf = self.wt.confs.get(&w.repo).cloned().unwrap_or_default();
        let archive = conf.archive_commands();
        let repo_id = self.repo_id(&w.repo);
        let approved = self.approvals().pending(&repo_id, &archive).is_empty();
        if !archive.is_empty() && !approved && !rm.force {
            return self.wt_reply(
                conn,
                req_id,
                Err(conflict(tr!(
                    "archive 命令还没批准：先 `berth worktree approve`，或用 --force 跳过它"
                ))),
            );
        }
        // 窗口里确认过的强制删除：没批准的 archive 比用户看到的多了，就不按那次确认跳过它们。
        let unapproved = self.approvals().pending(&repo_id, &archive).len();
        if rm.confirmed && rm.force && unapproved > rm.seen_unapproved as usize {
            return self.wt_reply(
                conn,
                req_id,
                Err(conflict(tr!(
                    "确认之后 archive 命令变了（有新的没批准的命令）：重新看一遍再删"
                ))),
            );
        }
        // 只执行刚核对过批准记录的那几条原文；没批准（且 --force）就不跑。
        let cmds: Vec<String> = if approved {
            archive.iter().map(|c| c.text.clone()).collect()
        } else {
            Vec::new()
        };
        if !self.wt.removing.insert(w.id.clone()) {
            return self.wt_reply(conn, req_id, Err(conflict(tr!("这个 worktree 正在删除"))));
        }
        let wt = w.clone();
        let manifest = copied_path(&self.paths.data_dir, &w.id);
        let clone_dirs = self.clone_dirs(&w.repo);
        self.off_thread(move |git| {
            let (main, path) = (PathBuf::from(&wt.repo), PathBuf::from(&wt.path));
            let result = git.and_then(|g| {
                // 目录已经不在了（被手动删掉）：没有什么可检查、可收尾的，只是清掉 git 的登记。
                if !path.is_dir() {
                    return Ok(String::new());
                }
                // 窗口里确认过的强制 / 放弃：现在会丢的文件里有用户当时没看到的，就拒绝（审查 I3）。
                if rm.confirmed && (rm.force || rm.discard_local) {
                    let mut unseen: Vec<String> = Vec::new();
                    if rm.force {
                        unseen.extend(
                            berth_git::dirty_files(&g, &path, 20)
                                .map_err(git_fail)?
                                .into_iter()
                                .filter(|f| !rm.seen_dirty.contains(f)),
                        );
                    }
                    let copied = load_copied(&manifest);
                    unseen.extend(
                        berth_git::changed_local_files(&g, &main, &path, copied.as_ref(), 20, &clone_dirs)
                            .map_err(git_fail)?
                            .into_iter()
                            .filter(|f| !rm.seen_local.contains(f)),
                    );
                    if !unseen.is_empty() {
                        return Err(conflict(tr!("确认之后又有新的改动，没有删除（重新看一遍再删）：\n  {v}", v = unseen.join("\n  "))));
                    }
                }
                // 先做只读的检查：会被拒绝的删除，不该先让 archive 的副作用发生（审查 I6）。
                if !rm.force {
                    let dirty = berth_git::dirty_files(&g, &path, 20).map_err(git_fail)?;
                    if !dirty.is_empty() {
                        return Err(conflict(tr!("有未提交的改动或未跟踪的文件，没有删除（--force 照删）：\n  {v}", v = dirty.join("\n  "))));
                    }
                }
                // 被 git 忽略的本地文件（.env 之类）git 不会拦：在这个 worktree 里改过的、新加的
                // 要先让用户知道。和复制过来时的内容比；没有复制清单就和主 checkout 现在的比。
                if !rm.force && !rm.discard_local {
                    let copied = load_copied(&manifest);
                    let local =
                        berth_git::changed_local_files(&g, &main, &path, copied.as_ref(), 20, &clone_dirs)
                            .map_err(git_fail)?;
                    if !local.is_empty() {
                        return Err(conflict(tr!("这些本地文件（被 git 忽略）在这个 worktree 里改过或是新加的，删除会丢掉它们（--discard-local 放弃它们）：\n  {v}", v = local.join("\n  "))));
                    }
                }
                let mut output = String::new();
                if !cmds.is_empty() {
                    let (ok, out) = run_shell(&cmds, &path, ARCHIVE_TIMEOUT);
                    if !ok && !rm.force {
                        return Err(conflict(tr!("archive 失败，没有删除（--force 跳过）：\n{out}", out = out)));
                    }
                    output = out;
                }
                Ok(output)
            });
            Box::new(move |d: &mut Daemon| match result {
                Err(e) => d.wt_remove_done(conn, req_id, &wt.id, Err(e)),
                Ok(output) => {
                    // 正在跑的 setup 不用再接着往下走了。
                    d.wt.setup_panes.retain(|_, v| *v != wt.id);
                    let panes: Vec<String> = d
                        .state
                        .panes()
                        // 关掉、等着恢复的也一起结束：目录要没了（S5d）。
                        .chain(d.closed.values().map(|c| &c.rec))
                        .filter(|p| p.worktree == wt.id)
                        .map(|p| p.id.clone())
                        .collect();
                    for p in panes {
                        d.close_pane_now(&p, Duration::from_secs(2));
                    }
                    d.wt_remove_wait(
                        conn,
                        req_id,
                        wt,
                        rm,
                        Instant::now() + PANE_CLOSE_WAIT,
                        output,
                    );
                }
            })
        });
    }

    /// 删除结束（成功或被拒）：解除「正在删除」，回复请求方。
    fn wt_remove_done(&mut self, conn: u64, req_id: u64, id: &str, r: Result<WorktreeReply, Fail>) {
        self.wt.removing.remove(id);
        // 删掉了：它的放手程度不留给之后同一路径新建的 worktree（id 按仓库与路径算，会一样）。
        if r.is_ok() && self.state.workspaces.level_of_worktree(id) != 0 {
            let ws = format!("wt:{id}");
            if self.state.workspaces.set_level(&ws, 0).is_ok() {
                let change = self.state.workspaces_changed(vec![ws]);
                self.commit(change);
            }
        }
        self.wt_reply(conn, req_id, r);
    }

    /// 等这个 worktree 的 pane 都退出（或到时间），再真正删除。
    fn wt_remove_wait(
        &mut self,
        conn: u64,
        req_id: u64,
        w: WorktreeState,
        rm: WorktreeRemove,
        deadline: Instant,
        output: String,
    ) {
        let closed = self.closed.values().map(|c| &c.rec);
        let busy = self.state.panes().chain(closed).any(|p| p.worktree == w.id);
        if busy && Instant::now() < deadline {
            let tx = self.tx.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(200)).await;
                let _ = tx.send(ToDaemon::Continue(Box::new(move |d: &mut Daemon| {
                    d.wt_remove_wait(conn, req_id, w, rm, deadline, output);
                })));
            });
            return;
        }
        if busy && !rm.force {
            return self.wt_remove_done(
                conn,
                req_id,
                &w.id,
                Err(conflict(tr!(
                    "这个 worktree 的 pane 还没退出，没有删除（再试一次，或用 --force）"
                ))),
            );
        }
        let manifest = copied_path(&self.paths.data_dir, &w.id);
        self.git_call(move |engine| {
            let (main, path) = (PathBuf::from(&w.repo), PathBuf::from(&w.path));
            // 影子仓库要在删除之前定位（目录没了就找不到了），删除成功之后才清（审查 I3）。
            let shadow = engine.shadow(&path).ok();
            // 目录已经不在了：git 要 --force 才肯去掉这条登记。
            let force = rm.force || !path.is_dir();
            let result = with_git(engine, |g| {
                berth_git::remove_worktree(g, &main, &path, force).map_err(git_fail)?;
                let (mut note, mut warning) = (String::new(), String::new());
                if !w.branch.is_empty() && (rm.delete_branch || rm.force_delete_branch) {
                    match berth_git::delete_branch(g, &main, &w.branch, rm.force_delete_branch) {
                        Ok(()) => note = tr!("，分支 {branch} 也删了", branch = w.branch),
                        Err(e) => {
                            warning = tr!(
                                "worktree 删了，但分支 {branch} 没删：{v}",
                                branch = w.branch,
                                v = git_fail(e).1
                            );
                            note = tr!("；分支 {branch} 没删", branch = w.branch);
                        }
                    }
                }
                let s = scan(g, &main)?;
                Ok((s, note, warning))
            });
            if result.is_ok() {
                if let Some(s) = &shadow {
                    engine.forget_shadow(s);
                }
                let _ = std::fs::remove_file(&manifest);
            }
            Box::new(move |d: &mut Daemon| match result {
                Err(e) => d.wt_remove_done(conn, req_id, &w.id, Err(e)),
                Ok((s, note, warning)) => {
                    d.apply_scan(s);
                    d.wt_remove_done(
                        conn,
                        req_id,
                        &w.id,
                        Ok(WorktreeReply {
                            message: tr!("已删除 {path}{note}", path = w.path, note = note),
                            output,
                            warning,
                            ..Default::default()
                        }),
                    );
                }
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wt(id: &str, repo: &str, path: &str, branch: &str) -> WorktreeState {
        WorktreeState {
            id: id.into(),
            repo: repo.into(),
            path: path.into(),
            branch: branch.into(),
            ..Default::default()
        }
    }

    // 这两个用例用 `/r` 这样的路径：Windows 上它们不算绝对路径。
    #[cfg(unix)]
    #[test]
    fn owner_is_the_longest_prefix() {
        let all = [
            wt("a", "/r", "/r", "main"),
            wt("b", "/r", "/r.worktrees/x", "x"),
            wt("c", "/r", "/r/nested", "n"),
        ];
        assert_eq!(owner_of(Path::new("/r/src"), all.iter()).unwrap().id, "a");
        assert_eq!(
            owner_of(Path::new("/r/nested/src"), all.iter()).unwrap().id,
            "c"
        );
        assert_eq!(
            owner_of(Path::new("/r.worktrees/x"), all.iter())
                .unwrap()
                .id,
            "b"
        );
        assert!(owner_of(Path::new("/elsewhere"), all.iter()).is_none());
        // 名字有相同前缀的目录不算在里面
        assert!(owner_of(Path::new("/r.worktrees/xy"), all.iter()).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn resolve_by_path() {
        let all = [
            wt("a", "/r", "/r", "main"),
            wt("b", "/r", "/r.worktrees/x", "x"),
        ];
        assert_eq!(resolve("/r.worktrees/x", None, all.iter()).unwrap().id, "b");
        assert_eq!(
            resolve("/r.worktrees/x/src", None, all.iter()).unwrap().id,
            "b"
        );
        assert_eq!(
            resolve("/nowhere", None, all.iter()).unwrap_err().0,
            Reason::NotFound
        );
    }

    #[test]
    fn resolve_by_id_or_branch() {
        let all = [
            wt("a", "/r", "/r", "main"),
            wt("b", "/r", "/r.worktrees/x", "x"),
            wt("c", "/q", "/q.worktrees/x", "x"),
        ];
        assert_eq!(resolve("b", None, all.iter()).unwrap().id, "b");
        assert_eq!(resolve("main", None, all.iter()).unwrap().id, "a");
        // 两个仓库都有叫 x 的：要限定仓库
        assert_eq!(
            resolve("x", None, all.iter()).unwrap_err().0,
            Reason::Invalid
        );
        assert_eq!(resolve("x", Some("/q"), all.iter()).unwrap().id, "c");
        assert_eq!(
            resolve("nope", None, all.iter()).unwrap_err().0,
            Reason::NotFound
        );
        assert_eq!(
            resolve("", None, all.iter()).unwrap_err().0,
            Reason::Invalid
        );
    }

    #[test]
    fn state_reflects_meta_and_interrupted_creation() {
        let w = ScanWt {
            id: "i".into(),
            path: "/p".into(),
            branch: "b".into(),
            head: "h".into(),
            main: false,
        };
        let s = to_state("/r", &w, None, None);
        assert_eq!((s.status.as_str(), s.by_berth), ("todo", false));
        assert!(s.progress.is_none());
        let meta = WorktreeMeta {
            status: "in-review".into(),
            comment: "c".into(),
            by_berth: true,
            created_ms: 1,
            stage: "copy".into(),
            no_setup: false,
        };
        // 有运行时状态：照它的进度
        let rt = WtRt {
            progress: step("复制本地文件"),
            pending: vec![RepoCommand::new("setup", "make")],
            notes: vec!["n".into()],
            ..Default::default()
        };
        let s = to_state("/r", &w, Some(&meta), Some(&rt));
        assert_eq!(s.status, "in-review");
        assert_eq!(s.progress.unwrap().error, "");
        assert_eq!(s.pending[0].text, "make");
        assert_eq!(s.notes, ["n"]);
        // 没有运行时状态而新建没做完：daemon 重启过
        let s = to_state("/r", &w, Some(&meta), None);
        assert!(s.progress.unwrap().error.contains("被打断"));
    }

    #[cfg(unix)]
    #[test]
    fn shell_runs_in_order_and_reports_failure() {
        let dir = std::env::temp_dir();
        let (ok, out) = run_shell(
            &["echo one".into(), "echo two".into()],
            &dir,
            Duration::from_secs(10),
        );
        assert!(ok);
        assert_eq!(out, "one\ntwo\n");
        let (ok, out) = run_shell(
            &["echo a".into(), "false".into(), "echo never".into()],
            &dir,
            Duration::from_secs(10),
        );
        assert!(!ok);
        assert!(!out.contains("never"));
        let (ok, out) = run_shell(&["sleep 5".into()], &dir, Duration::from_millis(200));
        assert!(!ok);
        assert!(out.contains("超时"));
    }

    #[cfg(unix)]
    #[test]
    fn shell_does_not_wait_for_background_children() {
        // 审查 I5：留在后台的子进程占着输出管道，不能让这里一直等。
        let started = Instant::now();
        let (ok, out) = run_shell(
            &["echo started".into(), "sleep 20 &".into()],
            &std::env::temp_dir(),
            Duration::from_secs(10),
        );
        assert!(ok);
        assert!(out.contains("started"));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        // 超时：连同它起的子进程一起结束
        let marker = std::env::temp_dir().join(format!("berth-kill-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let (ok, _) = run_shell(
            &[format!(
                "(sleep 2; touch '{}') & sleep 30",
                marker.display()
            )],
            &std::env::temp_dir(),
            Duration::from_millis(300),
        );
        assert!(!ok);
        std::thread::sleep(Duration::from_millis(2500));
        assert!(!marker.exists(), "the background child was killed too");
    }
}

#[cfg(test)]
mod approve_tests {
    use super::*;

    #[test]
    fn a_window_inside_a_pane_cannot_approve() {
        // 自称窗口、其实在 pane 里（agent 冒充窗口）：不许批。
        assert!(approve_decision(true, &Caller::Pane("p1".into()), false).is_err());
        assert!(
            approve_decision(true, &Caller::Detached, false).is_ok(),
            "the real window"
        );
        assert!(approve_decision(false, &Caller::Terminal, false).is_ok());
        assert!(approve_decision(false, &Caller::Detached, false).is_err());
        assert!(approve_decision(false, &Caller::Detached, true).is_ok());
        // 查不到请求方（连上之后就退出了的进程）：谁也不信，自称窗口也不行。
        assert!(approve_decision(true, &Caller::Unknown, true).is_err());
    }

    /// 回答 Feed：没有终端的进程（`setsid` 脱离了 pane 的 agent）和批准仓库命令一样不许答；
    /// 窗口、用户终端、别的 pane 可以（pane 的细则由 daemon 接着判断）。
    #[test]
    fn a_detached_process_cannot_answer_feed() {
        assert!(answer_gate(false, &Caller::Detached, false).is_err());
        assert_eq!(answer_gate(true, &Caller::Detached, false), Ok(None));
        assert_eq!(answer_gate(false, &Caller::Detached, true), Ok(None));
        assert_eq!(answer_gate(false, &Caller::Terminal, false), Ok(None));
        assert_eq!(
            answer_gate(false, &Caller::Pane("p2".into()), false),
            Ok(Some("p2".into()))
        );
        assert!(answer_gate(true, &Caller::Unknown, true).is_err());
    }
}
