//! 审查（S3b 规格 5.2、5.4）：批注与回滚记录的存储（按工作区一个 JSON 文件），以及回传给 agent 的文本。

use berth_i18n::tr;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 每个工作区最多这么多条批注。
pub const MAX_ANNOTATIONS: usize = 500;
/// 回滚记录最多留这么多条（丢最旧的）。
pub const MAX_REVERTS: usize = 20;
/// 批注的代码片段：最多这么多行、每行这么多字符。
pub const SNIPPET_LINES: usize = 20;
pub const SNIPPET_COLS: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scope {
    Line(u32),
    Lines(u32, u32),
    File,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AnnState {
    Draft,
    Sent { at_ms: u64 },
    Resolved,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Annotation {
    pub id: u64,
    pub path: String,
    pub scope: Scope,
    pub text: String,
    pub snippet: String,
    pub base_label: String,
    pub state: AnnState,
    /// 解决之前最后一次发送的时间（取消「已解决」时回到已发送用）。
    #[serde(default)]
    pub last_sent_ms: Option<u64>,
    pub created_ms: u64,
    pub pane: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevertRecord {
    pub id: u64,
    pub path: String,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub at_ms: u64,
    /// 回滚之后这个文件内容的哈希（文件被删为空）：撤销时判断文件有没有再变过。
    pub after_hash: String,
    /// 已经告诉过 agent。
    pub reported: bool,
    /// 撤销过。
    pub undone: bool,
    /// 回滚之前拍的快照（撤销从它恢复；每条记录自己的，审查 C2）。
    #[serde(default)]
    pub undo_commit: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Disk {
    #[serde(default)]
    annotations: Vec<Annotation>,
    #[serde(default)]
    reverts: Vec<RevertRecord>,
    #[serde(default)]
    next_id: u64,
}

/// 一个工作区的批注与回滚记录。
pub struct Store {
    path: PathBuf,
    pub annotations: Vec<Annotation>,
    pub reverts: Vec<RevertRecord>,
    next_id: u64,
}

pub fn store_path(data_dir: &Path, repo_id: &str, tree_key: &str) -> PathBuf {
    data_dir
        .join("review")
        .join(format!("{repo_id}-{tree_key}.json"))
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// 批注的代码片段：最多 `SNIPPET_LINES` 行、每行 `SNIPPET_COLS` 个字符。
pub fn clip_snippet(text: &str) -> String {
    text.lines()
        .take(SNIPPET_LINES)
        .map(|l| l.chars().take(SNIPPET_COLS).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

impl Store {
    /// 读出来；没有就空；坏了当作空并把坏文件留一份备份。
    pub fn load(path: &Path) -> Store {
        let mut store = Store {
            path: path.to_path_buf(),
            annotations: Vec::new(),
            reverts: Vec::new(),
            next_id: 1,
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return store;
        };
        match serde_json::from_str::<Disk>(&text) {
            Ok(d) => {
                store.annotations = d.annotations;
                store.reverts = d.reverts;
                let max = store
                    .annotations
                    .iter()
                    .map(|a| a.id)
                    .chain(store.reverts.iter().map(|r| r.id))
                    .max()
                    .unwrap_or(0);
                store.next_id = d.next_id.max(max + 1);
            }
            Err(e) => {
                log::warn!("review store {}: {e}", path.display());
                let backup = path.with_extension(format!("json.bad-{}", now_ms()));
                let _ = std::fs::rename(path, backup);
            }
        }
        store
    }

    /// 写临时文件再改名；0600。
    pub fn save(&self) -> std::io::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let disk = Disk {
            annotations: self.annotations.clone(),
            reverts: self.reverts.clone(),
            next_id: self.next_id,
        };
        let text = serde_json::to_vec_pretty(&disk).map_err(std::io::Error::other)?;
        let tmp = self
            .path
            .with_extension(format!("json.tmp{}", std::process::id()));
        std::fs::write(&tmp, text)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(&tmp, &self.path)
    }

    fn take_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    #[cfg(test)]
    fn annotate_peek_next(&self) -> u64 {
        self.next_id
    }

    #[allow(clippy::too_many_arguments)]
    pub fn annotate(
        &mut self,
        pane: &str,
        path: &str,
        scope: Scope,
        text: &str,
        snippet: &str,
        base_label: &str,
        now_ms: u64,
    ) -> Result<&Annotation, String> {
        if self.annotations.len() >= MAX_ANNOTATIONS {
            return Err(tr!(
                "批注太多了（最多 {MAX_ANNOTATIONS} 条）",
                MAX_ANNOTATIONS = MAX_ANNOTATIONS
            ));
        }
        let id = self.take_id();
        self.annotations.push(Annotation {
            id,
            path: path.to_string(),
            scope,
            text: text.to_string(),
            snippet: clip_snippet(snippet),
            base_label: base_label.to_string(),
            state: AnnState::Draft,
            last_sent_ms: None,
            created_ms: now_ms,
            pane: pane.to_string(),
        });
        Ok(self.annotations.last().expect("just pushed"))
    }

    fn find(&mut self, id: u64) -> Result<&mut Annotation, String> {
        self.annotations
            .iter_mut()
            .find(|a| a.id == id)
            .ok_or_else(|| tr!("没有批注 #{id}", id = id))
    }

    /// 改正文：已发送 / 已解决的回到草稿。
    pub fn edit(&mut self, id: u64, text: &str) -> Result<(), String> {
        let a = self.find(id)?;
        a.text = text.to_string();
        a.state = AnnState::Draft;
        Ok(())
    }

    pub fn remove(&mut self, id: u64) -> Result<(), String> {
        let before = self.annotations.len();
        self.annotations.retain(|a| a.id != id);
        if before == self.annotations.len() {
            return Err(tr!("没有批注 #{id}", id = id));
        }
        Ok(())
    }

    /// 标为已解决 / 取消：取消时发送过的回到已发送，没发送过的回到草稿。
    pub fn resolve(&mut self, id: u64, resolved: bool) -> Result<(), String> {
        let a = self.find(id)?;
        if resolved {
            if let AnnState::Sent { at_ms } = a.state {
                a.last_sent_ms = Some(at_ms);
            }
            a.state = AnnState::Resolved;
        } else if a.state == AnnState::Resolved {
            a.state = match a.last_sent_ms {
                Some(at_ms) => AnnState::Sent { at_ms },
                None => AnnState::Draft,
            };
        }
        Ok(())
    }

    /// 记一条回滚（id 由这里分配）；超过上限丢最旧的。
    pub fn record_revert(&mut self, mut rec: RevertRecord) -> u64 {
        rec.id = self.take_id();
        let id = rec.id;
        self.reverts.push(rec);
        if self.reverts.len() > MAX_REVERTS {
            let extra = self.reverts.len() - MAX_REVERTS;
            self.reverts.drain(..extra);
        }
        id
    }

    /// 最近一次还没撤销的回滚。
    pub fn latest_revert_mut(&mut self) -> Option<&mut RevertRecord> {
        self.reverts.iter_mut().rev().find(|r| !r.undone)
    }
}

/// 要发给 agent 的一批。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Batch {
    pub text: String,
    pub annotation_ids: Vec<u64>,
    pub revert_ids: Vec<u64>,
}

fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn span(path: &str, start: u32, lines: u32) -> String {
    if lines <= 1 {
        format!("{path}:{start}")
    } else {
        format!("{path}:{start}-{}", start + lines - 1)
    }
}

fn first_line(scope: &Scope) -> u32 {
    match scope {
        Scope::File => 0,
        Scope::Line(n) | Scope::Lines(n, _) => *n,
    }
}

/// 组装要发的一批（规格 5.4）：全部草稿、全部未解决的已发送批注、未报告的回滚、已报告过的撤销。
pub fn compose(store: &Store) -> Option<Batch> {
    let mut anns: Vec<&Annotation> = store
        .annotations
        .iter()
        .filter(|a| a.state != AnnState::Resolved)
        .collect();
    anns.sort_by(|a, b| {
        (a.path.as_str(), first_line(&a.scope), a.id).cmp(&(
            b.path.as_str(),
            first_line(&b.scope),
            b.id,
        ))
    });
    let mut reverts: Vec<&RevertRecord> = store
        .reverts
        .iter()
        .filter(|r| (!r.reported && !r.undone) || (r.reported && r.undone))
        .collect();
    reverts.sort_by_key(|r| (r.at_ms, r.id));
    if anns.is_empty() && reverts.is_empty() {
        return None;
    }
    let mut blocks: Vec<String> = vec![tr!("以下是对本轮改动的审查意见，请逐条处理：").to_string()];
    for a in &anns {
        let mut b = format!("File: {}\n", a.path);
        match a.scope {
            Scope::File => b.push_str("Scope: file\n"),
            Scope::Line(n) => b.push_str(&format!("Line: {n}\n")),
            Scope::Lines(x, y) => b.push_str(&format!("Lines: {x}-{y}\n")),
        }
        if !a.snippet.is_empty() {
            b.push_str("Code:\n");
            for l in a.snippet.lines() {
                b.push_str("    ");
                b.push_str(l);
                b.push('\n');
            }
        }
        b.push_str(&format!("User comment: {}", quote(&a.text)));
        blocks.push(b);
    }
    for r in &reverts {
        let where_ = span(&r.path, r.new_start, r.new_lines);
        blocks.push(if r.undone {
            tr!("用户撤销了对 {where_} 的回滚", where_ = where_)
        } else {
            tr!("用户回滚了 {where_}", where_ = where_)
        });
    }
    Some(Batch {
        text: blocks.join("\n\n") + "\n",
        annotation_ids: anns.iter().map(|a| a.id).collect(),
        revert_ids: reverts.iter().map(|r| r.id).collect(),
    })
}

/// 投递成功之后：批注变为已发送，回滚标为已报告，已报告过的撤销删掉。
pub fn mark_sent(store: &mut Store, batch: &Batch, at_ms: u64) {
    for a in store
        .annotations
        .iter_mut()
        .filter(|a| batch.annotation_ids.contains(&a.id))
    {
        if a.state != AnnState::Resolved {
            a.state = AnnState::Sent { at_ms };
        }
    }
    store
        .reverts
        .retain(|r| !(batch.revert_ids.contains(&r.id) && r.undone && r.reported));
    for r in store
        .reverts
        .iter_mut()
        .filter(|r| batch.revert_ids.contains(&r.id))
    {
        r.reported = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("brev{}{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.join("store.json")
    }

    fn rev(id: u64, path: &str, new_start: u32, new_lines: u32) -> RevertRecord {
        RevertRecord {
            id,
            path: path.into(),
            old_start: new_start,
            old_lines: 1,
            new_start,
            new_lines,
            at_ms: id,
            after_hash: String::new(),
            reported: false,
            undone: false,
            undo_commit: String::new(),
        }
    }

    #[test]
    fn annotate_edit_remove_resolve() {
        let mut s = Store::load(&tmp("a"));
        let a = s
            .annotate("p1", "a.rs", Scope::Line(3), "x", "", "第 1 轮", 1)
            .unwrap()
            .id;
        let b = s
            .annotate("p1", "a.rs", Scope::File, "y", "", "第 1 轮", 2)
            .unwrap()
            .id;
        assert_eq!((a, b), (1, 2));
        s.annotations[0].state = AnnState::Sent { at_ms: 9 };
        s.edit(a, "x2").unwrap();
        assert_eq!(s.annotations[0].state, AnnState::Draft);
        assert_eq!(s.annotations[0].text, "x2");
        s.annotations[0].state = AnnState::Sent { at_ms: 9 };
        s.resolve(a, true).unwrap();
        assert_eq!(s.annotations[0].state, AnnState::Resolved);
        // 取消「已解决」：发送过的回到已发送
        s.resolve(a, false).unwrap();
        assert_eq!(s.annotations[0].state, AnnState::Sent { at_ms: 9 });
        // 没发送过的回到草稿
        s.resolve(b, true).unwrap();
        s.resolve(b, false).unwrap();
        assert_eq!(s.annotations[1].state, AnnState::Draft);
        s.remove(a).unwrap();
        assert!(s.remove(a).is_err());
        let c = s
            .annotate("p1", "b.rs", Scope::Line(1), "z", "", "", 3)
            .unwrap()
            .id;
        assert_eq!(c, 3, "ids are not reused");
        assert!(s.edit(99, "q").is_err());
    }

    #[test]
    fn limit_is_enforced() {
        let mut s = Store::load(&tmp("b"));
        for i in 0..MAX_ANNOTATIONS {
            s.annotate("p", "f", Scope::Line(1), &i.to_string(), "", "", 0)
                .unwrap();
        }
        assert!(
            s.annotate("p", "f", Scope::Line(1), "over", "", "", 0)
                .is_err()
        );
        for i in 0..(MAX_REVERTS as u64 + 5) {
            s.record_revert(rev(0, &format!("f{i}"), 1, 1));
        }
        assert_eq!(s.reverts.len(), MAX_REVERTS);
        assert_eq!(s.reverts[0].path, "f5", "oldest dropped");
    }

    #[test]
    fn store_survives_reload() {
        let path = tmp("c");
        let mut s = Store::load(&path);
        s.annotate("p1", "a.rs", Scope::Lines(2, 4), "t", "code", "第 2 轮", 7)
            .unwrap();
        s.record_revert(rev(0, "b.rs", 3, 2));
        s.save().unwrap();
        let back = Store::load(&path);
        assert_eq!(back.annotations, s.annotations);
        assert_eq!(back.reverts, s.reverts);
        assert_eq!(
            back.annotate_peek_next(),
            s.annotate_peek_next(),
            "next id survives"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::write(&path, "{ not json").unwrap();
        let broken = Store::load(&path);
        assert!(broken.annotations.is_empty());
        let backups = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".bad-"))
            .count();
        assert_eq!(backups, 1);
    }

    #[test]
    fn batch_text_golden() {
        let mut s = Store::load(&tmp("d"));
        s.annotate(
            "p",
            "src/b.rs",
            Scope::Line(42),
            "这里没有处理过期",
            "let t = token;",
            "",
            0,
        )
        .unwrap();
        s.annotate(
            "p",
            "src/a.rs",
            Scope::Lines(10, 12),
            "合并这三行",
            "a\nb\nc",
            "",
            0,
        )
        .unwrap();
        s.annotate("p", "src/a.rs", Scope::File, "拆成两个模块", "", "", 0)
            .unwrap();
        let resolved = s
            .annotate("p", "src/c.rs", Scope::Line(1), "已经好了", "", "", 0)
            .unwrap()
            .id;
        s.resolve(resolved, true).unwrap();
        let sent = s
            .annotate("p", "src/c.rs", Scope::Line(5), "还没改", "", "", 0)
            .unwrap()
            .id;
        s.annotations
            .iter_mut()
            .find(|a| a.id == sent)
            .unwrap()
            .state = AnnState::Sent { at_ms: 1 };
        s.record_revert(rev(0, "src/d.rs", 7, 3));
        s.record_revert(rev(0, "src/e.rs", 4, 0));
        let mut undone = rev(0, "src/f.rs", 2, 1);
        undone.reported = true;
        undone.undone = true;
        s.record_revert(undone);
        let b = compose(&s).unwrap();
        let expected = "以下是对本轮改动的审查意见，请逐条处理：

File: src/a.rs
Scope: file
User comment: \"拆成两个模块\"

File: src/a.rs
Lines: 10-12
Code:
    a
    b
    c
User comment: \"合并这三行\"

File: src/b.rs
Line: 42
Code:
    let t = token;
User comment: \"这里没有处理过期\"

File: src/c.rs
Line: 5
User comment: \"还没改\"

用户回滚了 src/d.rs:7-9

用户回滚了 src/e.rs:4

用户撤销了对 src/f.rs:2 的回滚
";
        assert_eq!(b.text, expected);
        assert_eq!(b.annotation_ids.len(), 4);
        assert_eq!(b.revert_ids.len(), 3);
    }

    #[test]
    fn batch_text_escapes() {
        let mut s = Store::load(&tmp("e"));
        s.annotate("p", "x", Scope::Line(1), "a \"b\"\nc \\ 中", "", "", 0)
            .unwrap();
        let b = compose(&s).unwrap();
        assert!(
            b.text.contains("User comment: \"a \\\"b\\\"\\nc \\\\ 中\""),
            "{}",
            b.text
        );
    }

    #[test]
    fn mark_sent_updates_states() {
        let mut s = Store::load(&tmp("f"));
        assert!(compose(&s).is_none(), "nothing to send");
        s.annotate("p", "x", Scope::Line(1), "t", "", "", 0)
            .unwrap();
        s.record_revert(rev(0, "y", 1, 1));
        let mut undone = rev(0, "z", 1, 1);
        undone.reported = true;
        undone.undone = true;
        s.record_revert(undone);
        let b = compose(&s).unwrap();
        mark_sent(&mut s, &b, 50);
        assert_eq!(s.annotations[0].state, AnnState::Sent { at_ms: 50 });
        assert!(s.reverts.iter().all(|r| r.reported));
        assert_eq!(s.reverts.len(), 1, "the reported undo is gone");
        // 未解决的已发送批注下一次还会带上
        let again = compose(&s).unwrap();
        assert_eq!(again.annotation_ids, b.annotation_ids);
        assert!(again.revert_ids.is_empty());
        s.resolve(s.annotations[0].id, true).unwrap();
        assert!(compose(&s).is_none());
    }
}
