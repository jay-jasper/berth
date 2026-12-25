//! 源码里的每一个 `tr!("…")` 在 en.toml 里都有英文；en.toml 里没有没人用的；两边的 `{占位}` 一样。

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// 一个 Rust 字符串字面量（开头的 `"` 之后）读到结尾，按 Rust 的转义还原。
fn literal(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                '0' => out.push('\0'),
                '\n' => {
                    // 续行：跳过下一行开头的空白。
                    let rest: String = chars.clone().collect();
                    let skip = rest.len() - rest.trim_start().len();
                    for _ in 0..rest[..skip].chars().count() {
                        chars.next();
                    }
                }
                'u' => {
                    let rest: String = chars.clone().collect();
                    let end = rest.find('}')?;
                    let code = u32::from_str_radix(&rest[1..end], 16).ok()?;
                    out.push(char::from_u32(code)?);
                    for _ in 0..=end {
                        chars.next();
                    }
                }
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

fn scan(dir: &Path, found: &mut BTreeMap<String, String>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            scan(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            // rustc 把源码里的 \r\n 当成 \n（Windows 上检出的是 \r\n）。
            let text = std::fs::read_to_string(&path)
                .unwrap()
                .replace("\r\n", "\n");
            // `t!("…")`：设置项的名字与说明（settings_pages 里，原文与译文一起记着，搜索两样都搜）。
            let hits = text
                .match_indices("tr!(")
                .map(|(i, _)| (i, 4))
                .chain(text.match_indices("t!(").map(|(i, _)| (i, 3)));
            for (i, len) in hits {
                // `include_str!(`、`assert!(` 这类不算：前面得是单词的边界。
                let before = text[..i].chars().next_back();
                if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let rest = text[i + len..].trim_start();
                let Some(rest) = rest.strip_prefix('"') else {
                    continue;
                };
                if let Some(key) = literal(rest) {
                    found.insert(key, path.display().to_string());
                }
            }
        }
    }
}

fn holes(s: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = s;
    while let Some(i) = rest.find('{') {
        rest = &rest[i + 1..];
        if let Some(j) = rest.find('}') {
            let name = &rest[..j];
            if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                out.insert(name.to_string());
            }
            rest = &rest[j + 1..];
        }
    }
    out
}

#[test]
fn every_string_has_english() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut used = BTreeMap::new();
    for entry in std::fs::read_dir(crates).unwrap().flatten() {
        // 这个 crate 自己的测试与文档不算。
        if entry.file_name() == "berth-i18n" {
            continue;
        }
        let src = entry.path().join("src");
        if src.is_dir() {
            scan(&src, &mut used);
        }
    }
    let table: BTreeMap<String, String> = berth_i18n::parse(include_str!("../en.toml"))
        .into_iter()
        .collect();
    let missing: Vec<String> = used
        .iter()
        .filter(|(k, _)| !table.contains_key(*k))
        .map(|(k, at)| format!("{k:?}  ({at})"))
        .collect();
    assert!(
        missing.is_empty(),
        "no English for:\n{}",
        missing.join("\n")
    );
    let stale: Vec<&String> = table.keys().filter(|k| !used.contains_key(*k)).collect();
    assert!(stale.is_empty(), "unused entries in en.toml: {stale:?}");
    for (k, v) in &table {
        assert_eq!(holes(k), holes(v), "placeholders differ: {k:?} → {v:?}");
        assert!(!v.trim().is_empty(), "empty English for {k:?}");
    }
}
