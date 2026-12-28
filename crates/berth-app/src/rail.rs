//! 右栏四个面板的数据（界面重做 spec §5.6）：改动、文件、端口、会话。界面在 berth-shell 的 rail_view。

use std::path::Path;

use berth_i18n::tr;
pub use berth_shell::nsh::rail_view::{ChangeRow, FileEntry};

/// 文件面板一个目录最多列这么多项。
pub const RAIL_FILE_CAP: usize = 500;

/// 一个目录里的项：目录在前，各自按名字排；不列 `.git`。最多 `cap` 项，多了第二个值是 true。
/// shortcut: 还不按 .gitignore 过滤（spec 说可开关）；要的话接 berth-git 的忽略判定。
pub fn list_dir(dir: &Path, cap: usize) -> (Vec<FileEntry>, bool) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return (Vec::new(), false);
    };
    let mut all: Vec<FileEntry> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            (name != ".git").then(|| FileEntry {
                dir: e.file_type().is_ok_and(|t| t.is_dir()),
                name,
            })
        })
        .collect();
    all.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.cmp(&b.name)));
    let truncated = all.len() > cap;
    all.truncate(cap);
    (all, truncated)
}

pub fn changes_rows(reply: &term_proto::msg::DiffReply) -> Vec<ChangeRow> {
    reply
        .files
        .iter()
        .map(|f| ChangeRow {
            path: f.path.clone(),
            added: f.insertions,
            removed: f.deletions,
        })
        .collect()
}

/// 改动面板空着时的一句话：不是 git 仓库、读不到、没有改动；有改动时没有。
pub fn changes_note(reply: Result<&term_proto::msg::DiffReply, &str>) -> Option<String> {
    match reply {
        Ok(r) if r.files.is_empty() => Some(tr!("没有改动").to_string()),
        Ok(_) => None,
        Err(e) if e.contains("git") || e.contains("repositor") => {
            Some(tr!("这个目录不是 git 仓库").to_string())
        }
        Err(e) => Some(tr!("读不到改动：{e}", e = e).to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh(tag: &str) -> std::path::PathBuf {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!(
            "berth-rail-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn files_panel_caps_large_dirs() {
        let d = fresh("cap");
        for i in 0..600 {
            std::fs::write(d.join(format!("f{i:04}.txt")), "").unwrap();
        }
        let (entries, truncated) = list_dir(&d, RAIL_FILE_CAP);
        // 列多了侧栏每刷新一次都要重建（界面重做审查 I3）：最多 500 项。
        assert_eq!(entries.len(), 500);
        assert!(truncated);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn files_panel_hides_git_dir_and_lists_dirs_first() {
        let d = fresh("git");
        std::fs::create_dir_all(d.join(".git")).unwrap();
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::write(d.join("a.txt"), "").unwrap();
        let (entries, truncated) = list_dir(&d, RAIL_FILE_CAP);
        assert!(!truncated);
        let names: Vec<_> = entries.iter().map(|e| (e.name.as_str(), e.dir)).collect();
        assert_eq!(names, [("src", true), ("a.txt", false)]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn changes_panel_outside_git() {
        let reply = term_proto::msg::DiffReply {
            files: vec![term_proto::msg::DiffFile {
                path: "src/main.rs".into(),
                insertions: 3,
                deletions: 1,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(
            changes_rows(&reply),
            [ChangeRow {
                path: "src/main.rs".into(),
                added: 3,
                removed: 1
            }]
        );
        assert!(
            changes_note(Err("not a git repository"))
                .unwrap()
                .contains("git")
        );
        assert_eq!(changes_note(Ok(&reply)), None);
        assert!(changes_note(Ok(&term_proto::msg::DiffReply::default())).is_some());
    }
}
