//! 把统一 diff 切成每个文件的视图（S3b 审查窗口）：行号、增删、二进制、单文件行数上限。

/// 单个文件最多显示这么多行（含改动块标题），多的用提示代替（规格 5.6）。
pub const MAX_LINES: usize = 2000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Add,
    Del,
    Ctx,
    /// `\ No newline at end of file`
    NoNewline,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub kind: LineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub header: String,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub lines: Vec<Line>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileView {
    pub path: String,
    /// 改名前的路径（没改名时与 `path` 相同）。
    pub old_path: String,
    pub binary: bool,
    pub hunks: Vec<Hunk>,
    /// 被上限截掉的行数（含块标题）。
    pub hidden: usize,
}

/// git 给特殊路径加的 C 风格引号：`"a/\344\270\255.txt"` → `a/中.txt`。没有引号原样返回。
fn unquote(s: &str) -> String {
    let Some(inner) = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return s.to_string();
    };
    let mut out: Vec<u8> = Vec::with_capacity(inner.len());
    let b = inner.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' || i + 1 >= b.len() {
            out.push(b[i]);
            i += 1;
            continue;
        }
        let c = b[i + 1];
        match c {
            b'0'..=b'7' => {
                let end = (i + 1..b.len().min(i + 4))
                    .take_while(|&j| (b'0'..=b'7').contains(&b[j]))
                    .last()
                    .map_or(i + 2, |j| j + 1);
                let v = inner[i + 1..end]
                    .bytes()
                    .fold(0u32, |acc, d| acc * 8 + u32::from(d - b'0'));
                out.push(u8::try_from(v & 0xff).unwrap_or(b'?'));
                i = end;
            }
            _ => {
                out.push(match c {
                    b'n' => b'\n',
                    b't' => b'\t',
                    b'r' => b'\r',
                    b'a' => 0x07,
                    b'b' => 0x08,
                    b'f' => 0x0c,
                    b'v' => 0x0b,
                    other => other,
                });
                i += 2;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `--- a/x` / `+++ b/x` 的路径部分；`/dev/null` 为 None。
fn side_path(rest: &str) -> Option<String> {
    let rest = rest.trim_end_matches('\t');
    if rest == "/dev/null" {
        return None;
    }
    let p = unquote(rest);
    Some(
        p.strip_prefix("a/")
            .or_else(|| p.strip_prefix("b/"))
            .unwrap_or(&p)
            .to_string(),
    )
}

/// `diff --git a/x b/x` 里的新路径（没有 `+++` 行时用：改名、二进制、只改权限）。
fn header_path(rest: &str) -> String {
    if let Some(after) = rest.strip_prefix('"') {
        // 两个带引号的路径：取第二个引号段
        if let Some(i) = after.find("\" ") {
            return side_path(&after[i + 2..]).unwrap_or_default();
        }
    }
    match rest.rfind(" b/") {
        Some(i) => rest[i + 3..].to_string(),
        None => rest.to_string(),
    }
}

/// `@@ -a,b +c,d @@ ...`
fn parse_hunk_header(line: &str) -> Option<(u32, u32, u32, u32)> {
    let rest = line.strip_prefix("@@ -")?;
    let (ranges, _) = rest.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let range = |s: &str| -> Option<(u32, u32)> {
        match s.split_once(',') {
            Some((a, b)) => Some((a.parse().ok()?, b.parse().ok()?)),
            None => Some((s.parse().ok()?, 1)),
        }
    };
    let (a, b) = range(old)?;
    let (c, d) = range(new)?;
    Some((a, b, c, d))
}

struct Builder {
    file: FileView,
    shown: usize,
    old_no: u32,
    new_no: u32,
}

impl Builder {
    fn new(path: String) -> Builder {
        Builder {
            file: FileView {
                old_path: path.clone(),
                path,
                ..Default::default()
            },
            shown: 0,
            old_no: 0,
            new_no: 0,
        }
    }

    /// 还能显示一行吗；不能就记入 `hidden`。
    fn room(&mut self) -> bool {
        if self.shown < MAX_LINES {
            self.shown += 1;
            true
        } else {
            self.file.hidden += 1;
            false
        }
    }

    fn hunk(&mut self, line: &str, (a, b, c, d): (u32, u32, u32, u32)) {
        self.old_no = a;
        self.new_no = c;
        if self.room() {
            self.file.hunks.push(Hunk {
                header: line.to_string(),
                old_start: a,
                old_lines: b,
                new_start: c,
                new_lines: d,
                lines: Vec::new(),
            });
        }
    }

    fn line(&mut self, kind: LineKind, text: &str) {
        let (old, new) = match kind {
            LineKind::Add => {
                self.new_no += 1;
                (None, Some(self.new_no - 1))
            }
            LineKind::Del => {
                self.old_no += 1;
                (Some(self.old_no - 1), None)
            }
            LineKind::Ctx => {
                self.old_no += 1;
                self.new_no += 1;
                (Some(self.old_no - 1), Some(self.new_no - 1))
            }
            LineKind::NoNewline => (None, None),
        };
        // 块标题被截掉之后，它的行也都算隐藏。
        if self.room()
            && let Some(h) = self.file.hunks.last_mut()
        {
            h.lines.push(Line {
                kind,
                old,
                new,
                text: text.to_string(),
            });
        }
    }
}

/// 把整段统一 diff 切成每个文件的视图（按 `diff --git` 分段）。
pub fn parse(patch: &str) -> Vec<FileView> {
    let mut out = Vec::new();
    let mut cur: Option<Builder> = None;
    let mut in_hunk = false;
    for line in patch.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(b) = cur.take() {
                out.push(b.file);
            }
            cur = Some(Builder::new(header_path(rest)));
            in_hunk = false;
            continue;
        }
        let Some(b) = cur.as_mut() else {
            continue;
        };
        if let Some(h) = parse_hunk_header(line) {
            b.hunk(line, h);
            in_hunk = true;
            continue;
        }
        if in_hunk {
            match line.as_bytes().first() {
                Some(b'+') => b.line(LineKind::Add, &line[1..]),
                Some(b'-') => b.line(LineKind::Del, &line[1..]),
                Some(b' ') => b.line(LineKind::Ctx, &line[1..]),
                Some(b'\\') => b.line(LineKind::NoNewline, line),
                // 空行：有的工具把只有一个空格的上下文行写成空行
                None => b.line(LineKind::Ctx, ""),
                _ => in_hunk = false,
            }
            if in_hunk {
                continue;
            }
        }
        if let Some(rest) = line.strip_prefix("--- ") {
            if let Some(p) = side_path(rest) {
                b.file.old_path = p;
            }
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            match side_path(rest) {
                Some(p) => b.file.path = p,
                // 删除的文件：新路径是 /dev/null，用旧路径
                None => b.file.path = b.file.old_path.clone(),
            }
        } else if let Some(p) = line.strip_prefix("rename from ") {
            b.file.old_path = unquote(p);
        } else if let Some(p) = line.strip_prefix("rename to ") {
            b.file.path = unquote(p);
        } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
            b.file.binary = true;
        }
    }
    if let Some(b) = cur.take() {
        out.push(b.file);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO: &str = "\
diff --git a/a.txt b/a.txt
index 1..2 100644
--- a/a.txt
+++ b/a.txt
@@ -1,3 +1,3 @@
 one
-two
+TWO
 three
@@ -10,2 +10,3 @@ fn x()
 ten
+ten and a half
 eleven
diff --git a/new.txt b/new.txt
new file mode 100644
--- /dev/null
+++ b/new.txt
@@ -0,0 +1 @@
+hello
\\ No newline at end of file
diff --git a/gone.txt b/gone.txt
deleted file mode 100644
--- a/gone.txt
+++ /dev/null
@@ -1 +0,0 @@
-bye
";

    #[test]
    fn files_hunks_and_line_numbers() {
        let f = parse(TWO);
        assert_eq!(f.len(), 3);
        assert_eq!(f[0].path, "a.txt");
        assert_eq!(f[0].hunks.len(), 2);
        let h = &f[0].hunks[0];
        assert_eq!(
            (h.old_start, h.old_lines, h.new_start, h.new_lines),
            (1, 3, 1, 3)
        );
        let nums: Vec<_> = h.lines.iter().map(|l| (l.kind, l.old, l.new)).collect();
        assert_eq!(
            nums,
            [
                (LineKind::Ctx, Some(1), Some(1)),
                (LineKind::Del, Some(2), None),
                (LineKind::Add, None, Some(2)),
                (LineKind::Ctx, Some(3), Some(3)),
            ]
        );
        let h2 = &f[0].hunks[1];
        assert_eq!(h2.header, "@@ -10,2 +10,3 @@ fn x()");
        assert_eq!(h2.lines[1].new, Some(11));
        assert_eq!(h2.lines[2].old, Some(11));
    }

    #[test]
    fn added_and_deleted_files() {
        let f = parse(TWO);
        assert_eq!(f[1].path, "new.txt");
        let h = &f[1].hunks[0];
        assert_eq!(
            (h.old_start, h.old_lines, h.new_start, h.new_lines),
            (0, 0, 1, 1)
        );
        assert_eq!(h.lines[0].new, Some(1));
        assert_eq!(h.lines[1].kind, LineKind::NoNewline);
        assert_eq!((h.lines[1].old, h.lines[1].new), (None, None));
        assert_eq!(f[2].path, "gone.txt");
        assert_eq!(f[2].hunks[0].lines[0].old, Some(1));
    }

    #[test]
    fn rename_and_binary() {
        let p = "\
diff --git a/old name.txt b/new name.txt
similarity index 100%
rename from old name.txt
rename to new name.txt
diff --git a/img.png b/img.png
index 1..2 100644
Binary files a/img.png and b/img.png differ
";
        let f = parse(p);
        assert_eq!(
            (f[0].old_path.as_str(), f[0].path.as_str()),
            ("old name.txt", "new name.txt")
        );
        assert!(f[0].hunks.is_empty() && !f[0].binary);
        assert_eq!(f[1].path, "img.png");
        assert!(f[1].binary);
    }

    #[test]
    fn quoted_non_ascii_paths() {
        let p = "\
diff --git \"a/\\344\\270\\255 \\346\\226\\207.txt\" \"b/\\344\\270\\255 \\346\\226\\207.txt\"
--- \"a/\\344\\270\\255 \\346\\226\\207.txt\"
+++ \"b/\\344\\270\\255 \\346\\226\\207.txt\"
@@ -1 +1 @@
-a
+b
";
        let f = parse(p);
        assert_eq!(f[0].path, "中 文.txt");
        assert_eq!(f[0].old_path, "中 文.txt");
        // 没有 +++ 行时从 diff --git 行取
        let f = parse(
            "diff --git \"a/\\344\\270\\255.bin\" \"b/\\344\\270\\255.bin\"\nBinary files differ\n",
        );
        assert_eq!(f[0].path, "中.bin");
    }

    #[test]
    fn long_files_are_capped() {
        let mut p =
            String::from("diff --git a/big b/big\n--- a/big\n+++ b/big\n@@ -0,0 +1,2500 @@\n");
        for i in 0..2500 {
            p.push_str(&format!("+{i}\n"));
        }
        p.push_str("@@ -9000,1 +9000,1 @@\n-x\n+y\n");
        let f = parse(&p);
        let shown: usize = f[0].hunks.iter().map(|h| 1 + h.lines.len()).sum();
        assert_eq!(shown, MAX_LINES);
        // 2501 行（块标题 + 2500）+ 第二块的 3 行，超出的都隐藏
        assert_eq!(f[0].hidden, 2501 + 3 - MAX_LINES);
        assert_eq!(f[0].hunks.len(), 1, "the second hunk title is hidden too");
    }
}
