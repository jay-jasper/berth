//! 找 git、统一的调用环境与错误。

use berth_i18n::tr;
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// 支持的最低 git 版本（`--pathspec-from-file`、`rev-list --missing` 等都在这之前就有）。
pub const MIN_VERSION: (u32, u32) = (2, 30);

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    /// 没有 git，或版本太旧。
    #[error("git 不可用：{0}")]
    Unavailable(String),
    #[error("不在 git 仓库里")]
    NotARepo,
    #[error("{cmd} 失败（{code:?}）：{stderr}")]
    Failed {
        cmd: String,
        code: Option<i32>,
        stderr: String,
    },
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// 一个可用的 git。
#[derive(Clone, Debug)]
pub struct Git {
    exe: PathBuf,
    version: (u32, u32),
    /// 每次调用额外设置的环境变量（测试用它隔离全局配置）。
    env: Vec<(OsString, OsString)>,
}

/// Windows 上 `canonicalize` 给的 `\\?\` 前缀 git 不认：去掉。
pub(crate) fn plain(p: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\")
            && !rest.starts_with("UNC")
        {
            return PathBuf::from(rest);
        }
    }
    p.to_path_buf()
}

fn parse_version(out: &str) -> Option<(u32, u32)> {
    // `git version 2.56.0` / `git version 2.47.1.windows.2`
    let v = out.trim().strip_prefix("git version ")?;
    let mut parts = v.split('.');
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

impl Git {
    /// `BERTH_GIT_EXE`，否则 `PATH` 里的 `git`。
    pub fn probe() -> Result<Git, GitError> {
        let exe = std::env::var_os("BERTH_GIT_EXE")
            .filter(|v| !v.is_empty())
            .map_or_else(|| PathBuf::from("git"), PathBuf::from);
        Git::probe_at(&exe)
    }

    pub fn probe_at(exe: &Path) -> Result<Git, GitError> {
        let out = Command::new(exe)
            .arg("version")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| GitError::Unavailable(format!("{}: {e}", exe.display())))?;
        let text = String::from_utf8_lossy(&out.stdout);
        let version = parse_version(&text).ok_or_else(|| {
            GitError::Unavailable(tr!("看不懂的版本：{trim}", trim = text.trim()))
        })?;
        if version < MIN_VERSION {
            return Err(GitError::Unavailable(tr!(
                "git {v}.{v2} 太旧，需要 {v3}.{v4} 以上",
                v = version.0,
                v2 = version.1,
                v3 = MIN_VERSION.0,
                v4 = MIN_VERSION.1
            )));
        }
        Ok(Git {
            exe: exe.to_path_buf(),
            version,
            env: Vec::new(),
        })
    }

    pub fn version(&self) -> (u32, u32) {
        self.version
    }

    /// 之后每次调用都带上这个环境变量。
    pub fn with_env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Git {
        self.env.push((key.into(), value.into()));
        self
    }

    pub(crate) fn has_env(&self, key: &str) -> bool {
        self.env.iter().any(|(k, _)| k == key)
    }

    /// 一个干净环境的 git 调用：清掉继承来的 `GIT_*`（配置位置的几个除外），不提示、不抢锁。
    pub(crate) fn command(&self) -> Command {
        let mut c = Command::new(&self.exe);
        for (k, _) in std::env::vars_os() {
            let name = k.to_string_lossy();
            if name.starts_with("GIT_") && !name.starts_with("GIT_CONFIG_") {
                c.env_remove(&k);
            }
        }
        c.env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ADVICE", "0")
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null());
        c
    }
}

fn describe(c: &Command) -> String {
    let args: Vec<String> = c
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    format!("git {}", args.join(" "))
}

/// 跑完并返回 stdout；非零退出是 `Failed`。
pub(crate) fn run(mut c: Command) -> Result<Vec<u8>, GitError> {
    let out = c.output()?;
    if !out.status.success() {
        return Err(GitError::Failed {
            cmd: describe(&c),
            code: out.status.code(),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    Ok(out.stdout)
}

/// 同上，最多读 `max` 字节、最多等 `patience`：到了就结束它。第二个值：没读完。
pub(crate) fn run_bounded(
    mut c: Command,
    max: usize,
    patience: std::time::Duration,
) -> Result<(Vec<u8>, bool), GitError> {
    use std::io::Read;
    c.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = c.spawn()?;
    let out = child.stdout.take().expect("piped stdout");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let read = out.take(max as u64).read_to_end(&mut bytes);
        let _ = tx.send(read.map(|_| bytes));
    });
    let failed = |c: &Command, code, why: &str| GitError::Failed {
        cmd: describe(c),
        code,
        stderr: why.into(),
    };
    let Ok(read) = rx.recv_timeout(patience) else {
        let _ = child.kill();
        // 卡在内核里的杀不掉：不等它。
        std::thread::spawn(move || child.wait());
        return Err(failed(&c, None, tr!("太久没有结果")));
    };
    let bytes = read?;
    if bytes.len() >= max {
        let _ = child.kill();
        let _ = child.wait();
        return Ok((bytes, true));
    }
    let status = child.wait()?;
    match status.success() {
        true => Ok((bytes, false)),
        false => Err(failed(&c, status.code(), "")),
    }
}

/// 同上，把 `input` 写进 stdin。
pub(crate) fn run_stdin(mut c: Command, input: &[u8]) -> Result<Vec<u8>, GitError> {
    c.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn()?;
    // 先写完再读：输入都很小（路径列表），输出由 wait_with_output 读。
    let mut stdin = child.stdin.take().expect("piped stdin");
    let data = input.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&data);
    });
    let out = child.wait_with_output()?;
    let _ = writer.join();
    if !out.status.success() {
        return Err(GitError::Failed {
            cmd: describe(&c),
            code: out.status.code(),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    Ok(out.stdout)
}

/// 输出当成一行文本（去掉结尾的换行）。
pub(crate) fn line(out: Vec<u8>) -> String {
    String::from_utf8_lossy(&out).trim_end().to_string()
}

/// `git hash-object --stdin` 的前 16 个十六进制字符：给路径起一个稳定的短名字。
pub(crate) fn hash16(git: &Git, text: &OsStr) -> Result<String, GitError> {
    let mut c = git.command();
    c.args(["hash-object", "--stdin"]);
    let out = line(run_stdin(c, text.as_encoded_bytes())?);
    Ok(out.chars().take(16).collect())
}
