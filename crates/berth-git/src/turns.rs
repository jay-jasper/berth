//! 回合记录（规格 5.4）：每张快照是影子仓库里的一个 commit，用
//! `refs/berth/turns/<pane>/<n>/base` 与 `…/head` 钉住；元数据是 commit message 里的一行 JSON。

use berth_i18n::tr;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cmd::{GitError, line, run};
use crate::shadow::Shadow;
use crate::snapshot::{Lock, Reason, Uncaptured};

/// 每个 pane 保留的回合数。
pub const KEEP_TURNS: usize = 50;

const PREFIX: &str = "refs/berth/turns";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnMeta {
    pub pane: String,
    pub n: u64,
    pub agent: String,
    /// 工作区根。
    pub root: String,
    pub started_ms: u64,
    pub ended_ms: Option<u64>,
    /// 基准不是在回合开始的那一刻拍的（没有开始信号的 agent、快照太慢）。
    pub low_precision: bool,
    /// 没等到结束信号，被下一轮的开始收尾。
    pub interrupted: bool,
    /// 这一轮改动的文件数（结束时记下；旧记录没有）。
    #[serde(default)]
    pub files_changed: Option<u32>,
}

/// 一个回合：基准快照与（结束后的）结束快照。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub meta: TurnMeta,
    pub base: String,
    pub head: Option<String>,
    /// 两端没捕获的路径的并集。
    pub uncaptured: Vec<Uncaptured>,
}

fn failed(what: &str, why: String) -> GitError {
    GitError::Failed {
        cmd: what.into(),
        code: None,
        stderr: why,
    }
}

/// pane id 要进 ref 名：只允许字母、数字、`_`、`-`，且不以 `-` 开头。
fn check_pane(pane: &str) -> Result<(), GitError> {
    let ok = !pane.is_empty()
        && !pane.starts_with('-')
        && pane
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(failed("turn ref", format!("不合法的 pane id：{pane:?}")))
    }
}

fn message(meta: &TurnMeta, uncaptured: &[Uncaptured]) -> String {
    let list: Vec<Value> = uncaptured
        .iter()
        .map(|u| json!({ "path": u.path, "reason": u.reason.as_str(), "size": u.size }))
        .collect();
    json!({ "turn": meta, "uncaptured": list }).to_string()
}

