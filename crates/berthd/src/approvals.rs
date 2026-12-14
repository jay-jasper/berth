//! 仓库命令的批准记录（S3c 规格 5.6）：`data_dir/approvals.json`（0600），`仓库 id → 种类 → [哈希]`。
//! 命令文本变了哈希就变，要重新批准。坏文件当作空（宁可多问一次）。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::repoconf::RepoCommand;

type Map = BTreeMap<String, BTreeMap<String, BTreeSet<String>>>;

pub struct Approvals {
    path: PathBuf,
    map: Map,
}

impl Approvals {
    pub fn load(data_dir: &Path) -> Approvals {
        let path = data_dir.join("approvals.json");
        let map = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Approvals { path, map }
    }

    pub fn approved(&self, repo_id: &str, c: &RepoCommand) -> bool {
        self.map
            .get(repo_id)
            .and_then(|k| k.get(&c.kind))
            .is_some_and(|set| set.contains(&c.hash))
    }

    /// `cmds` 里还没批准的。
    pub fn pending(&self, repo_id: &str, cmds: &[RepoCommand]) -> Vec<RepoCommand> {
        cmds.iter()
            .filter(|c| !self.approved(repo_id, c))
            .cloned()
            .collect()
    }

    pub fn approve(&mut self, repo_id: &str, cmds: &[RepoCommand]) -> std::io::Result<()> {
        let repo = self.map.entry(repo_id.to_string()).or_default();
        for c in cmds {
            repo.entry(c.kind.clone())
                .or_default()
                .insert(c.hash.clone());
        }
        self.save()
    }

    /// 清空这个仓库的全部批准。
    pub fn revoke(&mut self, repo_id: &str) -> std::io::Result<()> {
        self.map.remove(repo_id);
        self.save()
    }

    fn save(&self) -> std::io::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        let body = serde_json::to_vec_pretty(&self.map).map_err(std::io::Error::other)?;
        write_private(&tmp, &body)?;
        std::fs::rename(&tmp, &self.path)
    }
}

#[cfg(unix)]
fn write_private(path: &Path, body: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(body)
}

#[cfg(not(unix))]
fn write_private(path: &Path, body: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("appr-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn approve_revoke_and_reload() {
        let d = dir("a");
        let setup = RepoCommand::new("setup", "make");
        let tab = RepoCommand::new("tab:dev", "pnpm dev");
        let mut a = Approvals::load(&d);
        assert_eq!(a.pending("r1", &[setup.clone(), tab.clone()]).len(), 2);
        a.approve("r1", std::slice::from_ref(&setup)).unwrap();
        assert!(a.approved("r1", &setup));
        assert!(!a.approved("r2", &setup), "per repo");
        // 文本改了：要重新批准
        assert!(!a.approved("r1", &RepoCommand::new("setup", "make all")));
        let a2 = Approvals::load(&d);
        assert!(a2.approved("r1", &setup), "survives reload");
        assert_eq!(a2.pending("r1", &[setup.clone(), tab.clone()]), [tab]);
        let mut a3 = a2;
        a3.revoke("r1").unwrap();
        assert!(!Approvals::load(&d).approved("r1", &setup));
    }

    #[test]
    fn corrupt_file_means_nothing_is_approved() {
        let d = dir("b");
        std::fs::write(d.join("approvals.json"), "{not json").unwrap();
        let a = Approvals::load(&d);
        assert!(!a.approved("r", &RepoCommand::new("setup", "x")));
    }

    #[cfg(unix)]
    #[test]
    fn file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("c");
        let mut a = Approvals::load(&d);
        a.approve("r", &[RepoCommand::new("setup", "x")]).unwrap();
        let mode = std::fs::metadata(d.join("approvals.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
