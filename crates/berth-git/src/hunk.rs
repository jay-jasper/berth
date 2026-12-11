//! 一个文件的统一 diff：改动块与单块补丁（S3b 规格 5.5）。

/// 一个改动块（`@@ -a,b +c,d @@` 起到下一块之前）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    /// 原文：`@@` 行与之后的各行（含 `\ No newline at end of file`）。
    pub text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PatchKind {
    Modified,
    Added,
    Deleted,
    /// 改名、模式 / 类型变化、二进制：不能按块回滚。
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilePatch {
    /// `diff --git` 起到第一个 `@@` 之前（含 `---` / `+++`）。
    pub header: String,
    pub hunks: Vec<Hunk>,
    pub kind: PatchKind,
}

/// `-a,b` 或 `-a`（b 缺省为 1）。
fn range(s: &str) -> Option<(u32, u32)> {
    let s = &s[1..];
    match s.split_once(',') {
        Some((a, b)) => Some((a.parse().ok()?, b.parse().ok()?)),
        None => Some((s.parse().ok()?, 1)),
    }
}

fn hunk_header(line: &str) -> Option<(u32, u32, u32, u32)> {
    let rest = line.strip_prefix("@@ ")?;
    let mut parts = rest.split(' ');
    let (a, b) = range(parts.next()?)?;
    let (c, d) = range(parts.next()?)?;
    Some((a, b, c, d))
}

/// 解析一个文件的统一 diff（`diff --git` 开头）。
pub fn parse_file_patch(patch: &str) -> Option<FilePatch> {
    if !patch.starts_with("diff --git ") {
        return None;
    }
    let mut header = String::new();
    let mut hunks: Vec<Hunk> = Vec::new();
    let mut binary = false;
    let (mut added, mut deleted, mut other) = (false, false, false);
    for line in patch.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\n', '\r']);
        if let Some((a, b, c, d)) = hunk_header(bare) {
            hunks.push(Hunk {
                old_start: a,
                old_lines: b,
                new_start: c,
                new_lines: d,
                text: line.to_string(),
            });
            continue;
        }
        match hunks.last_mut() {
            Some(h) => h.text.push_str(line),
            None => {
                if bare.starts_with("new file mode") {
                    added = true;
                } else if bare.starts_with("deleted file mode") {
                    deleted = true;
                } else if bare.starts_with("rename from")
                    || bare.starts_with("copy from")
                    || bare.starts_with("old mode")
                    || bare.starts_with("new mode")
                {
                    other = true;
                } else if bare.starts_with("Binary files") || bare == "GIT binary patch" {
                    binary = true;
                }
                header.push_str(line);
            }
        }
    }
    let kind = if binary || other || (hunks.is_empty() && !added && !deleted) {
        PatchKind::Other
    } else if added {
        PatchKind::Added
    } else if deleted {
        PatchKind::Deleted
    } else {
        PatchKind::Modified
    };
    Some(FilePatch {
        header,
        hunks,
        kind,
    })
}

/// 只含第 `index` 块（从 0 开始）的补丁。
pub fn single_hunk_patch(fp: &FilePatch, index: usize) -> Option<String> {
    let h = fp.hunks.get(index)?;
    let mut out = fp.header.clone();
    out.push_str(&h.text);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Some(out)
}