fn parse(msg: &str) -> Option<(TurnMeta, Vec<Uncaptured>)> {
    let v: Value = serde_json::from_str(msg).ok()?;
    let meta: TurnMeta = serde_json::from_value(v.get("turn")?.clone()).ok()?;
    let uncaptured = v
        .get("uncaptured")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|u| {
                    Some(Uncaptured {
                        path: u.get("path")?.as_str()?.to_string(),
                        reason: Reason::from_name(u.get("reason")?.as_str()?)?,
                        size: u.get("size")?.as_u64()?,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some((meta, uncaptured))
}

fn union(a: &[Uncaptured], b: &[Uncaptured]) -> Vec<Uncaptured> {
    let mut by_path: BTreeMap<&str, &Uncaptured> = BTreeMap::new();
    for u in a.iter().chain(b) {
        by_path.insert(&u.path, u);
    }
    by_path.into_values().cloned().collect()
}

/// `turns` 里有没有别的 pane 在同一个工作区根上、时间与 `t` 相交的回合（没结束的算到无穷）。
pub fn overlapping(turns: &[Turn], t: &Turn) -> bool {
    let end = |m: &TurnMeta| m.ended_ms.unwrap_or(u64::MAX);
    turns.iter().any(|o| {
        o.meta.pane != t.meta.pane
            && o.meta.root == t.meta.root
            && o.meta.started_ms <= end(&t.meta)
            && t.meta.started_ms <= end(&o.meta)
    })
}

impl Shadow {
    fn turn_ref(meta: &TurnMeta, side: &str) -> Result<String, GitError> {
        check_pane(&meta.pane)?;
        Ok(format!("{PREFIX}/{}/{}/{side}", meta.pane, meta.n))
    }

    fn set_ref(&self, name: &str, commit: &str) -> Result<(), GitError> {
        let mut c = self.shadow();
        c.args(["update-ref", name, commit]);
        run(c).map(drop)
    }

    fn read_ref(&self, name: &str) -> Option<String> {
        let mut c = self.shadow();
        c.args(["rev-parse", "--verify", "-q", name]);
        run(c).ok().map(line).filter(|s| !s.is_empty())
    }

    /// 一个 commit 的 tree 与它 message 里记的没捕获的路径。
    fn snapshot_of(&self, commit: &str) -> Result<(String, Vec<Uncaptured>), GitError> {
        let mut c = self.shadow();
        c.args(["rev-parse", "--verify", "-q"])
            .arg(format!("{commit}^{{tree}}"));
        let tree = line(run(c)?);
        let mut c = self.shadow();
        c.args(["log", "-1", "--format=%s", commit]);
        let uncaptured = parse(&line(run(c)?)).map(|p| p.1).unwrap_or_default();
        Ok((tree, uncaptured))
    }

    fn record(
        &self,
        meta: &TurnMeta,
        side: &str,
        tree: &str,
        uncaptured: &[Uncaptured],
    ) -> Result<String, GitError> {
        let name = Shadow::turn_ref(meta, side)?;
        let commit = self.commit_tree(tree, &message(meta, uncaptured))?;
        self.set_ref(&name, &commit)?;
        Ok(commit)
    }

    /// 开始一轮：拍基准快照。
    pub fn begin_turn(&self, meta: &TurnMeta) -> Result<Turn, GitError> {
        Shadow::turn_ref(meta, "base")?;
        // 全程持锁：对象写进去到被 ref 钉住之间不能让 gc 插进来（审查 C1）。
        let _lock = Lock::take(&self.dir)?;
        let (tree, uncaptured) = self.stage_locked()?;
        let base = self.record(meta, "base", &tree, &uncaptured)?;
        Ok(Turn {
            meta: meta.clone(),
            base,
            head: None,
            uncaptured,
        })
    }

    /// 开始一轮，基准用已有的一张快照（上一轮的结束快照）：同一个 tree 的新 commit。
    pub fn begin_turn_at(&self, meta: &TurnMeta, commit: &str) -> Result<Turn, GitError> {
        Shadow::turn_ref(meta, "base")?;
        let _lock = Lock::take(&self.dir)?;
        let (tree, uncaptured) = self.snapshot_of(commit)?;
        let base = self.record(meta, "base", &tree, &uncaptured)?;
        Ok(Turn {
            meta: meta.clone(),
            base,
            head: None,
            uncaptured,
        })
    }

    fn finish(
        &self,
        meta: &TurnMeta,
        tree: &str,
        uncaptured: Vec<Uncaptured>,
    ) -> Result<Turn, GitError> {
        let base_ref = Shadow::turn_ref(meta, "base")?;
        let base = self.read_ref(&base_ref).ok_or_else(|| {
            failed(
                "end turn",
                tr!("回合 {pane}/{n} 没有基准", pane = meta.pane, n = meta.n),
            )
        })?;
        let (_, base_uncaptured) = self.snapshot_of(&base)?;
        let head = self.record(meta, "head", tree, &uncaptured)?;
        Ok(Turn {
            meta: meta.clone(),
            base,
            head: Some(head),
            uncaptured: union(&base_uncaptured, &uncaptured),
        })
    }

    /// 结束一轮：拍结束快照。
    pub fn end_turn(&self, meta: &TurnMeta) -> Result<Turn, GitError> {
        Shadow::turn_ref(meta, "head")?;
        let _lock = Lock::take(&self.dir)?;
        let (tree, uncaptured) = self.stage_locked()?;
        self.finish(meta, &tree, uncaptured)
    }

    /// 结束一轮，结束快照用已有的一张（被下一轮的开始收尾）。
    pub fn end_turn_at(&self, meta: &TurnMeta, commit: &str) -> Result<Turn, GitError> {
        Shadow::turn_ref(meta, "head")?;
        let _lock = Lock::take(&self.dir)?;
        let (tree, uncaptured) = self.snapshot_of(commit)?;
        self.finish(meta, &tree, uncaptured)
    }

    /// 记录在案的回合，按 (pane, n) 升序；`pane` 为 None 时是所有 pane 的。
    pub fn turns(&self, pane: Option<&str>) -> Result<Vec<Turn>, GitError> {
        let pattern = match pane {
            Some(p) => {
                check_pane(p)?;
                format!("{PREFIX}/{p}/")
            }
            None => format!("{PREFIX}/"),
        };
        let mut c = self.shadow();
        c.args([
            "for-each-ref",
            "--format=%(refname) %(objectname) %(contents:subject)",
            &pattern,
        ]);
        let out = run(c)?;
        // (pane, n) → (base, head)，各带解析出的元数据。
        type Side = (String, TurnMeta, Vec<Uncaptured>);
        let mut found: BTreeMap<(String, u64), (Option<Side>, Option<Side>)> = BTreeMap::new();
        for l in String::from_utf8_lossy(&out).lines() {
            let mut parts = l.splitn(3, ' ');
            let (Some(name), Some(commit), Some(msg)) = (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            let mut segs = name.rsplit('/');
            let (Some(side), Some(n), Some(pane)) = (segs.next(), segs.next(), segs.next()) else {
                continue;
            };
            let (Ok(n), Some((meta, uncaptured))) = (n.parse::<u64>(), parse(msg)) else {
                continue;
            };
            let slot = found.entry((pane.to_string(), n)).or_default();
            let value = Some((commit.to_string(), meta, uncaptured));
            match side {
                "base" => slot.0 = value,
                "head" => slot.1 = value,
                _ => {}
            }
        }
        Ok(found
            .into_values()
            .filter_map(|(base, head)| {
                let (base, base_meta, base_unc) = base?;
                Some(match head {
                    Some((head, meta, unc)) => Turn {
                        meta,
                        base,
                        head: Some(head),
                        uncaptured: union(&base_unc, &unc),
                    },
                    None => Turn {
                        meta: base_meta,
                        base,
                        head: None,
                        uncaptured: base_unc,
                    },
                })
            })
            .collect())
    }

    fn delete_turn(&self, pane: &str, n: u64) -> Result<(), GitError> {
        for side in ["base", "head"] {
            let mut c = self.shadow();
            c.args(["update-ref", "-d", &format!("{PREFIX}/{pane}/{n}/{side}")]);
            run(c)?;
        }
        Ok(())
    }

    /// 只留这个 pane 最新的 `keep` 轮；返回删掉的轮数。
    pub fn prune(&self, pane: &str, keep: usize) -> Result<usize, GitError> {
        let all = self.turns(Some(pane))?;
        let extra = all.len().saturating_sub(keep);
        for t in &all[..extra] {
            self.delete_turn(pane, t.meta.n)?;
        }
        Ok(extra)
    }

    /// 删掉一个 pane 的全部回合。
    pub fn drop_pane(&self, pane: &str) -> Result<(), GitError> {
        self.prune(pane, 0).map(drop)
    }

    /// 清理影子仓库里不再被引用的对象（只动影子仓库）。
    /// 持锁进行（不和快照并发）；先把每个工作区的专用 index 钉成一个 ref——`git gc` 只保护
    /// 当前 index 引用的对象，别的 worktree 的 index 里的对象会被删掉（审查 C1）。
    pub fn gc(&self) -> Result<(), GitError> {
        let _lock = Lock::take(&self.dir)?;
        for entry in std::fs::read_dir(&self.dir)?.filter_map(Result::ok) {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(key) = name.strip_prefix("index-").filter(|k| !k.contains('.')) else {
                continue;
            };
            let mut c = self.shadow();
            c.env("GIT_INDEX_FILE", crate::cmd::plain(&entry.path()))
                .arg("write-tree");
            // 这个 index 已经缺对象（用户那边 gc 过）：钉不了就算了，下次快照会重建它。
            if let Ok(out) = run(c) {
                self.set_ref(&format!("refs/berth/index/{key}"), &line(out))?;
            }
        }
        let mut c = self.shadow();
        c.args(["gc", "--prune=now", "--quiet"]);
        run(c).map(drop)
    }

    /// 这个 commit 需要的对象是否都还在（用户改写历史后 gc 会让经 alternates 引用的对象消失）。
    pub fn is_complete(&self, commit: &str) -> Result<bool, GitError> {
        let mut c = self.shadow();
        c.args(["rev-list", "--objects", "--missing=print", commit]);
        match run(c) {
            Ok(out) => Ok(!String::from_utf8_lossy(&out)
                .lines()
                .any(|l| l.starts_with('?'))),
            // commit 或它的 tree 本身就读不到。
            Err(GitError::Failed { .. }) => Ok(false),
            Err(e) => Err(e),
        }
    }
}
