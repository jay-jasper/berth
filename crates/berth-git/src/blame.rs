//! 按轮标注（[04](../../../docs/04-git-engine.md) 第 3.5 节）：一个文件的每一行最后是在哪一轮被改的。
//! 只读影子仓库：按时间顺序取各轮开始、结束时的版本，相邻两版逐行比，把每一行的来历往后传。

use crate::cmd::run;
use crate::{GitError, Shadow};
use berth_i18n::tr;

/// 一行的来历。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// 回合之外：一直没变、用户自己或别的进程改的。
    Outside,
    /// 第几轮改的。
    Turn(u64),
    /// 记录被清掉了，不知道。
    Unknown,
}

/// 最多往回看几轮。
pub const BLAME_TURNS: usize = 50;
/// 超过这么多行的文件不标。
pub const BLAME_LINES: usize = 20_000;

impl Shadow {
    /// `pane` 的各轮里 `path` 的每一行的来历。`upto`：只看到第几轮为止；`head`：标哪一版（影子仓库里的 commit，
    /// 通常是屏幕上那份 diff 的右边）；None = 现在的工作区（拍一张快照）。文件太大、不是文件：`Err`。
    pub fn blame(
        &self,
        pane: &str,
        path: &str,
        upto: Option<u64>,
        head: Option<&str>,
    ) -> Result<Vec<Origin>, GitError> {
        let all = self.turns(Some(pane))?;
        let mut turns: Vec<_> = all
            .iter()
            .filter(|t| t.meta.pane == pane && t.meta.n > 0)
            .filter(|t| upto.is_none_or(|n| t.meta.n <= n))
            .collect();
        let dropped = turns.len().saturating_sub(BLAME_TURNS);
        turns.drain(..dropped);
        let Some(first) = turns.first() else {
            return Ok(Vec::new());
        };
        // 别人给的 commit：只认真的 commit 号，而且得在影子仓库里（不然会被当成 git 的选项）。
        if let Some(h) = head {
            let hex = matches!(h.len(), 40 | 64) && h.bytes().all(|b| b.is_ascii_hexdigit());
            let mut c = self.shadow();
            c.args(["cat-file", "-e", &format!("{h}^{{commit}}")]);
            if !hex || run(c).is_err() {
                return Err(GitError::Failed {
                    cmd: "blame".into(),
                    code: None,
                    stderr: tr!("这一版已经不在了").into(),
                });
            }
        }
        let mut live = head.map(str::to_string);
        let mut live = || -> Result<String, GitError> {
            if live.is_none() {
                live = Some(self.snapshot("blame")?.commit);
            }
            Ok(live.clone().expect("set"))
        };
        // (版本, 变成它的那一步算谁的)
        let mut steps: Vec<(String, Origin)> = Vec::new();
        // 上一轮没有结束快照（daemon 崩了）：到下一轮开始之间的变化算它的。
        let mut open: Option<u64> = None;
        for (i, t) in turns.iter().enumerate() {
            if i > 0 {
                let who = open.map_or(Origin::Outside, Origin::Turn);
                steps.push((t.base.clone(), who));
            }
            let last = i + 1 == turns.len();
            open = None;
            match &t.head {
                Some(h) => steps.push((h.clone(), Origin::Turn(t.meta.n))),
                // 还开着的这一轮：到现在为止都算它的。
                None if last => steps.push((live()?, Origin::Turn(t.meta.n))),
                None => open = Some(t.meta.n),
            }
        }
        let closed = turns.last().is_some_and(|t| t.head.is_some());
        let shows_last = upto.is_none_or(|n| n > turns.last().map_or(0, |t| t.meta.n));
        if closed && (shows_last || head.is_some()) {
            let h = live()?;
            if steps.last().map(|s| &s.0) != Some(&h) {
                steps.push((h, Origin::Outside));
            }
        }
        // 更早的轮次被清掉了（或者超出了往回看的轮数）：最早那一版里的行不知道来历。
        let start = match first.meta.n > 1 || dropped > 0 {
            true => Origin::Unknown,
            false => Origin::Outside,
        };
        // 各版里这个文件是哪个 blob：一样的就不用比。
        let mut versions = vec![first.base.clone()];
        versions.extend(steps.iter().map(|s| s.0.clone()));
        let blobs = self.blobs(&versions, path)?;
        let mut origins = vec![start; self.line_count(blobs[0].as_deref())?];
        for (i, (to, who)) in steps.into_iter().enumerate() {
            if origins.len() > BLAME_LINES {
                return Err(too_big());
            }
            if blobs[i] == blobs[i + 1] {
                continue;
            }
            origins = self.carry(&versions[i], &to, path, &origins, who)?;
        }
        if origins.len() > BLAME_LINES {
            return Err(too_big());
        }
        Ok(origins)
    }

