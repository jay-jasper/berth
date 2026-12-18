//! 把一条命令交给 agent（S6a）：拼成给 agent 看的一段话，去掉像密钥的东西。纯函数。

/// 最多带多少行、多少字节的输出（失败的原因多半在最后）。
pub const MAX_LINES: u64 = 200;
pub const MAX_BYTES: usize = 16 * 1024;

const HIDDEN: &str = "«已隐去»";

/// 令牌的前缀：后面至少还有这么多个令牌字符才算。
const PREFIXES: [&str; 12] = [
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "sk-",
    "xoxb-",
    "xoxp-",
    "AKIA",
    "glpat-",
    "npm_",
];
const MIN_TAIL: usize = 12;
/// 这些名字后面跟 `=` 或 `:` 的值隐去。
const KEYS: [&str; 9] = [
    "password",
    "passwd",
    "secret",
    "token",
    "api_key",
    "apikey",
    "access_key",
    "private_key",
    "client_secret",
];

fn token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '+' | '=')
}

/// 从 `from` 起一串令牌字符的结尾。
fn token_end(s: &str, from: usize) -> usize {
    s[from..]
        .char_indices()
        .find(|(_, c)| !token_char(*c))
        .map_or(s.len(), |(i, _)| from + i)
}

/// 去掉看起来像密钥的东西。返回结果与隐去了几处。宁可多隐去：这是减少意外，不是保证。
pub fn redact(text: &str) -> (String, usize) {
    let (mut out, mut hidden) = (String::with_capacity(text.len()), 0);
    let mut rest = text;
    // 私钥块整块去掉。
    while let Some(begin) = rest.find("-----BEGIN ") {
        let head = &rest[begin..];
        let line_end = head.find('\n').unwrap_or(head.len());
        if !head[..line_end].contains("PRIVATE KEY") {
            out.push_str(&rest[..begin + line_end]);
            rest = &rest[begin + line_end..];
            continue;
        }
        out.push_str(&rest[..begin]);
        out.push_str(HIDDEN);
        hidden += 1;
        rest = match head.find("-----END ") {
            Some(end) => {
                let tail = &head[end + 9..];
                &tail[tail.find("-----").map_or(tail.len(), |i| i + 5)..]
            }
            None => "",
        };
    }
    out.push_str(rest);
    let (out, n) = redact_tokens(&out);
    (out, hidden + n)
}

fn redact_tokens(text: &str) -> (String, usize) {
    let lower = text.to_ascii_lowercase();
    let (mut out, mut hidden, mut at) = (String::with_capacity(text.len()), 0, 0);
    while at < text.len() {
        let here = &text[at..];
        // 一个词的开头：前面不是令牌字符。
        let starts = text[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !token_char(c));
        let prefix = PREFIXES.iter().find(|p| {
            starts && here.starts_with(**p) && token_end(text, at) - at >= p.len() + MIN_TAIL
        });
        if prefix.is_some() {
            out.push_str(HIDDEN);
            hidden += 1;
            at = token_end(text, at);
            continue;
        }
        // `名字 = 值`、`名字: 值`、`Bearer 值`。
        // 名字可以是更长的名字的一截（`GITHUB_TOKEN`）。
        let key_starts = text[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        let named = KEYS
            .iter()
            .chain(&["authorization: bearer", "bearer"])
            .find(|k| key_starts && lower[at..].starts_with(**k));
        if let Some(name) = named {
            let len = name.len();
            let mut value = at + len;
            let skip = |s: &str, i: usize| {
                i + s[i..]
                    .chars()
                    .take_while(|c| matches!(c, ' ' | '"' | '\'' | ':' | '='))
                    .map(char::len_utf8)
                    .sum::<usize>()
            };
            let after_name = text[value..].chars().next();
            let separated = matches!(after_name, Some(' ' | ':' | '=' | '"' | '\''));
            value = skip(text, value);
            let end = token_end(text, value);
            // 要有 `=` 或 `:`（「the token was invalid」不算）；Bearer 后面跟空格就是值。
            let assigned = name.ends_with("bearer") || text[at + len..value].contains([':', '=']);
            if separated && assigned && end - value >= 4 {
                out.push_str(&text[at..value]);
                out.push_str(HIDDEN);
                hidden += 1;
                at = end;
                continue;
            }
        }
        let c = here.chars().next().expect("not at the end");
        out.push(c);
        at += c.len_utf8();
    }
    (out, hidden)
}

/// 只留最后 `MAX_LINES` 行、`MAX_BYTES` 字节（从头裁掉整行）。返回留下的与裁掉了几行。
pub fn tail(text: &str) -> (&str, usize) {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let mut start = 0;
    let lines = text.split('\n').count();
    let mut dropped = lines.saturating_sub(MAX_LINES as usize);
    for _ in 0..dropped {
        start += text[start..]
            .find('\n')
            .map_or(text.len() - start, |i| i + 1);
    }
    while text.len() - start > MAX_BYTES {
        match text[start..].find('\n') {
            Some(i) => {
                start += i + 1;
                dropped += 1;
            }
            None => {
                // 一整行就太长：留它的结尾。
                let mut cut = text.len() - MAX_BYTES;
                while !text.is_char_boundary(cut) {
                    cut += 1;
                }
                start = cut;
                break;
            }
        }
    }
    (&text[start..], dropped)
}

/// 一条命令，交给 agent 时怎么说。
pub struct Ran<'a> {
    pub dir: &'a str,
    pub command: &'a str,
    /// 还在跑时是 None。
    pub exit: Option<i32>,
    pub running: bool,
    /// None = 不知道输出是哪一段。
    pub output: Option<&'a str>,
    /// 输出前面没带上的行数（取的时候就没取的，加上裁掉的）。
    pub skipped: u64,
}

