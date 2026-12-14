//! 定位工作区与影子仓库（规格 5.2）。

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::cmd::{Git, GitError, hash16, line, plain, run};

/// 一个 git 工作区。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    /// 工作区根（规范路径）。
    pub root: PathBuf,
    /// 仓库的 common dir（多个 worktree 共用的那个 `.git`）。
    pub common_dir: PathBuf,
    /// 仓库的短标识：同一仓库的所有 worktree 相同。
    pub repo_id: String,
    /// 工作区根的短标识：专用 index 与排除文件按它命名。
    pub tree_key: String,
}

/// `dir` 所在的 git 工作区；不在仓库里（或是 bare 仓库）是 `NotARepo`。
pub fn locate(git: &Git, dir: &Path) -> Result<Worktree, GitError> {
    let mut c = git.command();
    c.current_dir(dir)
        .args(["-c", "core.fsmonitor=false"])
        .args(["rev-parse", "--show-toplevel", "--git-common-dir"]);
    let out = match run(c) {
        Ok(o) => o,
        Err(GitError::Failed { .. }) => return Err(GitError::NotARepo),
        Err(e) => return Err(e),
    };
    let text = String::from_utf8_lossy(&out);
    let mut lines = text.lines();
    let (Some(top), Some(common)) = (lines.next(), lines.next()) else {
        return Err(GitError::NotARepo);
    };
    // 规范路径，但不带 Windows 的 verbatim 前缀（git 不认，显示出来也难看）。
    let root = plain(&Path::new(top).canonicalize()?);
    // common dir 可能是相对 `dir` 的路径。
    let common_dir = plain(&dir.join(common).canonicalize()?);
    let repo_id = hash16(git, common_dir.as_os_str())?;
    let tree_key = hash16(git, root.as_os_str())?;
    Ok(Worktree {
        root,
        common_dir,
        repo_id,
        tree_key,
    })
}

/// 一个工作区在影子仓库里的视角。
#[derive(Clone, Debug)]
pub struct Shadow {
    pub(crate) git: Git,
    pub(crate) wt: Worktree,
    pub(crate) dir: PathBuf,
    /// 从用户仓库本地配置读到的换行设置（`core.autocrlf`、`core.eol`）。
    eol: Vec<(String, String)>,
    /// 捕获的配置（`berth.toml` 的 `[capture]`，S3c）。
    pub(crate) capture: crate::snapshot::Capture,
}

#[cfg(unix)]
fn private(dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

#[cfg(not(unix))]
fn private(_dir: &Path) -> std::io::Result<()> {
    // 数据目录在用户的配置目录下，Windows 上默认只有本人可访问。
    Ok(())
}

impl Shadow {
    /// 打开（没有就建）`data_dir/shadow/<repo-id>.git`。
    pub fn open(git: &Git, data_dir: &Path, wt: &Worktree) -> Result<Shadow, GitError> {
        let base = data_dir.join("shadow");
        std::fs::create_dir_all(&base)?;
        private(&base)?;
        let dir = base.join(format!("{}.git", wt.repo_id));
        if !dir.join("HEAD").is_file() {
            let mut c = git.command();
            c.args(["init", "--bare", "-q"]).arg(plain(&dir));
            run(c)?;
        }
        private(&dir)?;
        std::fs::create_dir_all(dir.join("no-hooks"))?;
        // 用户库里已有的对象不重复存；仓库搬了位置就改过来。
        let objects = plain(&wt.common_dir.join("objects"));
        let want = format!("{}\n", objects.display());
        let alt = dir.join("objects").join("info").join("alternates");
        if std::fs::read_to_string(&alt).ok().as_deref() != Some(want.as_str()) {
            std::fs::create_dir_all(alt.parent().expect("has parent"))?;
            std::fs::write(&alt, want)?;
        }
        let mut s = Shadow {
            git: git.clone(),
            wt: wt.clone(),
            dir,
            eol: Vec::new(),
            capture: crate::snapshot::Capture::default(),
        };
        // 只导入换行规范化的两项（规格 5.2）：过滤器之类不导入。
        for key in ["core.autocrlf", "core.eol"] {
            let mut c = s.user();
            c.args(["config", "--local", "--get", key]);
            if let Ok(out) = run(c) {
                let v = line(out);
                if !v.is_empty() {
                    s.eol.push((key.to_string(), v));
                }
            }
        }
        Ok(s)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn worktree(&self) -> &Worktree {
        &self.wt
    }

    pub(crate) fn git_env_has(&self, key: &str) -> bool {
        self.git.has_env(key)
    }

    pub(crate) fn no_hooks(&self) -> PathBuf {
        plain(&self.dir.join("no-hooks"))
    }

    pub(crate) fn index_file(&self) -> PathBuf {
        plain(&self.dir.join(format!("index-{}", self.wt.tree_key)))
    }

    pub(crate) fn excludes_file(&self) -> PathBuf {
        plain(&self.dir.join(format!("excludes-{}", self.wt.tree_key)))
    }

    /// 对影子仓库的一次调用：专用 index、工作区是用户的目录、不读用户仓库的本地配置。
    pub(crate) fn shadow(&self) -> Command {
        let mut c = self.git.command();
        c.current_dir(&self.wt.root)
            .env("GIT_DIR", plain(&self.dir))
            .env("GIT_WORK_TREE", plain(&self.wt.root))
            .env("GIT_INDEX_FILE", self.index_file())
            .arg("-c")
            .arg(format!("core.hooksPath={}", self.no_hooks().display()))
            .args(["-c", "core.fsmonitor=false", "-c", "gc.auto=0"])
            // 全局的 safecrlf=true 会让 add 在 CRLF 文件上直接失败（审查 I3）。
            .args(["-c", "core.safecrlf=false"])
            .arg("-c")
            .arg(format!(
                "core.excludesFile={}",
                self.excludes_file().display()
            ));
        for (k, v) in &self.eol {
            c.arg("-c").arg(format!("{k}={v}"));
        }
        c
    }

    /// 在用户仓库里的一次**只读**调用。
    pub(crate) fn user(&self) -> Command {
        let mut c = self.git.command();
        c.current_dir(&self.wt.root)
            .args(["-c", "core.fsmonitor=false"])
            .arg("-c")
            .arg(format!("core.hooksPath={}", self.no_hooks().display()));
        c
    }
}
