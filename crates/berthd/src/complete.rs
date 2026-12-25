//! 现代输入框的补全（终端像 Mac 的 spec B5）：在 daemon 这边做（远端的 pane 补的就是远端的文件、命令）。
//! 第一个词：`$PATH` 里的命令；常用命令的第二个词：子命令；git 的分支、`npm run` 的脚本、make 的目标、
//! ssh 的主机名；其余：文件与目录（照 pane 的当前目录）。

use std::path::{Path, PathBuf};

/// 常用命令的子命令。
const SUBCOMMANDS: &[(&str, &[&str])] = &[
    (
        "git",
        &[
            "add",
            "bisect",
            "blame",
            "branch",
            "checkout",
            "cherry-pick",
            "clean",
            "clone",
            "commit",
            "diff",
            "fetch",
            "init",
            "log",
            "merge",
            "mv",
            "pull",
            "push",
            "rebase",
            "reflog",
            "remote",
            "reset",
            "restore",
            "revert",
            "rm",
            "show",
            "stash",
            "status",
            "switch",
            "tag",
            "worktree",
        ],
    ),
    (
        "cargo",
        &[
            "add", "bench", "build", "check", "clean", "clippy", "doc", "fmt", "init", "install",
            "metadata", "new", "publish", "remove", "run", "search", "test", "tree", "update",
        ],
    ),
    (
        "npm",
        &[
            "audit",
            "build",
            "ci",
            "exec",
            "init",
            "install",
            "link",
            "ls",
            "outdated",
            "publish",
            "run",
            "start",
            "test",
            "uninstall",
            "update",
        ],
    ),
    (
        "docker",
        &[
            "build", "compose", "exec", "images", "inspect", "kill", "logs", "network", "ps",
            "pull", "push", "rm", "rmi", "run", "start", "stop", "system", "volume",
        ],
    ),
    (
        "kubectl",
        &[
            "apply",
            "config",
            "create",
            "delete",
            "describe",
            "edit",
            "exec",
            "explain",
            "get",
            "logs",
            "port-forward",
            "rollout",
            "scale",
            "top",
        ],
    ),
    (
        "brew",
        &[
            "cleanup",
            "doctor",
            "info",
            "install",
            "list",
            "outdated",
            "search",
            "services",
            "tap",
            "uninstall",
            "update",
            "upgrade",
        ],
    ),
];

/// 最多给这么多个候选。
const MAX: usize = 100;

/// `text` 里光标（字节位置）所在的词从哪里开始，和它前面的词。
fn split(text: &str, caret: usize) -> (usize, Vec<&str>) {
    let caret = caret.min(text.len());
    let head = &text[..caret];
    // 空白可能是多字节的（全角空格）：跳过整个字。
    let from = head
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(i, c)| i + c.len_utf8());
    (from, head[..from].split_whitespace().collect())
}

fn starts(items: impl IntoIterator<Item = String>, prefix: &str) -> Vec<String> {
    let mut v: Vec<String> = items
        .into_iter()
        .filter(|s| s.starts_with(prefix))
        .collect();
    v.sort();
    v.dedup();
    v.truncate(MAX);
    v
}

