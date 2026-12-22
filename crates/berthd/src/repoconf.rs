//! 仓库的 `berth.toml`（S3c 规格 5.5）：worktree 的准备 / 收尾命令、默认 pane、共享目录，与捕获配置。
//! 只读主 checkout 里的那一份。解析失败当作空并给出原因；未知的键忽略并提示。

use berth_i18n::tr;
use std::path::Path;

use sha2::{Digest, Sha256};

/// `[capture] max_file_bytes` 的上限。
pub const MAX_FILE_LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    pub title: String,
    pub command: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoConf {
    pub setup: Vec<String>,
    pub archive: Vec<String>,
    pub shared_dirs: Vec<String>,
    /// `agent_start = "immediately"`：默认 pane 不等准备命令结束。
    pub agent_start_immediately: bool,
    pub tabs: Vec<Tab>,
    /// 新建 worktree 时写时复制过去的目录；文件系统不支持就跳过。
    pub clone_dirs: Vec<String>,
    pub capture: berth_git::Capture,
    /// 快捷命令（规格 E）。
    pub commands: Vec<berth_client::commands::Command>,
    /// 给用户看的问题（解析错误、未知的键、超限）。
    pub warnings: Vec<String>,
}

/// 一条仓库命令（规格 5.6）：种类 `setup` / `archive` / `tab:<title>`。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoCommand {
    pub kind: String,
    pub text: String,
    /// sha256(种类 + NUL + 文本) 的十六进制。
    pub hash: String,
}

impl RepoCommand {
    pub fn new(kind: &str, text: &str) -> RepoCommand {
        let mut h = Sha256::new();
        h.update(kind.as_bytes());
        h.update([0]);
        h.update(text.as_bytes());
        let hash = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
        RepoCommand {
            kind: kind.into(),
            text: text.into(),
            hash,
        }
    }
}

fn strings(v: &toml::Value, key: &str, warnings: &mut Vec<String>) -> Vec<String> {
    match v.as_array() {
        Some(a) => a
            .iter()
            .filter_map(|x| match x.as_str() {
                Some(s) => Some(s.to_string()),
                None => {
                    warnings.push(tr!("berth.toml：{key} 里只能是字符串", key = key));
                    None
                }
            })
            .collect(),
        None => {
            warnings.push(tr!("berth.toml：{key} 应该是字符串数组", key = key));
            Vec::new()
        }
    }
}

/// 解析一份 `berth.toml` 的文本。
pub fn parse(text: &str) -> RepoConf {
    let mut c = RepoConf::default();
    let table: toml::Table = match text.parse() {
        Ok(t) => t,
        Err(e) => {
            let msg = e.to_string();
            let first = msg.lines().next().unwrap_or("").trim().to_string();
            c.warnings.push(tr!(
                "berth.toml 解析失败（整份忽略）：{first}",
                first = first
            ));
            return c;
        }
    };
    for (k, v) in &table {
        match k.as_str() {
            "worktree" => match v.as_table() {
                Some(w) => worktree_section(w, &mut c),
                None => c
                    .warnings
                    .push(tr!("berth.toml：[worktree] 应该是一个表").into()),
            },
            "capture" => match v.as_table() {
                Some(t) => capture_section(t, &mut c),
                None => c
                    .warnings
                    .push(tr!("berth.toml：[capture] 应该是一个表").into()),
            },
            "commands" => {
                let (list, problems) = berth_client::commands::parse(v);
                c.commands = list;
                let named = problems.into_iter().map(|w| tr!("berth.toml：{w}", w = w));
                c.warnings.extend(named);
            }
            other => c
                .warnings
                .push(tr!("berth.toml：不认识的 [{other}]（忽略）", other = other)),
        }
    }
    c
}

fn worktree_section(w: &toml::Table, c: &mut RepoConf) {
    for (k, v) in w {
        let key = format!("worktree.{k}");
        match k.as_str() {
            "setup" => c.setup = strings(v, &key, &mut c.warnings),
            "archive" => c.archive = strings(v, &key, &mut c.warnings),
            "shared_dirs" => c.shared_dirs = strings(v, &key, &mut c.warnings),
            "clone_dirs" => c.clone_dirs = strings(v, &key, &mut c.warnings),
            "agent_start" => match v.as_str() {
                Some("immediately") => c.agent_start_immediately = true,
                Some("wait-for-setup") => c.agent_start_immediately = false,
                _ => c.warnings.push(
                    tr!("berth.toml：agent_start 只能是 \"wait-for-setup\" 或 \"immediately\"")
                        .into(),
                ),
            },
            "default_tabs" => match v.as_array() {
                Some(tabs) => {
                    for t in tabs {
                        let title = t.get("title").and_then(toml::Value::as_str);
                        let command = t.get("command").and_then(toml::Value::as_str);
                        match (title, command) {
                            (Some(title), Some(command)) if !title.is_empty() => c.tabs.push(Tab {
                                title: title.into(),
                                command: command.into(),
                            }),
                            _ => c.warnings.push(
                                tr!("berth.toml：default_tabs 的每一项要有 title 与 command")
                                    .into(),
                            ),
                        }
                    }
                }
                None => c
                    .warnings
                    .push(tr!("berth.toml：default_tabs 应该是 [[worktree.default_tabs]]").into()),
            },
            other => c.warnings.push(tr!(
                "berth.toml：不认识的 worktree.{other}（忽略）",
                other = other
            )),
        }
    }
}

