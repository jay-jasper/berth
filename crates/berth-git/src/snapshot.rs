//! 工作区快照与捕获集（规格 5.2、5.3）。

use berth_i18n::tr;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::cmd::{GitError, line, plain, run, run_stdin};
use crate::shadow::Shadow;

/// 超过这个大小的文件不捕获。
pub const MAX_FILE: u64 = 1024 * 1024;

/// 密钥类文件的模式（gitignore 语法，任意目录下都匹配）。
pub const SECRET_PATTERNS: [&str; 8] = [
    ".env",
    ".env.*",
    "*.pem",
    "*.key",
    "id_rsa*",
    "id_ed25519*",
    "*.p12",
    "*.pfx",
];

/// 文件没进快照的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reason {
    Secret,
    TooLarge,
    NestedRepo,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Reason::Secret => "secret",
            Reason::TooLarge => "too_large",
            Reason::NestedRepo => "nested_repo",
        }
    }

    pub fn from_name(s: &str) -> Option<Reason> {
        [Reason::Secret, Reason::TooLarge, Reason::NestedRepo]
            .into_iter()
            .find(|r| r.as_str() == s)
    }
}

/// 一个没被捕获的路径：不在快照里、不在 diff 里，只列出来。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Uncaptured {
    /// 相对工作区根，用 `/`。
    pub path: String,
    pub reason: Reason,
    pub size: u64,
}

/// 一张快照：影子仓库里的一个 commit（没有 parent）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub commit: String,
    pub tree: String,
    pub uncaptured: Vec<Uncaptured>,
}

/// git 给的路径（`-z` 输出的一段，原始字节）。
type RawPath = Vec<u8>;

fn split_z(out: &[u8]) -> impl Iterator<Item = RawPath> + '_ {
    out.split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .map(<[u8]>::to_vec)
}

#[cfg(unix)]
fn to_path(raw: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(std::ffi::OsStr::from_bytes(raw))
}

#[cfg(not(unix))]
fn to_path(raw: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(raw).into_owned())
}

/// 捕获的配置（S3c：`berth.toml` 的 `[capture]`）：追加的密钥模式与单文件上限。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capture {
    /// 追加到 `SECRET_PATTERNS` 的模式（同样只支持 `*后缀`、`前缀*`、全名，不分大小写）。
    pub extra_secret_patterns: Vec<String>,
    /// 单文件上限（字节）。
    pub max_file: u64,
}

impl Default for Capture {
    fn default() -> Self {
        Capture {
            extra_secret_patterns: Vec::new(),
            max_file: MAX_FILE,
        }
    }
}

fn matches(name: &[u8], pat: &str) -> bool {
    let pat = pat.to_ascii_lowercase();
    let pat = pat.as_bytes();
    match (pat.first(), pat.last()) {
        (Some(b'*'), _) => name.ends_with(&pat[1..]),
        (_, Some(b'*')) => name.starts_with(&pat[..pat.len() - 1]),
        _ => name == pat,
    }
}

/// 路径的任何一段（目录名或文件名）匹配 `SECRET_PATTERNS` 或追加的模式，不分大小写。
/// 在这里判定而不靠 git 的忽略规则：工作区 `.gitignore` 里的 `!` 规则会压过排除文件（审查 C2）。
fn is_secret(raw: &[u8], extra: &[String]) -> bool {
    raw.split(|b| *b == b'/').any(|seg| {
        let name = seg.to_ascii_lowercase();
        SECRET_PATTERNS.iter().any(|pat| matches(&name, pat))
            || extra
                .iter()
                .any(|pat| !pat.is_empty() && matches(&name, pat))
    })
}

/// 路径规格文件（NUL 分隔）：每个路径前加 `prefix`（pathspec magic）。
fn pathspecs<'a>(prefix: &str, paths: impl Iterator<Item = &'a RawPath>) -> Vec<u8> {
    let mut out = Vec::new();
    for p in paths {
        out.extend_from_slice(prefix.as_bytes());
        out.extend_from_slice(p);
        out.push(0);
    }
    out
}

/// 同一个影子仓库的快照串行（专用 index 与对象库都不能并发写）。
pub(crate) struct Lock(PathBuf);