/// 补全：(替换的起点, 候选)。`cwd`：pane 的当前目录。
pub fn complete(text: &str, caret: usize, cwd: &Path) -> (usize, Vec<String>) {
    let (from, words) = split(text, caret);
    let prefix = &text[from..caret.min(text.len())];
    let Some(cmd) = words.first().copied() else {
        return (
            from,
            starts(commands().into_iter().map(|c| c + " "), prefix),
        );
    };
    let sub = words.get(1).copied();
    let with_space = |v: Vec<String>| v.into_iter().map(|s| s + " ").collect::<Vec<_>>();
    let items = match (cmd, sub, words.len()) {
        (_, None, 1) if SUBCOMMANDS.iter().any(|(c, _)| *c == cmd) => {
            let subs = SUBCOMMANDS
                .iter()
                .find(|(c, _)| *c == cmd)
                .map_or(&[][..], |(_, s)| s);
            with_space(starts(subs.iter().map(|s| s.to_string()), prefix))
        }
        (
            "git",
            Some("checkout" | "switch" | "merge" | "rebase" | "branch" | "diff" | "log"),
            _,
        ) if !prefix.starts_with('-') => with_space(starts(git_branches(cwd), prefix)),
        ("npm" | "pnpm" | "yarn" | "bun", Some("run"), 2) => {
            with_space(starts(npm_scripts(cwd), prefix))
        }
        ("make", _, _) if !prefix.contains('/') => with_space(starts(make_targets(cwd), prefix)),
        ("ssh" | "mosh" | "sftp", _, _) if !prefix.contains('/') => {
            with_space(starts(ssh_hosts(), prefix))
        }
        _ => Vec::new(),
    };
    if !items.is_empty() {
        return (from, items);
    }
    (from, files(prefix, cwd))
}

/// `$PATH` 里能执行的、常用的 shell 内建命令（30 秒内用上次扫的：每按一次 Tab 都扫 `$PATH` 太慢）。
fn commands() -> Vec<String> {
    static CACHE: std::sync::Mutex<Option<(std::time::Instant, Vec<String>)>> =
        std::sync::Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, list)) = cache.as_ref()
        && at.elapsed() < std::time::Duration::from_secs(30)
    {
        return list.clone();
    }
    let list = scan_commands();
    *cache = Some((std::time::Instant::now(), list.clone()));
    list
}

fn scan_commands() -> Vec<String> {
    let mut out: Vec<String> = [
        "cd", "export", "source", "alias", "unset", "exit", "history",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let path = std::env::var_os("PATH").unwrap_or_default();
    for dir in std::env::split_paths(&path) {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            if executable(&e.path()) {
                out.push(e.file_name().to_string_lossy().into_owned());
            }
        }
    }
    out
}

#[cfg(unix)]
fn executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable(p: &Path) -> bool {
    p.extension().is_some_and(|e| {
        ["exe", "cmd", "bat", "com"]
            .iter()
            .any(|x| e.eq_ignore_ascii_case(x))
    })
}

/// 文件与目录：`prefix` 里最后一个 `/` 前面是目录（`~` 换成家目录），后面是名字的开头。目录后面加 `/`。
fn files(prefix: &str, cwd: &Path) -> Vec<String> {
    let (dir_part, name) = match prefix.rfind('/') {
        Some(i) => (&prefix[..=i], &prefix[i + 1..]),
        None => ("", prefix),
    };
    let dir: PathBuf = match dir_part {
        "" => cwd.to_path_buf(),
        d if d.starts_with("~/") => home().join(&d[2..]),
        d if Path::new(d).is_absolute() => PathBuf::from(d),
        d => cwd.join(d),
    };
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out: Vec<String> = rd
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            if !n.starts_with(name) || (n.starts_with('.') && !name.starts_with('.')) {
                return None;
            }
            let is_dir = e.path().is_dir();
            // 名字里的空格、引号之类转义（shell 才认得是一个词）。
            let n: String = n
                .chars()
                .flat_map(|c| match c {
                    ' ' | '\'' | '"' | '\\' | '(' | ')' | '&' | ';' | '$' | '`' => vec!['\\', c],
                    c => vec![c],
                })
                .collect();
            Some(format!("{dir_part}{n}{}", if is_dir { "/" } else { " " }))
        })
        .collect();
    out.sort();
    out.truncate(MAX);
    out
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