    /// 每一版里 `path` 的 blob；没有这个文件为 None。是目录之类的：`Err`。
    fn blobs(&self, commits: &[String], path: &str) -> Result<Vec<Option<String>>, GitError> {
        let mut c = self.shadow();
        c.args(["cat-file", "--batch-check"]);
        let input: String = commits.iter().map(|c| format!("{c}:{path}\n")).collect();
        let out = crate::cmd::run_stdin(c, input.as_bytes())?;
        let text = String::from_utf8_lossy(&out);
        let mut blobs = Vec::new();
        for line in text.lines().take(commits.len()) {
            // `<oid> blob <size>`；没有这个文件时是 `<commit>:<path> missing`，路径里可能有空格。
            if line.ends_with(" missing") {
                blobs.push(None);
                continue;
            }
            match line.split(' ').collect::<Vec<_>>()[..] {
                [oid, "blob", _] => blobs.push(Some(oid.to_string())),
                _ => return Err(not_a_file()),
            }
        }
        if blobs.len() != commits.len() {
            return Err(not_a_file());
        }
        Ok(blobs)
    }

    fn line_count(&self, blob: Option<&str>) -> Result<usize, GitError> {
        let Some(blob) = blob else { return Ok(0) };
        let mut c = self.shadow();
        c.args(["cat-file", "blob", blob]);
        let text = run(c)?;
        let n = text.iter().filter(|b| **b == b'\n').count();
        Ok(n + usize::from(text.last().is_some_and(|b| *b != b'\n')))
    }

    /// 从 `from` 到 `to` 的逐行变化：没变的行保留原来的来历，新的行算 `who` 的。
    fn carry(
        &self,
        from: &str,
        to: &str,
        path: &str,
        before: &[Origin],
        who: Origin,
    ) -> Result<Vec<Origin>, GitError> {
        let mut c = self.shadow();
        // 路径按字面认（`app/[id]/page.tsx` 不是通配符）；用户的 git 配置不能改变分块
        //（`diff.interHunkContext` 会把中间没变的行并进来、textconv 会换掉内容）。
        c.env("GIT_LITERAL_PATHSPECS", "1")
            .args(["diff", "-U0", "--inter-hunk-context=0", "--no-textconv"])
            .args(["--no-color", "--no-ext-diff", "--no-renames", "--text"])
            .args([from, to, "--", path]);
        let out = run(c)?;
        let mut after = Vec::with_capacity(before.len());
        let mut at = 0;
        for line in out.split(|b| *b == b'\n') {
            let Some((old, new)) = hunk_header(line) else {
                continue;
            };
            // `-a,0`：在第 a 行之后插入；否则从第 a 行起删掉。
            let (start, removed) = match old {
                (a, 0) => (a, 0),
                (a, n) => (a.saturating_sub(1), n),
            };
            let start = start.min(before.len()).max(at);
            after.extend_from_slice(&before[at..start]);
            after.extend(std::iter::repeat_n(who, new.1));
            at = (start + removed).min(before.len());
        }
        after.extend_from_slice(&before[at..]);
        Ok(after)
    }
}

fn not_a_file() -> GitError {
    GitError::Failed {
        cmd: "blame".into(),
        code: None,
        stderr: tr!("不是一个文件").into(),
    }
}

fn too_big() -> GitError {
    GitError::Failed {
        cmd: "blame".into(),
        code: None,
        stderr: tr!("文件超过 {BLAME_LINES} 行，不标", BLAME_LINES = BLAME_LINES),
    }
}

/// `@@ -a[,b] +c[,d] @@` → ((a, b), (c, d))；省略的个数是 1。
fn hunk_header(line: &[u8]) -> Option<((usize, usize), (usize, usize))> {
    let s = std::str::from_utf8(line).ok()?.strip_prefix("@@ -")?;
    let (old, rest) = s.split_once(" +")?;
    let new = rest.split_once(" @@")?.0;
    let range = |r: &str| -> Option<(usize, usize)> {
        match r.split_once(',') {
            Some((a, b)) => Some((a.parse().ok()?, b.parse().ok()?)),
            None => Some((r.parse().ok()?, 1)),
        }
    };
    Some((range(old)?, range(new)?))
}

#[cfg(test)]
mod tests {
    use super::hunk_header;

    #[test]
    fn hunk_headers_are_read() {
        assert_eq!(hunk_header(b"@@ -3,2 +3 @@ fn x"), Some(((3, 2), (3, 1))));
        assert_eq!(hunk_header(b"@@ -0,0 +1,4 @@"), Some(((0, 0), (1, 4))));
        assert_eq!(hunk_header(b"+@@ -1 +1 @@"), None);
    }
}