fn capture_section(t: &toml::Table, c: &mut RepoConf) {
    for (k, v) in t {
        match k.as_str() {
            "extra_secret_patterns" => {
                c.capture.extra_secret_patterns =
                    strings(v, "capture.extra_secret_patterns", &mut c.warnings);
            }
            "max_file_bytes" => match v.as_integer().and_then(|n| u64::try_from(n).ok()) {
                Some(n) if n > MAX_FILE_LIMIT => {
                    c.warnings.push(tr!(
                        "berth.toml：max_file_bytes 最大 {MAX_FILE_LIMIT}，已按上限处理",
                        MAX_FILE_LIMIT = MAX_FILE_LIMIT
                    ));
                    c.capture.max_file = MAX_FILE_LIMIT;
                }
                Some(n) => c.capture.max_file = n,
                None => c
                    .warnings
                    .push(tr!("berth.toml：max_file_bytes 应该是非负整数").into()),
            },
            other => c.warnings.push(tr!(
                "berth.toml：不认识的 capture.{other}（忽略）",
                other = other
            )),
        }
    }
}

/// 读主 checkout 根目录的 `berth.toml`；没有文件 = 默认。
pub fn load(main: &Path) -> RepoConf {
    match std::fs::read_to_string(main.join("berth.toml")) {
        Ok(text) => parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => RepoConf::default(),
        Err(e) => RepoConf {
            warnings: vec![tr!("berth.toml 读不了：{e}", e = e)],
            ..RepoConf::default()
        },
    }
}

impl RepoConf {
    /// 新建 worktree 时要执行的仓库命令：准备命令与默认 pane。
    pub fn commands_for_new(&self) -> Vec<RepoCommand> {
        self.setup
            .iter()
            .map(|s| RepoCommand::new("setup", s))
            .chain(
                self.tabs
                    .iter()
                    .map(|t| RepoCommand::new(&format!("tab:{}", t.title), &t.command)),
            )
            .collect()
    }

    pub fn archive_commands(&self) -> Vec<RepoCommand> {
        self.archive
            .iter()
            .map(|s| RepoCommand::new("archive", s))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"
[worktree]
setup = ["pnpm install --offline", "make gen"]
archive = ["docker compose down"]
shared_dirs = [".cache/huggingface"]
agent_start = "immediately"
clone_dirs = ["node_modules"]

[[worktree.default_tabs]]
title = "dev"
command = "pnpm dev"

[capture]
extra_secret_patterns = ["*.p12"]
max_file_bytes = 2097152
"#;

    #[test]
    fn all_fields() {
        let c = parse(FULL);
        assert_eq!(c.setup, ["pnpm install --offline", "make gen"]);
        assert_eq!(c.archive, ["docker compose down"]);
        assert_eq!(c.shared_dirs, [".cache/huggingface"]);
        assert!(c.agent_start_immediately);
        assert_eq!(
            c.tabs,
            [Tab {
                title: "dev".into(),
                command: "pnpm dev".into()
            }]
        );
        assert_eq!(c.capture.extra_secret_patterns, ["*.p12"]);
        assert_eq!(c.capture.max_file, 2 * 1024 * 1024);
        assert_eq!(c.clone_dirs, ["node_modules"]);
        assert!(c.warnings.is_empty(), "{:?}", c.warnings);
        let cmds = c.commands_for_new();
        let kinds: Vec<&str> = cmds.iter().map(|c| c.kind.as_str()).collect();
        assert_eq!(kinds, ["setup", "setup", "tab:dev"]);
    }

    #[test]
    fn missing_file_and_defaults() {
        let dir = std::env::temp_dir().join(format!("rc-none-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let c = load(&dir);
        assert_eq!(c, RepoConf::default());
        assert!(!c.agent_start_immediately);
        assert_eq!(c.capture.max_file, berth_git::MAX_FILE);
    }

    #[test]
    fn syntax_errors_and_unknown_keys() {
        let c = parse("[worktree\nsetup = 1");
        assert!(c.setup.is_empty());
        assert!(
            c.warnings[0].starts_with("berth.toml 解析失败"),
            "{:?}",
            c.warnings
        );
        assert!(c.warnings[0].contains("line"), "{:?}", c.warnings);
        let c = parse("[worktree]\nsetup = \"x\"\nwat = 1\n[commandz]\n");
        assert!(c.warnings.iter().any(|w| w.contains("字符串数组")));
        assert!(c.warnings.iter().any(|w| w.contains("worktree.wat")));
        assert!(c.warnings.iter().any(|w| w.contains("[commandz]")));
    }

    #[test]
    fn max_file_is_capped() {
        let c = parse("[capture]\nmax_file_bytes = 999999999\n");
        assert_eq!(c.capture.max_file, MAX_FILE_LIMIT);
        assert_eq!(c.warnings.len(), 1);
    }

    #[test]
    fn hash_changes_with_text_and_kind() {
        let a = RepoCommand::new("setup", "make");
        assert_eq!(a, RepoCommand::new("setup", "make"));
        assert_ne!(a.hash, RepoCommand::new("setup", "make all").hash);
        assert_ne!(a.hash, RepoCommand::new("archive", "make").hash);
        assert_eq!(a.hash.len(), 64);
    }
}
