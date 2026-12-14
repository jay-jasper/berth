//! 新 worktree 要带过去的本地文件（S3c 规格 5.3 第 4、5 步）：`.worktreeinclude` 与共享目录。
//!
//! 约定（与 Claude Code 等工具一致）：`.worktreeinclude` 放在主 checkout 根目录、gitignore 语法；
//! 一个文件只有**同时**匹配它**并且**被 git 忽略才复制；已跟踪的永不复制；不覆盖已存在的文件。

use std::path::{Component, Path, PathBuf};

use crate::cmd::{Git, GitError, plain, run, run_stdin};

/// 复制预算（规格 5.3）。
pub const INCLUDE_MAX_BYTES: u64 = 2 << 30;
pub const INCLUDE_MAX_ENTRIES: usize = 50_000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IncludePlan {
    /// 相对主 checkout 的路径。
    pub files: Vec<PathBuf>,
    pub bytes: u64,
    /// 超出预算，后面的没有列入。
    pub truncated: bool,
}

fn rel_path(raw: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(raw).into_owned())
}

/// 匹配 `.worktreeinclude` 且被 git 忽略、未被跟踪的文件；没有 `.worktreeinclude` 时为空。
pub fn include_plan(git: &Git, main: &Path) -> Result<IncludePlan, GitError> {
    let list = main.join(".worktreeinclude");
    if !list.is_file() {
        return Ok(IncludePlan::default());
    }
    // 未跟踪、且匹配 .worktreeinclude 的模式（-i 配 --exclude-from：列出「被这些模式排除」的）。
    let mut c = git.command();
    c.current_dir(plain(main))
        .args(["-c", "core.fsmonitor=false", "ls-files", "-z", "-o", "-i"])
        .arg(format!("--exclude-from={}", plain(&list).display()));
    let candidates = run(c)?;
    if candidates.is_empty() {
        return Ok(IncludePlan::default());
    }
    // 再要求被仓库自己的规则忽略。
    let mut c = git.command();
    c.current_dir(plain(main))
        .args(["check-ignore", "--stdin", "-z", "--no-index"]);
    let ignored = match run_stdin(c, &candidates) {
        Ok(out) => out,
        // 退出码 1：一个都没被忽略
        Err(GitError::Failed { code: Some(1), .. }) => Vec::new(),
        Err(e) => return Err(e),
    };
    let mut plan = IncludePlan::default();
    let mut names: Vec<&[u8]> = ignored
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .collect();
    names.sort();
    for raw in names {
        let rel = rel_path(raw);
        let size = std::fs::symlink_metadata(main.join(&rel)).map_or(0, |m| m.len());
        if plan.files.len() >= INCLUDE_MAX_ENTRIES || plan.bytes + size > INCLUDE_MAX_BYTES {
            plan.truncated = true;
            break;
        }
        plan.bytes += size;
        plan.files.push(rel);
    }
    Ok(plan)
}

/// 照计划复制到 `dst`（新 worktree 的根）；已存在的不覆盖。每复制一个调用一次 `progress(已处理数)`。
/// 返回实际复制了的。
pub fn copy_included(
    main: &Path,
    dst: &Path,
    plan: &IncludePlan,
    progress: &mut dyn FnMut(usize),
) -> std::io::Result<Vec<PathBuf>> {
    let mut copied = Vec::new();
    for (i, rel) in plan.files.iter().enumerate() {
        let from = main.join(rel);
        let to = dst.join(rel);
        if std::fs::symlink_metadata(&to).is_ok() {
            progress(i + 1);
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&from) else {
            progress(i + 1);
            continue;
        };
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if meta.file_type().is_symlink() {
            #[cfg(unix)]
            {
                let target = std::fs::read_link(&from)?;
                std::os::unix::fs::symlink(target, &to)?;
                copied.push(rel.clone());
            }
        } else if meta.is_file() {
            // `fs::copy` 也复制权限位
            std::fs::copy(&from, &to)?;
            copied.push(rel.clone());
        }
        progress(i + 1);
    }
    Ok(copied)
}

/// 相对路径、不出主 checkout（不能是绝对路径或含 `..`）。
fn safe_rel(dir: &str) -> bool {
    let p = Path::new(dir);
    !dir.is_empty()
        && p.components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

/// 把主 checkout 里的目录 `dir` 链接到新 worktree 的同一位置（规格 5.3 第 5 步）。
/// 只接受已存在、被 git 忽略的目录；目标已存在时不动它。
pub fn link_shared(git: &Git, main: &Path, dst: &Path, dir: &str) -> Result<(), String> {
    if !safe_rel(dir) {
        return Err(format!("{dir}：只接受仓库里的相对路径"));
    }
    let src = main.join(dir);
    if !src.is_dir() {
        return Err(format!("{dir}：主 checkout 里没有这个目录"));
    }
    let mut c = git.command();
    c.current_dir(plain(main))
        .args(["check-ignore", "-q", "--no-index", dir]);
    if run(c).is_err() {
        return Err(format!("{dir}：没有被 git 忽略，不共享"));
    }
    let to = dst.join(dir);
    if std::fs::symlink_metadata(&to).is_ok() {
        return Err(format!("{dir}：新 worktree 里已经有了"));
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{dir}：{e}"))?;
    }
    link_dir(&src, &to).map_err(|e| format!("{dir}：{e}"))
}

#[cfg(unix)]
fn link_dir(src: &Path, to: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(src, to)
}

#[cfg(windows)]
fn link_dir(src: &Path, to: &Path) -> std::io::Result<()> {
    // 先试 junction（不需要特权），再试目录符号链接（需要开发者模式或管理员）。
    let ok = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(to)
        .arg(src)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if ok {
        return Ok(());
    }
    std::os::windows::fs::symlink_dir(src, to)
}

#[cfg(not(any(unix, windows)))]
fn link_dir(_src: &Path, _to: &Path) -> std::io::Result<()> {
    Err(std::io::Error::other("这个平台不支持链接"))
}

#[cfg(test)]
mod tests {
    use super::safe_rel;

    #[test]
    fn shared_dirs_must_stay_inside() {
        assert!(safe_rel(".cache/hf"));
        for bad in ["", "/abs", "../up", "a/../../b"] {
            assert!(!safe_rel(bad), "{bad:?}");
        }
    }
}