/// 给 agent 看的一段话，与隐去了几处。
pub fn message(r: &Ran) -> (String, usize) {
    let command = match r.command.trim() {
        "" => "一条命令".to_string(),
        c => format!("`{c}`"),
    };
    let dir = match r.dir {
        "" => String::new(),
        d => format!("在 {d} "),
    };
    let how = match (r.running, r.exit) {
        (true, _) => "，还在跑".to_string(),
        (false, Some(code)) => format!("，退出码 {code}"),
        (false, None) => String::new(),
    };
    let text = match r.output.map(|o| o.trim_end_matches('\n')) {
        None => format!("我{dir}跑了 {command}{how}，没有记下它的输出。\n"),
        Some("") => format!("我{dir}跑了 {command}{how}，没有输出。\n"),
        Some(out) => {
            let lines = out.split('\n').count();
            let skipped = match r.skipped {
                0 => String::new(),
                n => format!("（前面还有 {n} 行没带上）"),
            };
            // 输出里有 ``` 时围栏要更长。
            let longest = out.split(|c| c != '`').map(str::len).max().unwrap_or(0);
            let fence = "`".repeat(longest.max(2) + 1);
            format!(
                "我{dir}跑了 {command}{how}。输出的最后 {lines} 行{skipped}：\n{fence}\n{out}\n{fence}\n"
            )
        }
    };
    redact(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_hidden() {
        let cases = [
            ("token ghp_abcdefghijklmnopqrstuvwx ok", "token «已隐去» ok"),
            (
                "export GITHUB_TOKEN=abc123def456",
                "export GITHUB_TOKEN=«已隐去»",
            ),
            ("password: hunter2!", "password: «已隐去»!"),
            ("\"api_key\": \"AbCd1234\"", "\"api_key\": \"«已隐去»\""),
            (
                "Authorization: Bearer eyJhbGciOi.xx",
                "Authorization: Bearer «已隐去»",
            ),
            ("key AKIAABCDEFGHIJKLMNOP done", "key «已隐去» done"),
            (
                "a\n-----BEGIN RSA PRIVATE KEY-----\nMIIx\n-----END RSA PRIVATE KEY-----\nb",
                "a\n«已隐去»\nb",
            ),
        ];
        for (raw, want) in cases {
            assert_eq!(redact(raw).0, want, "{raw}");
        }
        assert_eq!(redact("x password=a1b2 y token=c3d4e5").1, 2);
        // 不是密钥的照旧。
        for plain in [
            "error: test sk-1 failed",
            "the token was invalid",
            "token expired at noon",
            "passwords: none set",
            "-----BEGIN CERTIFICATE-----\nMII\n-----END CERTIFICATE-----",
            "task-runner sk-learn",
            "中文 输出 没有密钥",
        ] {
            assert_eq!(redact(plain), (plain.to_string(), 0), "{plain}");
        }
    }

    #[test]
    fn only_the_end_is_kept() {
        let many: String = (0..500).map(|i| format!("line {i}\n")).collect();
        let (kept, dropped) = tail(&many);
        assert_eq!((kept.lines().count(), dropped), (200, 300));
        assert!(kept.starts_with("line 300\n") && kept.ends_with("line 499"));
        let wide: String = (0..100)
            .map(|_| format!("{}\n", "中".repeat(100)))
            .collect();
        let (kept, dropped) = tail(&wide);
        assert!(kept.len() <= MAX_BYTES && dropped > 0 && kept.starts_with('中'));
        let one = "x".repeat(20_000);
        assert_eq!(tail(&one).0.len(), MAX_BYTES);
    }

    #[test]
    fn the_message_reads_well() {
        let ran = |output, exit| Ran {
            dir: "~/src/app",
            command: "make test",
            exit,
            running: false,
            output,
            skipped: 3,
        };
        let (text, hidden) = message(&ran(Some("ok\nFAIL token=abcdef\n"), Some(2)));
        assert_eq!(
            text,
            "我在 ~/src/app 跑了 `make test`，退出码 2。输出的最后 2 行（前面还有 3 行没带上）：\n```\nok\nFAIL token=«已隐去»\n```\n"
        );
        assert_eq!(hidden, 1);
        assert!(message(&ran(None, Some(1))).0.contains("没有记下它的输出"));
        assert!(message(&ran(Some(""), Some(0))).0.contains("没有输出"));
        let (text, _) = message(&ran(Some("```rust\nx\n```"), Some(1)));
        assert!(text.contains("````\n```rust"), "{text}");
    }
}
