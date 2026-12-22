//! 界面文字的中英两种（商业计划 A3）。源码里照旧写中文原文，用 [`tr!`] 包起来；当前语言是英文时，
//! 按 `en.toml` 里的对照给英文，没有对照的给原文（`tests/complete.rs` 保证每一条都有）。
//!
//! 语言：配置 `[app] language`（`auto` / `zh` / `en`）→ 环境变量 `BERTH_LANG` → 系统语言（`LC_ALL`、`LC_MESSAGES`、
//! `LANG`；macOS 再看系统偏好的第一种语言；Windows 看用户界面语言）。中文（`zh*`）以外的一律英文。
//! 没有依赖：别的 crate 都能用。

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Zh,
    En,
}

/// 0 = 还没定（第一次用时按系统定），1 = 中文，2 = 英文。
static LANG: AtomicU8 = AtomicU8::new(0);

/// 现在用哪种语言。
pub fn lang() -> Lang {
    match LANG.load(Ordering::Relaxed) {
        1 => Lang::Zh,
        2 => Lang::En,
        _ => {
            let l = detect();
            set(l);
            l
        }
    }
}

pub fn set(l: Lang) {
    LANG.store(if l == Lang::Zh { 1 } else { 2 }, Ordering::Relaxed);
}

/// 按配置的写法定：`zh`、`en`；`auto`（或空）按环境与系统。别的值：None（调用方报配置错误）。
pub fn configure(setting: &str) -> Option<Lang> {
    let l = match setting.trim() {
        "zh" => Lang::Zh,
        "en" => Lang::En,
        "" | "auto" => detect(),
        _ => return None,
    };
    set(l);
    Some(l)
}

/// `zh_CN.UTF-8`、`zh-Hans`、`en_US` 这类写法 → 语言。空的：None。
pub fn parse_locale(s: &str) -> Option<Lang> {
    let s = s.trim().to_ascii_lowercase();
    // `C.UTF-8` 之类：没说是哪种语言。
    let base = s.split(['.', '@']).next().unwrap_or("");
    if base.is_empty() || base == "c" || base == "posix" {
        return None;
    }
    Some(if s.starts_with("zh") {
        Lang::Zh
    } else {
        Lang::En
    })
}

/// 环境与系统里的语言；都看不出来：英文。
pub fn detect() -> Lang {
    if let Some(l) = std::env::var("BERTH_LANG")
        .ok()
        .as_deref()
        .and_then(parse_locale)
    {
        return l;
    }
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Some(l) = std::env::var(key).ok().as_deref().and_then(parse_locale) {
            return l;
        }
    }
    // 每次重读配置都会走到这里：系统语言只查一次（macOS 要起一个 `defaults` 进程）。
    static SYSTEM: std::sync::OnceLock<Lang> = std::sync::OnceLock::new();
    *SYSTEM.get_or_init(|| system().unwrap_or(Lang::En))
}

/// macOS：系统偏好的第一种语言（从程序坞打开的程序没有 LANG）。
#[cfg(target_os = "macos")]
fn system() -> Option<Lang> {
    let out = std::process::Command::new("defaults")
        .args(["read", "-g", "AppleLanguages"])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // 形如 `(\n    "zh-Hans-CN",\n    "en-CN"\n)`：取第一个引号里的。
    let first = text.split('"').nth(1)?;
    parse_locale(first)
}

/// Windows：用户界面语言（从开始菜单打开的程序没有 LANG）。
#[cfg(windows)]
fn system() -> Option<Lang> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // SAFETY: 没有参数，只读系统设置。
    let id = unsafe { GetUserDefaultUILanguage() };
    // 主语言 ID 0x04 = 中文。
    Some(if id & 0x3ff == 0x04 {
        Lang::Zh
    } else {
        Lang::En
    })
}

#[cfg(not(any(target_os = "macos", windows)))]
fn system() -> Option<Lang> {
    None
}

/// 英文对照表：`"中文原文" = "English"`，一行一条。`EN_CLI` 是命令行帮助（clap 的说明，来自 cli.rs 的文档注释）。
const EN: &str = include_str!("../en.toml");
const EN_CLI: &str = include_str!("../en-cli.toml");

