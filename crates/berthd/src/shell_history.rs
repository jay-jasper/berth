//! 这台机器上执行过的命令（终端像 Mac 的 spec B5、B6）：shell 集成告诉我们每条命令的字、目录、退出码，
//! 记在数据目录里（最多一万条、同样的命令只留最近一次），给现代输入框的自动建议、↑、⌃R 搜索用。
//! 和 shell 自己的 HISTFILE 无关。长得像带密码、令牌的不记。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use term_proto::msg::HistoryEntry;

/// 最多留这么多条。
const MAX: usize = 10_000;

#[derive(Debug, Default)]
pub struct History {
    /// 新的在前。
    entries: VecDeque<HistoryEntry>,
    path: Option<PathBuf>,
}

/// 长得像带了密码、令牌的命令：不记。
pub fn looks_secret(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    let words = [
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "apikey",
        "-p=",
        "authorization:",
        "sshpass",
        "--pass",
        "access_key",
        "curl -u",
        "curl --user",
    ];
    if words.iter().any(|k| t.contains(k)) {
        return true;
    }
    let mut parts = t.split_whitespace();
    let first = parts.next().unwrap_or("");
    t.split_whitespace().any(|w| {
        // `export AWS_SECRET…=x`、`FOO_KEY=…`
        w.split_once('=').is_some_and(|(k, _)| k.ends_with("_key") || k.ends_with("_pat"))
            // `mysql -phunter2`（密码紧跟在 -p 后面）
            || (matches!(first, "mysql" | "mysqldump" | "mariadb") && w.starts_with("-p") && w.len() > 2)
            // `https://user:pass@host`
            || w.split_once("://").is_some_and(|(_, rest)| {
                rest.split('/').next().is_some_and(|host| host.contains('@') && host.split('@').next().is_some_and(|u| u.contains(':')))
            })
    })
}

impl History {
    /// 从数据目录读（每行一条 JSON：text、cwd、time、exit）；读不了就是空的。
    pub fn load(data_dir: &Path) -> History {
        let path = data_dir.join("shell-history.jsonl");
        let mut entries = VecDeque::new();
        if let Ok(text) = std::fs::read_to_string(&path) {
            // 从新往旧读：同样的命令只留第一次见到的（最近的）。
            let mut seen = std::collections::HashSet::new();
            for line in text.lines().rev() {
                let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
                    continue;
                };
                let Some(t) = v["text"].as_str() else {
                    continue;
                };
                let e = HistoryEntry {
                    text: t.to_string(),
                    cwd: v["cwd"].as_str().unwrap_or_default().to_string(),
                    time_unix: v["time"].as_u64().unwrap_or(0),
                    exit: v["exit"].as_i64().unwrap_or(-1) as i32,
                };
                if seen.insert(e.text.clone()) {
                    entries.push_back(e);
                }
                if entries.len() >= MAX {
                    break;
                }
            }
        }
        entries.truncate(MAX);
        History {
            entries,
            path: Some(path),
        }
    }

    /// 记一条（空的、像带密码的不记）；同样的命令挪到最前面。写进文件（太大时整个重写一次）。
    pub fn record(&mut self, text: &str, cwd: &str, exit: Option<i32>) {
        let text = text.trim();
        if text.is_empty() || text.len() > 4096 || looks_secret(text) {
            return;
        }
        let e = HistoryEntry {
            text: text.to_string(),
            cwd: cwd.to_string(),
            time_unix: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            exit: exit.unwrap_or(-1),
        };
        self.entries.retain(|x| x.text != e.text);
        self.entries.push_front(e.clone());
        let overflow = self.entries.len() > MAX;
        self.entries.truncate(MAX);
        let Some(path) = &self.path else { return };
        let line = |e: &HistoryEntry| {
            serde_json::json!({"text": e.text, "cwd": e.cwd, "time": e.time_unix, "exit": e.exit})
                .to_string()
        };
        // 文件大了（重复的、超出的累积）：按现在的整理重写；否则只追加一行。
        let big = std::fs::metadata(path).is_ok_and(|m| m.len() > 4 << 20);
        if overflow || big {
            let all: String = self.entries.iter().rev().map(|e| line(e) + "\n").collect();
            let _ = std::fs::write(path, all);
        } else {
            use std::io::Write;
            let mut open = std::fs::OpenOptions::new();
            open.create(true).append(true);
            // 只给自己读写（命令里可能有路径、主机名之类）。
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                open.mode(0o600);
            }
            if let Ok(mut f) = open.open(path) {
                let _ = writeln!(f, "{}", line(&e));
            }
        }
    }

    /// `query` 空：最近的 `limit` 条；不空：按模糊匹配的好坏排（字挨着、在开头的靠前，同分的新的在前）。
    pub fn search(&self, query: &str, limit: usize) -> Vec<HistoryEntry> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return self.entries.iter().take(limit).cloned().collect();
        }
        let mut scored: Vec<(i64, usize, &HistoryEntry)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| score(&e.text.to_lowercase(), &q).map(|s| (s, i, e)))
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        scored
            .into_iter()
            .take(limit)
            .map(|(_, _, e)| e.clone())
            .collect()
    }
}

/// 模糊匹配：`q` 的每个字依次出现在 `text` 里才算；连着出现、从词首开始的得分高。
fn score(text: &str, q: &str) -> Option<i64> {
    if let Some(at) = text.find(q) {
        return Some(1000 - at as i64);
    }
    let mut chars = text.char_indices().peekable();
    let (mut total, mut last) = (0i64, None::<usize>);
    for qc in q.chars() {
        let (i, _) = chars.by_ref().find(|(_, c)| *c == qc)?;
        total += match last {
            Some(l) if i == l + 1 => 5,
            _ => 1,
        };
        last = Some(i);
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 记下来、再读出来一样；同样的只留最近一次；带密码的不记。
    #[test]
    fn records_persist_dedupe_and_skip_secrets() {
        let dir = std::env::temp_dir().join(format!("berth-hist-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut h = History::load(&dir);
        h.record("git status", "/w", Some(0));
        h.record("cargo test", "/w", Some(101));
        h.record("git status", "/w", Some(0));
        h.record("export GITHUB_TOKEN=abc", "/w", Some(0));
        h.record("mysql -p=hunter2", "/w", Some(0));
        h.record("mysql -uroot -phunter2", "/w", Some(0));
        h.record("git clone https://me:pw@host/x", "/w", Some(0));
        let texts = |h: &History| {
            h.search("", 10)
                .into_iter()
                .map(|e| e.text)
                .collect::<Vec<_>>()
        };
        assert_eq!(texts(&h), ["git status", "cargo test"]);
        let again = History::load(&dir);
        assert_eq!(texts(&again), ["git status", "cargo test"]);
        assert_eq!(again.search("", 10)[1].exit, 101);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 模糊搜索：连着的、在前面的靠前；字母要依次出现。
    #[test]
    fn fuzzy_search_ranks_matches() {
        let mut h = History::default();
        for t in ["docker compose up", "git commit -m x", "git checkout main"] {
            h.record(t, "/", Some(0));
        }
        let got: Vec<String> = h.search("gco", 10).into_iter().map(|e| e.text).collect();
        assert!(got.contains(&"git checkout main".to_string()), "{got:?}");
        assert_eq!(h.search("checkout", 10)[0].text, "git checkout main");
        assert!(h.search("zzz", 10).is_empty());
    }
}
