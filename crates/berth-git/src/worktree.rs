//! 改用户工作区里的文件（用户要求的动作：回滚、撤销），以及读快照里的文件（S3b 规格 5.5）。
//! 都经影子仓库的环境执行：用户的 `.git` 不被碰，换行设置与快照一致。

use crate::cmd::{GitError, line, run, run_stdin};
use crate::shadow::Shadow;

impl Shadow {
    /// 只看一个路径的 diff（不做改名检测）。
    pub fn file_diff(&self, base: &str, head: &str, path: &str) -> Result<crate::Diff, GitError> {
        let mut c = self.shadow();
        c.args([
            "-c",
            "diff.noprefix=false",
            "-c",
            "diff.mnemonicPrefix=false",
        ])
        .args([
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "-p",
        ])
        .args([base, head, "--"])
        .arg(format!(":(literal){path}"));
        let patch = String::from_utf8_lossy(&run(c)?).into_owned();
        Ok(crate::Diff {
            files: Vec::new(),
            patch,
            truncated: false,
        })
    }

    /// 在工作区根执行 `git apply [-R] [--check]`（补丁经 stdin，不加 `--index`）。
    pub fn apply_to_worktree(
        &self,
        patch: &str,
        reverse: bool,
        check_only: bool,
    ) -> Result<(), GitError> {
        let mut c = self.shadow();
        c.args(["apply", "--whitespace=nowarn"]);
        if reverse {
            c.arg("-R");
        }
        if check_only {
            c.arg("--check");
        }
        c.arg("-");
        run_stdin(c, patch.as_bytes()).map(drop)
    }

    /// 撤销用的快照按工作区分开钉（同一仓库的多个 worktree 共用影子仓库，审查 C2）。
    fn undo_ref(&self) -> String {
        format!("refs/berth/undo/{}", self.wt.tree_key)
    }

    /// 钉住撤销用的快照（每个工作区只留最近一次）。
    pub fn pin_undo(&self, commit: &str) -> Result<(), GitError> {
        let mut c = self.shadow();
        c.args(["update-ref", &self.undo_ref(), commit]);
        run(c).map(drop)
    }

    /// 撤销用过之后删掉（它只对应最近那一次回滚）。
    pub fn drop_undo(&self) -> Result<(), GitError> {
        let mut c = self.shadow();
        c.args(["update-ref", "-d", &self.undo_ref()]);
        run(c).map(drop)
    }

    pub fn undo_commit(&self) -> Option<String> {
        let mut c = self.shadow();
        c.args(["rev-parse", "--verify", "-q", &self.undo_ref()]);
        run(c).ok().map(line).filter(|s| !s.is_empty())
    }

    /// 快照里一个文件的内容（按换行设置转成工作区格式）；不存在为 None。
    pub fn read_file(&self, treeish: &str, path: &str) -> Result<Option<Vec<u8>>, GitError> {
        let spec = format!("{treeish}:{path}");
        let mut c = self.shadow();
        c.args(["cat-file", "-e", &spec]);
        if run(c).is_err() {
            return Ok(None);
        }
        let mut c = self.shadow();
        c.args(["cat-file", "--filters", "--path", path])
            .arg(format!("{treeish}:{path}"));
        // `--filters` 与 `<rev>:<path>` 一起用时不需要 `--path`；部分版本要求二选一。
        let out = match run(c) {
            Ok(o) => o,
            Err(_) => {
                let mut c = self.shadow();
                c.args(["cat-file", "--filters", &spec]);
                run(c)?
            }
        };
        Ok(Some(out))
    }

    #[cfg(unix)]
    fn mode_in(&self, treeish: &str, path: &str) -> Option<String> {
        let mut c = self.shadow();
        c.args(["ls-tree", treeish, "--"])
            .arg(format!(":(literal){path}"));
        let out = run(c).ok()?;
        let text = String::from_utf8_lossy(&out);
        text.split_whitespace().next().map(str::to_owned)
    }

    /// 把快照里的这个文件写回工作区；快照里没有就删掉工作区里的。
    pub fn restore_file(&self, treeish: &str, path: &str) -> Result<(), GitError> {
        let target = self.wt.root.join(path);
        match self.read_file(treeish, path)? {
            None => match std::fs::remove_file(&target) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e.into()),
            },
            Some(bytes) => {
                if let Some(dir) = target.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                std::fs::write(&target, bytes)?;
                #[cfg(unix)]
                if self.mode_in(treeish, path).as_deref() == Some("100755") {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755))?;
                }
                Ok(())
            }
        }
    }

    /// 工作区里一个文件的内容哈希（原样，不做换行转换）；不存在为空串。
    pub fn worktree_hash(&self, path: &str) -> Result<String, GitError> {
        let target = self.wt.root.join(path);
        if !target.is_file() {
            return Ok(String::new());
        }
        let mut c = self.shadow();
        c.args(["hash-object", "--no-filters", "--"]).arg(&target);
        Ok(line(run(c)?))
    }

    /// 删掉影子仓库里属于这个工作区的东西（S3c：worktree 删除成功之后调用）：专用 index、排除文件、
    /// 钉住 index 与撤销快照的 ref。回合的 ref 按 pane 记，随 pane 清理。
    pub fn forget_tree(&self) {
        let key = &self.wt.tree_key;
        for name in [
            format!("index-{key}"),
            format!("index-{key}.lock"),
            format!("excludes-{key}"),
            format!("excludes-base-{key}"),
        ] {
            let _ = std::fs::remove_file(self.dir.join(name));
        }
        for r in [format!("refs/berth/index/{key}"), self.undo_ref()] {
            let mut c = self.shadow();
            c.args(["update-ref", "-d", &r]);
            let _ = run(c);
        }
    }

    /// 仓库的默认分支：`origin/HEAD` 指向的，否则 `main`、`master`，都没有就 `main`。
    pub fn default_branch(&self) -> String {
        let mut c = self.user();
        c.args(["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"]);
        if let Ok(out) = run(c) {
            let s = line(out);
            if let Some(b) = s.strip_prefix("origin/").filter(|b| !b.is_empty()) {
                return b.to_string();
            }
        }
        for b in ["main", "master"] {
            let mut c = self.user();
            c.args(["rev-parse", "--verify", "-q"])
                .arg(format!("refs/heads/{b}"));
            if run(c).is_ok() {
                return b.to_string();
            }
        }
        "main".to_string()
    }
}
