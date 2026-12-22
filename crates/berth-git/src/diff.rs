//! 两个 tree 之间的 diff（规格 5.5）：文件列表、增删行数、统一 diff 文本。

use berth_i18n::tr;
use std::collections::HashMap;

use crate::cmd::{GitError, line, run};
use crate::shadow::Shadow;

/// patch 文本的上限；超过就在行边界截断。
pub const MAX_PATCH: usize = 4 * 1024 * 1024;

/// git 的空 tree：没有提交的仓库用它作基准，全部文件算新增。
pub const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    TypeChanged,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDiff {
    pub path: String,
    /// 改名前的路径。
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub insertions: u32,
    pub deletions: u32,
    pub binary: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Diff {
    pub files: Vec<FileDiff>,
    /// 统一 diff 文本（`stat_only` 时为空）。
    pub patch: String,
    pub truncated: bool,
}

fn text(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).into_owned()
}

impl Shadow {
    /// `git diff` 的公共部分：格式不受用户配置影响，`exclude` 里的路径两端都不看。
    fn diff_cmd(
        &self,
        mode: &[&str],
        base: &str,
        head: &str,
        exclude: &[String],
    ) -> std::process::Command {
        let mut c = self.shadow();
        c.args([
            "-c",
            "diff.noprefix=false",
            "-c",
            "diff.mnemonicPrefix=false",
        ])
        .args(["diff", "--no-color", "--no-ext-diff", "--no-textconv", "-M"])
        .args(mode)
        .args([base, head, "--", "."]);
        for p in exclude {
            c.arg(format!(":(exclude,literal){p}"));
        }
        c
    }

    /// `base` 到 `head`（commit 或 tree）的差异。
    pub fn diff(
        &self,
        base: &str,
        head: &str,
        exclude: &[String],
        stat_only: bool,
    ) -> Result<Diff, GitError> {
        // 增删行数：`ins TAB del TAB path NUL`；改名是 `ins TAB del TAB NUL old NUL new NUL`。
        let out = run(self.diff_cmd(&["--numstat", "-z"], base, head, exclude))?;
        let mut counts: HashMap<String, (u32, u32, bool)> = HashMap::new();
        let mut fields = out.split(|b| *b == 0);
        while let Some(rec) = fields.next() {
            if rec.is_empty() {
                continue;
            }
            let mut parts = rec.splitn(3, |b| *b == b'\t');
            let (Some(ins), Some(del), Some(path)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let path = if path.is_empty() {
                let _old = fields.next();
                text(fields.next().unwrap_or_default())
            } else {
                text(path)
            };
            let binary = ins == b"-";
            let num = |s: &[u8]| text(s).parse::<u32>().unwrap_or(0);
            counts.insert(path, (num(ins), num(del), binary));
        }
        // 状态：`X NUL path NUL`；改名是 `Rnnn NUL old NUL new NUL`。
        let out = run(self.diff_cmd(&["--name-status", "-z"], base, head, exclude))?;
        let mut files = Vec::new();
        let mut fields = out.split(|b| *b == 0);
        while let Some(st) = fields.next() {
            let Some(letter) = st.first() else {
                continue;
            };
            let (status, old_path) = match letter {
                b'A' => (FileStatus::Added, None),
                b'D' => (FileStatus::Deleted, None),
                b'T' => (FileStatus::TypeChanged, None),
                b'R' | b'C' => (
                    FileStatus::Renamed,
                    Some(text(fields.next().unwrap_or_default())),
                ),
                _ => (FileStatus::Modified, None),
            };
            let path = text(fields.next().unwrap_or_default());
            let (insertions, deletions, binary) = counts.get(&path).copied().unwrap_or_default();
            files.push(FileDiff {
                path,
                old_path,
                status,
                insertions,
                deletions,
                binary,
            });
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        if stat_only {
            return Ok(Diff {
                files,
                ..Default::default()
            });
        }
        let mut raw = run(self.diff_cmd(&["-p"], base, head, exclude))?;
        let truncated = raw.len() > MAX_PATCH;
        if truncated {
            raw.truncate(MAX_PATCH);
            // 截在行边界（也就不会截在一个多字节字符中间）。
            match raw.iter().rposition(|b| *b == b'\n') {
                Some(i) => raw.truncate(i + 1),
                None => raw.clear(),
            }
        }
        Ok(Diff {
            files,
            patch: text(&raw),
            truncated,
        })
    }

    /// 用户仓库 HEAD 的 tree；还没有提交时为 None。
    pub fn user_head_tree(&self) -> Result<Option<String>, GitError> {
        let mut c = self.user();
        c.args(["rev-parse", "--verify", "-q", "HEAD^{tree}"]);
        match run(c) {
            Ok(out) => Ok(Some(line(out)).filter(|s| !s.is_empty())),
            Err(GitError::Failed { .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// `reference` 与 HEAD 的 merge-base 的 tree（在用户仓库里只读地算）。
    pub fn merge_base_tree(&self, reference: &str) -> Result<String, GitError> {
        // 不让一个以 `-` 开头的「分支名」被当成选项。
        if reference.starts_with('-') || reference.is_empty() {
            return Err(GitError::Failed {
                cmd: "merge-base".into(),
                code: None,
                stderr: tr!("不是合法的分支或提交：{reference}", reference = reference),
            });
        }
        let mut c = self.user();
        c.args(["merge-base", reference, "HEAD"]);
        let base = line(run(c)?);
        let mut c = self.user();
        c.args(["rev-parse", "--verify", "-q"])
            .arg(format!("{base}^{{tree}}"));
        Ok(line(run(c)?))
    }
}