impl Lock {
    pub(crate) fn take(dir: &Path) -> Result<Lock, GitError> {
        let path = dir.join("snapshot.lock");
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(_) => return Ok(Lock(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    // 持有者崩溃留下的锁：放了很久的直接清掉。
                    let stale = std::fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| SystemTime::now().duration_since(t).ok())
                        .is_some_and(|age| age > Duration::from_secs(120));
                    if stale {
                        let _ = std::fs::remove_file(&path);
                        continue;
                    }
                    if Instant::now() >= deadline {
                        return Err(GitError::Failed {
                            cmd: "snapshot lock".into(),
                            code: None,
                            stderr: tr!("另一个快照一直没结束").into(),
                        });
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
                Err(e) => return Err(e.into()),
            }
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn write_if_changed(path: &Path, content: &str) -> std::io::Result<()> {
    if std::fs::read_to_string(path).ok().as_deref() != Some(content) {
        std::fs::write(path, content)?;
    }
    Ok(())
}

impl Shadow {
    /// 换一套捕获配置（S3c）。
    pub fn with_capture(mut self, c: Capture) -> Shadow {
        self.capture = c;
        self
    }

    pub fn set_capture(&mut self, c: Capture) {
        self.capture = c;
    }

    /// 用户自己的排除规则里 git 在我们的调用方式下读不到的部分：仓库的 `info/exclude` 与全局 excludes 文件。
    fn user_excludes(&self) -> String {
        let mut text = String::new();
        if let Ok(t) = std::fs::read_to_string(self.wt.common_dir.join("info").join("exclude")) {
            text.push_str(&t);
            text.push('\n');
        }
        let mut c = self.git.command();
        c.args(["config", "--global", "--get", "--path", "core.excludesFile"]);
        let global = run(c)
            .ok()
            .map(line)
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                let base = std::env::var_os("XDG_CONFIG_HOME")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .or_else(|| {
                        std::env::var_os("HOME")
                            .or_else(|| std::env::var_os("USERPROFILE"))
                            .map(|h| PathBuf::from(h).join(".config"))
                    })?;
                Some(base.join("git").join("ignore"))
            });
        // 测试隔离全局配置时（GIT_CONFIG_GLOBAL 指向空文件）也不读默认位置。
        let isolated = self.git_env_has("GIT_CONFIG_GLOBAL");
        if let Some(g) = global
            && !isolated
            && let Ok(t) = std::fs::read_to_string(g)
        {
            text.push_str(&t);
            text.push('\n');
        }
        text
    }

    /// `ls-files` 的一种列法（`-z`）；`excludes` 换掉默认的排除文件。
    fn ls(&self, excludes: Option<&Path>, args: &[&str]) -> Result<Vec<RawPath>, GitError> {
        let mut c = self.shadow();
        if let Some(e) = excludes {
            c.arg("-c")
                .arg(format!("core.excludesFile={}", e.display()));
        }
        c.arg("ls-files").arg("-z").args(args);
        Ok(split_z(&run(c)?).collect())
    }

    fn size_of(&self, raw: &[u8]) -> u64 {
        std::fs::symlink_metadata(self.wt.root.join(to_path(raw)))
            .ok()
            .filter(std::fs::Metadata::is_file)
            .map_or(0, |m| m.len())
    }

    /// 拍一张快照；`message` 原样作为 commit message。
    pub fn snapshot(&self, message: &str) -> Result<Snapshot, GitError> {
        let _lock = Lock::take(&self.dir)?;
        let (tree, uncaptured) = self.stage_locked()?;
        let commit = self.commit_tree(&tree, message)?;
        Ok(Snapshot {
            commit,
            tree,
            uncaptured,
        })
    }

    /// 给一个 tree 建一个没有 parent 的 commit。message 走 stdin（Windows 的命令行有长度上限）。
    pub(crate) fn commit_tree(&self, tree: &str, message: &str) -> Result<String, GitError> {
        let mut c = self.shadow();
        c.env("GIT_AUTHOR_NAME", "Berth")
            .env("GIT_AUTHOR_EMAIL", "berth@localhost")
            .env("GIT_COMMITTER_NAME", "Berth")
            .env("GIT_COMMITTER_EMAIL", "berth@localhost")
            .args(["commit-tree", tree, "-F", "-"]);
        Ok(line(run_stdin(c, message.as_bytes())?))
    }

    /// 把工作区当前的捕获集写成一个 tree；返回 tree 与没捕获的路径。调用方必须持有 `Lock`。
    /// 专用 index 引用的对象丢了（用户的 gc 删掉了经 alternates 引用的对象）时，丢掉 index 重来一次。
    pub(crate) fn stage_locked(&self) -> Result<(String, Vec<Uncaptured>), GitError> {
        // 持锁之后还在的 index 锁一定是上次崩溃留下的：只有持锁者才写专用 index。
        let _ = std::fs::remove_file(format!("{}.lock", self.index_file().display()));
        match self.stage_once() {
            Err(GitError::Failed { .. }) => {
                let _ = std::fs::remove_file(self.index_file());
                self.stage_once()
            }
            other => other,
        }
    }

    fn stage_once(&self) -> Result<(String, Vec<Uncaptured>), GitError> {
        // 1. 排除文件：用户的规则（base）与再加上密钥模式的（默认使用，多一道防线）。
        let base_text = self.user_excludes();
        let secrets_text: String = SECRET_PATTERNS
            .iter()
            .copied()
            .chain(
                self.capture
                    .extra_secret_patterns
                    .iter()
                    .map(String::as_str),
            )
            .map(|p| format!("{p}\n"))
            .collect();
        let base_file = plain(&self.dir.join(format!("excludes-base-{}", self.wt.tree_key)));
        write_if_changed(&base_file, &base_text)?;
        write_if_changed(&self.excludes_file(), &format!("{base_text}{secrets_text}"))?;

        // 2. 未跟踪（相对专用 index）且没被用户的规则忽略的：以 `/` 结尾的是嵌套仓库（git 不进入）。
        let mut nested: BTreeSet<RawPath> = BTreeSet::new();
        let mut untracked: Vec<RawPath> = Vec::new();
        for p in self.ls(Some(&base_file), &["-o", "--exclude-standard"])? {
            if p.last() == Some(&b'/') {
                nested.insert(p[..p.len() - 1].to_vec());
            } else {
                untracked.push(p);
            }
        }
        // 3. 用户已跟踪但被忽略的（`git add -f` 进去的）：要强制加，否则会被报成删除。
        //    其中的 gitlink（子模块）当嵌套仓库；已经不在工作区里的不加。
        let mut c = self.user();
        c.args(["ls-files", "-z", "-s", "-c", "-i", "--exclude-standard"]);
        let mut forced: Vec<RawPath> = Vec::new();
        for rec in split_z(&run(c)?) {
            // `<mode> <sha> <stage>\t<path>`
            let Some(tab) = rec.iter().position(|b| *b == b'\t') else {
                continue;
            };
            let path = rec[tab + 1..].to_vec();
            if rec.starts_with(b"160000") {
                nested.insert(path);
            } else if std::fs::symlink_metadata(self.wt.root.join(to_path(&path))).is_ok() {
                forced.push(path);
            }
        }
        // 4. 密钥：在所有候选路径（未跟踪的、强制的、专用 index 里已有的）上自己判定。
        let cached = self.ls(None, &["-c"])?;
        let secrets: BTreeSet<RawPath> = untracked
            .iter()
            .chain(&forced)
            .chain(&cached)
            .filter(|p| is_secret(p, &self.capture.extra_secret_patterns))
            .cloned()
            .collect();
        // 5. 超大：新出现的、改过的、要强制加的文件里超过上限的。
        let modified = self.ls(None, &["-m"])?;
        let mut large: BTreeSet<RawPath> = BTreeSet::new();
        for p in untracked.iter().chain(&modified).chain(&forced) {
            if !secrets.contains(p) && self.size_of(p) > self.capture.max_file {
                large.insert(p.clone());
            }
        }
        // 6. 不捕获的从专用 index 里移除（已经在里面的不会因为排除规则自己出去）。
        let skip: BTreeSet<&RawPath> = nested.iter().chain(&secrets).chain(&large).collect();
        if !skip.is_empty() {
            let mut c = self.shadow();
            c.args([
                "rm",
                "--cached",
                "-r",
                "-f",
                "-q",
                "--ignore-unmatch",
                "--pathspec-from-file=-",
                "--pathspec-file-nul",
            ]);
            run_stdin(c, &pathspecs(":(literal)", skip.iter().copied()))?;
        }
        // 7. 其余的全部加进专用 index（新增、修改、删除）。不捕获的路径要点名排除——
        //    但点名一个被忽略的路径 git 会报错，所以只点名没被忽略的（被忽略的 add -A 本来就不碰）。
        let ignored: BTreeSet<RawPath> = if skip.is_empty() {
            BTreeSet::new()
        } else {
            let mut c = self.shadow();
            c.args(["check-ignore", "-z", "--stdin", "--no-index"]);
            // 一个都没被忽略时退出码是 1。
            run_stdin(c, &pathspecs("", skip.iter().copied()))
                .map(|out| split_z(&out).collect())
                .unwrap_or_default()
        };
        let mut spec = b".\0".to_vec();
        spec.extend(pathspecs(
            ":(exclude,literal)",
            skip.iter().copied().filter(|p| !ignored.contains(*p)),
        ));
        let mut c = self.shadow();
        c.args(["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"]);
        run_stdin(c, &spec)?;
        // 8. 用户强制跟踪的被忽略文件。
        let force: Vec<&RawPath> = forced.iter().filter(|p| !skip.contains(p)).collect();
        if !force.is_empty() {
            let mut c = self.shadow();
            c.args(["add", "-f", "--pathspec-from-file=-", "--pathspec-file-nul"]);
            run_stdin(c, &pathspecs(":(literal)", force.into_iter()))?;
        }
        // 9. tree。
        let mut c = self.shadow();
        c.arg("write-tree");
        let tree = line(run(c)?);

        let mut uncaptured = Vec::new();
        let mut note = |set: &BTreeSet<RawPath>, reason: Reason| {
            for p in set {
                uncaptured.push(Uncaptured {
                    path: String::from_utf8_lossy(p).into_owned(),
                    reason,
                    size: if reason == Reason::NestedRepo {
                        0
                    } else {
                        self.size_of(p)
                    },
                });
            }
        };
        note(&nested, Reason::NestedRepo);
        note(&secrets, Reason::Secret);
        note(&large, Reason::TooLarge);
        uncaptured.sort_by(|a, b| a.path.cmp(&b.path));
        Ok((tree, uncaptured))
    }

    /// 一个 tree（或 commit）里的所有文件路径。
    pub fn tree_files(&self, treeish: &str) -> Result<Vec<String>, GitError> {
        let mut c = self.shadow();
        c.args(["ls-tree", "-r", "-z", "--name-only", treeish]);
        Ok(split_z(&run(c)?)
            .map(|p| String::from_utf8_lossy(&p).into_owned())
            .collect())
    }
}