/// 本地分支与远端分支（远端的去掉 `origin/HEAD`）。
fn git_branches(cwd: &Path) -> Vec<String> {
    // 最多等 2 秒（网络盘、超大仓库）：补全不能卡住。
    let child = std::process::Command::new("git")
        .args([
            "for-each-ref",
            "--format=%(refname:short)",
            "refs/heads",
            "refs/remotes",
        ])
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        return Vec::new();
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while matches!(child.try_wait(), Ok(None)) {
        if std::time::Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Vec::new();
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    match child.wait_with_output() {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
            .lines()
            .filter(|l| !l.ends_with("/HEAD"))
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    }
}

/// package.json 里的 scripts。
fn npm_scripts(cwd: &Path) -> Vec<String> {
    std::fs::read_to_string(cwd.join("package.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| {
            v["scripts"]
                .as_object()
                .map(|o| o.keys().cloned().collect())
        })
        .unwrap_or_default()
}

/// Makefile 里的目标（`名字:` 开头的行，不算 `.PHONY` 之类和变量赋值）。
fn make_targets(cwd: &Path) -> Vec<String> {
    let text = ["Makefile", "makefile", "GNUmakefile"]
        .iter()
        .find_map(|f| std::fs::read_to_string(cwd.join(f)).ok())
        .unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let (name, rest) = l.split_once(':')?;
            let ok = !name.is_empty()
                && !name.starts_with(['.', '\t', ' ', '#'])
                && !rest.starts_with('=')
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || "-_/.".contains(c));
            ok.then(|| name.to_string())
        })
        .collect()
}

/// ~/.ssh/config 里的 `Host`（不带通配符的）。
fn ssh_hosts() -> Vec<String> {
    let text = std::fs::read_to_string(home().join(".ssh/config")).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            l.trim()
                .strip_prefix("Host ")
                .or_else(|| l.trim().strip_prefix("host "))
        })
        .flat_map(|hosts| {
            hosts
                .split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .filter(|h| !h.contains(['*', '?']))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("berth-complete-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src/deep")).unwrap();
        std::fs::write(d.join("srv.txt"), "").unwrap();
        std::fs::write(d.join(".hidden"), "").unwrap();
        std::fs::write(
            d.join("Makefile"),
            "VAR := 1\n.PHONY: all\nall: build\nbuild:\n\tcc x\n",
        )
        .unwrap();
        std::fs::write(
            d.join("package.json"),
            r#"{"scripts":{"dev":"vite","test":"vitest"}}"#,
        )
        .unwrap();
        d
    }

    /// 文件与目录：目录加 /、文件加空格；只替换光标所在的词；点开头的要打了点才给。
    #[test]
    fn files_and_dirs() {
        let d = tmp("files");
        assert_eq!(
            complete("cat sr", 6, &d),
            (4, vec!["src/".into(), "srv.txt ".into()])
        );
        assert_eq!(complete("ls src/d", 8, &d), (3, vec!["src/deep/".into()]));
        assert!(
            complete("cat ", 4, &d)
                .1
                .iter()
                .all(|f| !f.starts_with('.'))
        );
        assert_eq!(complete("cat .h", 6, &d).1, [".hidden "]);
        std::fs::write(d.join("my file.txt"), "").unwrap();
        assert_eq!(complete("cat my", 6, &d).1, ["my\\ file.txt "]);
        // 全角空格隔开也不出错。
        assert_eq!(complete("cat\u{3000}sr", 8, &d).0, 6);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 子命令、npm 脚本、make 目标。
    #[test]
    fn subcommands_scripts_targets() {
        let d = tmp("subs");
        assert_eq!(
            complete("git sta", 7, &d),
            (4, vec!["stash ".into(), "status ".into()])
        );
        assert_eq!(complete("npm run d", 9, &d).1, ["dev "]);
        assert_eq!(complete("make b", 6, &d).1, ["build "]);
        assert_eq!(complete("make ", 5, &d).1, ["all ", "build "]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// 第一个词：命令（`$PATH` 里有的、内建的）。
    #[test]
    fn first_word_is_a_command() {
        let (from, items) = complete("c", 1, Path::new("/"));
        assert_eq!(from, 0);
        assert!(items.contains(&"cd ".to_string()), "{items:?}");
    }
}