fn table() -> &'static HashMap<String, &'static str> {
    static TABLE: OnceLock<HashMap<String, &'static str>> = OnceLock::new();
    TABLE.get_or_init(|| {
        parse(EN)
            .into_iter()
            .chain(parse(EN_CLI))
            .map(|(k, v)| (k, &*Box::leak(v.into_boxed_str())))
            .collect()
    })
}

/// 解析对照表：`"键" = "值"`，`#` 开头的是注释；字符串里认 `\"`、`\\`、`\n`、`\t`、`\r`。
pub fn parse(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, rest)) = quoted(line) else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        if let Some((v, _)) = quoted(rest.trim_start()) {
            out.push((k, v));
        }
    }
    out
}

/// 开头的一个带引号的字符串，与它后面剩下的。
fn quoted(s: &str) -> Option<(String, &str)> {
    let s = s.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, &s[i + 1..])),
            '\\' => match chars.next()?.1 {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

/// 一句话在当前语言里怎么说。
pub fn t(zh: &'static str) -> &'static str {
    match lang() {
        Lang::Zh => zh,
        Lang::En => table().get(zh).copied().unwrap_or(zh),
    }
}

/// 运行时才有的文字（命令行帮助）：当前语言是英文、对照表里有就给英文，否则原样。
pub fn lookup(zh: &str) -> String {
    match lang() {
        Lang::Zh => zh.to_string(),
        Lang::En => table()
            .get(zh)
            .map_or_else(|| zh.to_string(), |s| s.to_string()),
    }
}

/// 命令行帮助的对照表（给 berth-cli 的完整性测试）。
pub fn cli_table() -> Vec<(String, String)> {
    parse(EN_CLI)
}

/// 带参数的：模板里的 `{名字}` 换成值（先翻译模板）；`{{`、`}}` 是 `{`、`}` 本身，和 `format!` 一样。
/// 从左到右只过一遍：换进去的值里有 `{名字}` 也不再换（值可能来自 agent，比如要用户批准的代码）。
pub fn tf(zh: &'static str, args: &[(&str, &dyn std::fmt::Display)]) -> String {
    let template = t(zh);
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(i) = rest.find(['{', '}']) {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        if rest.starts_with("{{") || rest.starts_with("}}") {
            out.push_str(&rest[..1]);
            rest = &rest[2..];
            continue;
        }
        let named = rest
            .strip_prefix('{')
            .and_then(|r| r.split_once('}'))
            .and_then(|(name, after)| {
                let (_, v) = args.iter().find(|(n, _)| *n == name)?;
                Some((v.to_string(), after))
            });
        match named {
            Some((value, after)) => {
                out.push_str(&value);
                rest = after;
            }
            None => {
                out.push_str(&rest[..1]);
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// `tr!("中文")` → `&'static str`；`tr!("没有 {id}", id = x)` → `String`。
#[macro_export]
macro_rules! tr {
    ($zh:literal) => {
        $crate::t($zh)
    };
    ($zh:literal, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::tf($zh, &[$((stringify!($name), &$value as &dyn ::std::fmt::Display)),+])
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_formats() {
        let t =
            parse("# 注释\n\"你好\" = \"Hello\"\n\"引号 \\\"x\\\"\" = \"quote \\\"x\\\"\\n\"\n");
        assert_eq!(t[0], ("你好".into(), "Hello".into()));
        assert_eq!(t[1], ("引号 \"x\"".into(), "quote \"x\"\n".into()));
        assert_eq!(parse_locale("zh_CN.UTF-8"), Some(Lang::Zh));
        assert_eq!(parse_locale("zh-Hans"), Some(Lang::Zh));
        assert_eq!(parse_locale("en_US.UTF-8"), Some(Lang::En));
        assert_eq!(parse_locale("C"), None);
        assert_eq!(parse_locale("C.UTF-8"), None);
        assert_eq!(configure("klingon"), None);
        set(Lang::Zh);
        assert_eq!(tr!("没有 {id}", id = 3), "没有 3");
        // 值里的 {名字} 不再换；{{ }} 是括号本身。
        assert_eq!(
            tr!("{head}…{tail}", head = "x{tail}", tail = "y"),
            "x{tail}…y"
        );
        assert_eq!(tr!("{{{name}}} 与 {", name = "a"), "{a} 与 {");
    }
}
