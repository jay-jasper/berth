//! 用户仓库的 worktree（S3c 规格 5.1、5.3、5.4）：列出、新建、删除、分支、未提交的文件。
//! 这些是用户要求的操作，直接作用于用户的仓库（不经影子仓库）。

use berth_i18n::tr;
use std::path::{Path, PathBuf};

use crate::cmd::{Git, GitError, line, plain, run, run_bounded};

/// `git worktree list` 的一项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeInfo {
    pub path: PathBuf,
    /// 检出的提交（裸仓库为空）。
    pub head: String,
    /// `refs/heads/` 之后的分支名；分离头指针为 None。
    pub branch: Option<String>,
    /// 主 checkout（列表里的第一项）。
    pub main: bool,
    /// 目录已经不在（`git worktree prune` 会清掉它）。
    pub prunable: bool,
}

fn in_repo(git: &Git, repo: &Path) -> std::process::Command {
    let mut c = git.command();
    c.current_dir(plain(repo));
    c
}

/// 解析 `worktree list --porcelain` 的输出：`sep` 是行分隔符（`-z` 时是 NUL）。
fn parse_list(out: &[u8], sep: u8) -> Vec<WorktreeInfo> {
    let mut list = Vec::new();
    let mut cur: Option<WorktreeInfo> = None;
    for raw in out.split(|b| *b == sep) {
        let l = String::from_utf8_lossy(raw);
        let l = l.trim_end_matches('\r');
        if l.is_empty() {
            if let Some(w) = cur.take() {
                list.push(w);
            }
            continue;
        }
        if let Some(p) = l.strip_prefix("worktree ") {
            if let Some(w) = cur.take() {
                list.push(w);
            }
            cur = Some(WorktreeInfo {
                path: PathBuf::from(p),
                head: String::new(),
                branch: None,
                main: list.is_empty(),
                prunable: false,
            });
            continue;
        }
        let Some(w) = cur.as_mut() else {
            continue;
        };
        if let Some(h) = l.strip_prefix("HEAD ") {
            w.head = h.to_string();
        } else if let Some(b) = l.strip_prefix("branch ") {
            w.branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
        } else if l == "prunable" || l.starts_with("prunable ") {
            w.prunable = true;
        }
    }
    if let Some(w) = cur.take() {
        list.push(w);
    }
    // 第一项是主 checkout（即使中间有空记录）。
    for (i, w) in list.iter_mut().enumerate() {
        w.main = i == 0;
    }
    list
}

/// 仓库的全部 worktree（第一项是主 checkout）。
pub fn list_worktrees(git: &Git, repo: &Path) -> Result<Vec<WorktreeInfo>, GitError> {
    let mut c = in_repo(git, repo);
    c.args(["worktree", "list", "--porcelain", "-z"]);
    match run(c) {
        Ok(out) => Ok(parse_list(&out, 0)),
        // `-z` 是 git 2.36 才有的：旧版本按行解析（路径里有换行的极少见）。
        Err(GitError::Failed { .. }) => {
            let mut c = in_repo(git, repo);
            c.args(["worktree", "list", "--porcelain"]);
            Ok(parse_list(&run(c)?, b'\n'))
        }
        Err(e) => Err(e),
    }
}

/// 主 checkout 的根。
pub fn main_root(git: &Git, any_worktree: &Path) -> Result<PathBuf, GitError> {
    list_worktrees(git, any_worktree)?
        .into_iter()
        .next()
        .map(|w| w.path)
        .ok_or(GitError::NotARepo)
}

/// 分支名合法（`git check-ref-format --branch`）。
pub fn check_branch_name(git: &Git, repo: &Path, branch: &str) -> Result<(), GitError> {
    if branch.is_empty() || branch.starts_with('-') {
        return Err(GitError::Failed {
            cmd: "check-ref-format".into(),
            code: None,
            stderr: tr!("分支名不合法：{branch}", branch = branch),
        });
    }
    let mut c = in_repo(git, repo);
    c.args(["check-ref-format", "--branch", branch]);
    run(c).map(drop).map_err(|_| GitError::Failed {
        cmd: "check-ref-format".into(),
        code: None,
        stderr: tr!("分支名不合法：{branch}", branch = branch),
    })
}

pub fn branch_exists(git: &Git, repo: &Path, branch: &str) -> Result<bool, GitError> {
    let mut c = in_repo(git, repo);
    c.args([
        "rev-parse",
        "--verify",
        "-q",
        &format!("refs/heads/{branch}"),
    ]);
    match run(c) {
        Ok(_) => Ok(true),
        Err(GitError::Failed { .. }) => Ok(false),
        Err(e) => Err(e),
    }
}

/// `git worktree add -b <branch> <path> <base>`。
pub fn add_worktree(
    git: &Git,
    repo: &Path,
    path: &Path,
    branch: &str,
    base: &str,
) -> Result<(), GitError> {
    // 起点不能被当成选项（`--force` 之类）。
    if base.starts_with('-') {
        return Err(GitError::Failed {
            cmd: "worktree add".into(),
            code: None,
            stderr: tr!("起点不合法：{base}", base = base),
        });
    }
    let mut c = in_repo(git, repo);
    c.args(["worktree", "add", "-q", "-b", branch])
        .arg(plain(path))
        .arg(base);
    run(c).map(drop)
}

/// 列文件最多等多久。
const LIST_PATIENCE: std::time::Duration = std::time::Duration::from_secs(8);

