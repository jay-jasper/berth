//! 提示词库（ADE F1）：全局 `<配置目录>/prompts/*.md` 与仓库 `.berth/prompts/*.md`，同名时仓库的优先。
//! 文件头可选一段 `---` 包起来的 `name:`、`description:`；正文里 `{{参数}}` 留给人填。

use std::path::{Path, PathBuf};

/// 一个文件最多多大（字节）。
pub const MAX_BYTES: usize = 64 * 1024;
/// 最多认多少个。
const MAX_PROMPTS: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub name: String,
    pub description: String,
    pub body: String,
}

/// 全局的那一处：配置文件旁边的 `prompts/`。
pub fn global_dir() -> Option<PathBuf> {
    Some(crate::config::default_path()?.parent()?.join("prompts"))
}

/// 仓库里的那一处。
pub fn repo_dir(root: &Path) -> PathBuf {
    root.join(".berth").join("prompts")
}

/// 按顺序读几处（后面的同名的盖掉前面的），按名字排好。读不了的、太大的、不是 `.md` 的跳过。
pub fn load(dirs: &[PathBuf]) -> Vec<Prompt> {
    let mut by_name = std::collections::BTreeMap::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        // 目录里东西再多也只看前面一些（不把几十万个文件都读进来）。
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .take(MAX_PROMPTS * 5)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "md"))
            .collect();
        files.sort();
        for f in files.into_iter().take(MAX_PROMPTS) {
            let Some(text) = read_plain(&f) else { continue };
            let stem = f
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let p = parse(&stem, &text);
            if !p.name.is_empty() {
                by_name.insert(p.name.clone(), p);
            }
        }
    }
    by_name.into_values().take(MAX_PROMPTS).collect()
}

/// 读一个普通文件（不顺着链接：仓库里的提示词是别人写的，可能指向私钥）；太大的不读。
fn read_plain(f: &Path) -> Option<String> {
    use std::io::Read;
    let link = std::fs::symlink_metadata(f).ok()?;
    if !link.file_type().is_file() {
        return None;
    }
    let file = std::fs::File::open(f).ok()?;
    let meta = file.metadata().ok()?;
    // 打开的就是刚才看的那个（中间没被换成链接、管道）。
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (meta.dev(), meta.ino()) != (link.dev(), link.ino()) {
            return None;
        }
    }
    if !meta.is_file() || meta.len() as usize > MAX_BYTES {
        return None;
    }
    let mut text = String::new();
    file.take(MAX_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= MAX_BYTES).then_some(text)
}

/// 去掉改变书写方向的字符（会把一段话藏在别处）。
pub fn no_bidi(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect()
}

/// 一次把 `{{名字}}`（名字两边可以有空格）换成给的值；值里再有 `{{…}}` 不再换。
pub fn fill(text: &str, set: &[(String, String)]) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("{{") {
        out.push_str(&rest[..at]);
        let inner = &rest[at + 2..];
        let Some(end) = inner.find("}}") else {
            out.push_str(&rest[at..]);
            return out;
        };
        let name = inner[..end].trim();
        match set.iter().find(|(k, _)| k == name) {
            Some((_, v)) => out.push_str(v),
            None => out.push_str(&rest[at..at + 2 + end + 2]),
        }
        rest = &inner[end + 2..];
    }
    out.push_str(rest);
    out
}

fn parse(stem: &str, text: &str) -> Prompt {
    let owned = no_bidi(text);
    let text = owned.as_str();
    let one_line = |s: &str| -> String {
        s.chars()
            .filter(|c| !c.is_control())
            .take(200)
            .collect::<String>()
            .trim()
            .to_string()
    };
    let (mut name, mut description) = (one_line(stem), String::new());
    let mut body = text;
    if let Some(rest) = text.strip_prefix("---\n")
        && let Some(end) = rest.find("\n---")
    {
        for line in rest[..end].lines() {
            match line.split_once(':') {
                Some(("name", v)) if !v.trim().is_empty() => name = one_line(v),
                Some(("description", v)) => description = one_line(v),
                _ => {}
            }
        }
        body = rest[end + 4..].trim_start_matches(['\r', '\n']);
    }
    Prompt {
        name,
        description,
        body: body.trim_end().to_string(),
    }
}

/// 正文里还没填的 `{{名字}}`（名字是字母、数字、`_`、`-`）。
pub fn unfilled(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("{{") {
        let inner = &rest[at + 2..];
        let Some(end) = inner.find("}}") else { break };
        let name = inner[..end].trim();
        if !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
        {
            out.push(name.to_string());
        }
        rest = &inner[end + 2..];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("berth-prompts-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn prompts_are_read_and_the_repo_wins() {
        let (global, repo) = (dir("g"), dir("r"));
        std::fs::write(global.join("review.md"), "Review {{what}} carefully.\n").unwrap();
        std::fs::write(
            global.join("fix.md"),
            "---\nname: fix-bug\ndescription: Fix a bug\n---\nFix it.\n",
        )
        .unwrap();
        std::fs::write(repo.join("review.md"), "Repo review.\n").unwrap();
        std::fs::write(repo.join("notes.txt"), "not a prompt").unwrap();
        std::fs::write(repo.join("big.md"), "x".repeat(MAX_BYTES + 1)).unwrap();
        let got = load(&[global.clone(), repo.clone()]);
        let names: Vec<_> = got.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["fix-bug", "review"]);
        assert_eq!(got[0].description, "Fix a bug");
        assert_eq!(got[0].body, "Fix it.");
        assert_eq!(got[1].body, "Repo review.");
        assert!(load(&[dir("missing").join("nope")]).is_empty());
    }

    /// 仓库里的提示词是别人写的：指向别处的链接（比如私钥）不读。
    #[cfg(unix)]
    #[test]
    fn symlinks_are_not_followed() {
        let d = dir("link");
        let secret = dir("secret").join("id_key");
        std::fs::write(&secret, "PRIVATE").unwrap();
        std::os::unix::fs::symlink(&secret, d.join("review.md")).unwrap();
        assert!(load(&[d]).is_empty());
    }

    #[test]
    fn parameters_are_filled_in_one_pass() {
        let text = "a {{x}} b {{  y }} c {{x}}";
        let set = [
            ("x".to_string(), "{{y}}".to_string()),
            ("y".to_string(), "Y".to_string()),
        ];
        assert_eq!(fill(text, &set), "a {{y}} b Y c {{y}}");
    }

    #[test]
    fn unfilled_placeholders_are_found() {
        assert_eq!(
            unfilled("Review {{what}} and {{ where }}"),
            vec!["what", "where"]
        );
        assert!(unfilled("no {{ }} here, {{a b}} either").is_empty());
    }
}