/// `dir` 底下的文件（跟踪的、和没跟踪也没忽略的），相对 `dir`。只读。第二个值：太多，只给了一部分。
pub fn list_files(
    git: &Git,
    dir: &Path,
    max_files: usize,
    max_bytes: usize,
) -> Result<(Vec<String>, bool), GitError> {
    let mut c = in_repo(git, dir);
    c.args(["-c", "core.fsmonitor=false", "ls-files", "-z"])
        .args(["--cached", "--others", "--exclude-standard"]);
    // 多读一点才知道是不是还有；最后那个名字可能只有半截。
    let (out, cut) = run_bounded(c, max_bytes + 1, LIST_PATIENCE)?;
    let out = match cut {
        true => &out[..out.iter().rposition(|b| *b == 0).unwrap_or(0)],
        false => &out[..],
    };
    let (mut files, mut bytes) = (Vec::new(), 0);
    for raw in out.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        bytes += raw.len();
        if files.len() >= max_files || bytes > max_bytes {
            return Ok((files, true));
        }
        // 名字不是 UTF-8 的插进提示里也没用。
        if let Ok(path) = std::str::from_utf8(raw) {
            files.push(path.to_string());
        }
    }
    // 合并冲突中的文件列好几遍。
    files.sort_unstable();
    files.dedup();
    Ok((files, cut))
}

/// 未提交的改动与未跟踪的文件（不含被忽略的），最多 `limit` 个路径。
pub fn dirty_files(git: &Git, worktree: &Path, limit: usize) -> Result<Vec<String>, GitError> {
    let mut c = in_repo(git, worktree);
    c.args([
        "-c",
        "core.fsmonitor=false",
        "status",
        "--porcelain=v1",
        "-z",
        "--untracked-files=all",
    ]);
    let out = run(c)?;
    let mut files = Vec::new();
    let mut entries = out.split(|b| *b == 0).filter(|e| !e.is_empty());
    while let Some(e) = entries.next() {
        if e.len() < 4 {
            continue;
        }
        let (code, path) = (&e[..2], &e[3..]);
        files.push(String::from_utf8_lossy(path).into_owned());
        // 改名 / 复制：后面跟着原路径，跳过
        if code[0] == b'R' || code[0] == b'C' {
            entries.next();
        }
        if files.len() >= limit {
            break;
        }
    }
    Ok(files)
}

/// `git worktree remove [--force] <path>`。
pub fn remove_worktree(git: &Git, repo: &Path, path: &Path, force: bool) -> Result<(), GitError> {
    let mut c = in_repo(git, repo);
    c.args(["worktree", "remove"]);
    if force {
        // 两次 --force 才会删锁定的 worktree：只给一次。
        c.arg("--force");
    }
    c.arg(plain(path));
    run(c).map(drop)
}

/// 删分支：`-d`（未合并时 git 拒绝）或 `-D`。
pub fn delete_branch(git: &Git, repo: &Path, branch: &str, force: bool) -> Result<(), GitError> {
    let mut c = in_repo(git, repo);
    c.args(["branch", if force { "-D" } else { "-d" }, branch]);
    run(c).map(drop)
}

/// 分支已经合进 `into` 了吗（`git merge-base --is-ancestor`）。
pub fn is_merged(git: &Git, repo: &Path, branch: &str, into: &str) -> Result<bool, GitError> {
    let mut c = in_repo(git, repo);
    c.args(["merge-base", "--is-ancestor", branch, into]);
    match run(c) {
        Ok(_) => Ok(true),
        Err(GitError::Failed { code: Some(1), .. }) => Ok(false),
        Err(e) => Err(e),
    }
}

/// 当前检出的提交（短）。
pub fn head_short(git: &Git, worktree: &Path) -> Result<String, GitError> {
    let mut c = in_repo(git, worktree);
    c.args(["rev-parse", "--short", "HEAD"]);
    run(c).map(line)
}

/// 仓库的默认分支：`origin/HEAD` 指的那个，否则本地的 `main` / `master`，都没有就 `main`。
pub fn default_branch(git: &Git, repo: &Path) -> String {
    let mut c = in_repo(git, repo);
    c.args(["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"]);
    if let Ok(out) = run(c) {
        let s = line(out);
        if let Some(b) = s.strip_prefix("origin/").filter(|b| !b.is_empty()) {
            return b.to_string();
        }
    }
    for b in ["main", "master"] {
        if branch_exists(git, repo, b).unwrap_or(false) {
            return b.to_string();
        }
    }
    "main".to_string()
}

/// 新 worktree 的默认路径：`<主 checkout 父目录>/<仓库目录名>.worktrees/<分支名里 / 换成 ->`。
pub fn default_worktree_path(main: &Path, branch: &str) -> PathBuf {
    let name = main
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".into());
    let parent = main.parent().unwrap_or(main);
    let leaf: String = branch
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':') {
                '-'
            } else {
                c
            }
        })
        .collect();
    parent.join(format!("{name}.worktrees")).join(leaf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn porcelain_records() {
        let out = b"worktree /r\0HEAD abc\0branch refs/heads/main\0\0worktree /r.worktrees/x\0HEAD def\0detached\0prunable gitdir file points to non-existent location\0\0";
        let l = parse_list(out, 0);
        assert_eq!(l.len(), 2);
        assert!(l[0].main && !l[1].main);
        assert_eq!(l[0].branch.as_deref(), Some("main"));
        assert_eq!(l[1].branch, None);
        assert!(l[1].prunable);
        let lines = b"worktree /r\nHEAD abc\nbranch refs/heads/main\n\nworktree /x\nHEAD d\nbranch refs/heads/feat/a\n";
        let l = parse_list(lines, b'\n');
        assert_eq!(l[1].branch.as_deref(), Some("feat/a"));
    }

    #[test]
    fn default_path_replaces_slashes() {
        let p = default_worktree_path(Path::new("/src/berth"), "feat/x");
        assert_eq!(p, Path::new("/src/berth.worktrees/feat-x"));
    }
}
