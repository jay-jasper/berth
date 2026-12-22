//! 把一条命令交给 agent（S6a）：拼成给 agent 看的一段话，去掉像密钥的东西。纯函数。

use berth_i18n::tr;
/// 最多带多少行、多少字节的输出（失败的原因多半在最后）。
pub const MAX_LINES: u64 = 200;
pub const MAX_BYTES: usize = 16 * 1024;

fn hidden_mark() -> &'static str {
    berth_i18n::tr!("«已隐去»")
}

/// 令牌的前缀：后面至少还有 `MIN_TAIL` 个令牌字符才算。
const PREFIXES: [&str; 19] = [
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "sk-",
    "sk_live_",
    "rk_live_",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xapp-",
    "AKIA",
    "ASIA",
    "AIza",
    "glpat-",
    // 下面两个另有要求（`special`）。
    "npm_",
    "eyJ",
];
const MIN_TAIL: usize = 12;
/// 名字里含这些（`DB_PASSWORD`、`STRIPE_SECRET_KEY`）、后面跟 `=` 或 `:` 的，值隐去。
const KEYS: [&str; 9] = [
    "password",
    "passwd",
    "secret",
    "token",
    "api_key",
    "apikey",
    "access_key",
    "private_key",
    "credential",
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
        out.push_str(hidden_mark());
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

/// 有的前缀还要更多证据：npm 的令牌是 36 个字母数字；JWT 有两个点。
fn special(prefix: &str, token: &str) -> bool {
    match prefix {
        "npm_" => {
            let tail = &token[4..];
            tail.len() >= 36 && tail.chars().all(|c| c.is_ascii_alphanumeric())
        }
        "eyJ" => token.matches('.').count() >= 2 && token.len() >= 30,
        _ => true,
    }
}

fn ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// 值到哪里为止：引号开头的到对应的引号；否则到空白或这几个标点。不用 `token_end`：口令里常有 `@`、`$`、`!`。
fn value_end(text: &str, from: usize, quote: Option<char>) -> usize {
    let stop = |c: char| match quote {
        Some(q) => c == q || c == '\n',
        None => c.is_whitespace() || matches!(c, '"' | '\'' | '&' | ',' | ';' | ')' | ']' | '}'),
    };
    text[from..]
        .char_indices()
        .find(|(_, c)| stop(*c))
        .map_or(text.len(), |(i, _)| from + i)
}

fn redact_tokens(text: &str) -> (String, usize) {
    let lower = text.to_ascii_lowercase();
    let (mut out, mut hidden, mut at) = (String::with_capacity(text.len()), 0, 0);
    let mut hide = |out: &mut String, keep: &str| {
        out.push_str(keep);
        out.push_str(hidden_mark());
        hidden += 1;
    };
    while at < text.len() {
        let here = &text[at..];
        // 一个词的开头：前面不是令牌字符。
        let starts = text[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !token_char(c));
        let end = token_end(text, at);
        let prefix = PREFIXES.iter().find(|p| {
            starts
                && here.starts_with(**p)
                && end - at >= p.len() + MIN_TAIL
                && special(p, &text[at..end])
        });
        if prefix.is_some() {
            hide(&mut out, "");
            at = end;
            continue;
        }
        // URL 里的口令：`scheme://user:口令@host`。
        if let Some(auth) = here.strip_prefix("://") {
            let stop = auth.find(|c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#'));
            let auth = &auth[..stop.unwrap_or(auth.len())];
            if let Some(at_sign) = auth.rfind('@')
                && let Some(colon) = auth[..at_sign].find(':')
                && colon + 1 < at_sign
            {
                hide(&mut out, &here[..3 + colon + 1]);
                at += 3 + at_sign;
                continue;
            }
        }
        // `名字 = 值`、`名字: 值`：名字可以是更长的标识符的一截（`PGPASSWORD`），但要是它的结尾。
        let named = KEYS.iter().find(|k| lower[at..].starts_with(**k));
        if let Some(name) = named {
            let after = at + name.len();
            let rest = &text[after..];
            // 只接 `_` 开头的（`SECRET_KEY`）：「passwords」「tokens」是普通的词。
            let ident_tail = match rest.starts_with('_') {
                true => rest.chars().take_while(|c| ident_char(*c)).count(),
                false => 0,
            };
            let plain_word = rest
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric());
            // `SECRET_KEY`、`TOKEN_VALUE` 这种：名字后面还接着标识符的，把它们也算进名字。
            let name_end = after + ident_tail;
            let sep: String = text[name_end..]
                .chars()
                .take_while(|c| matches!(c, ' ' | '"' | '\'' | ':' | '='))
                .collect();
            let value = name_end + sep.len();
            let quote = sep.chars().rfind(|c| matches!(c, '"' | '\''));
            let end = value_end(text, value, quote);
            if !plain_word && sep.contains([':', '=']) && end > value {
                hide(&mut out, &text[at..value]);
                at = end;
                continue;
            }
        }
        // `Bearer 值`、`Basic 值`：后面得真像一个令牌，「the bearer token was rejected」不算。
        let scheme = ["bearer ", "basic "]
            .iter()
            .find(|k| starts && lower[at..].starts_with(**k));
        if let Some(k) = scheme {
            let value = at + k.len();
            let end = token_end(text, value);
            if end - value >= 16 {
                hide(&mut out, &text[at..value]);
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
        "" => tr!("一条命令").to_string(),
        c => format!("`{c}`"),
    };
    let dir = match r.dir {
        "" => String::new(),
        d => tr!("在 {d} ", d = d),
    };
    let how = match (r.running, r.exit) {
        (true, _) => tr!("，还在跑").to_string(),
        (false, Some(code)) => tr!("，退出码 {code}", code = code),
        (false, None) => String::new(),
    };
    let text = match r.output.map(|o| o.trim_end_matches('\n')) {
        None => tr!(
            "我{dir}跑了 {command}{how}，没有记下它的输出。\n",
            dir = dir,
            command = command,
            how = how
        ),
        Some("") => tr!(
            "我{dir}跑了 {command}{how}，没有输出。\n",
            dir = dir,
            command = command,
            how = how
        ),
        Some(out) => {
            let lines = out.split('\n').count();
            let skipped = match r.skipped {
                0 => String::new(),
                n => tr!("（前面还有 {n} 行没带上）", n = n),
            };
            // 输出里有 ``` 时围栏要更长。
            let longest = out.split(|c| c != '`').map(str::len).max().unwrap_or(0);
            let fence = "`".repeat(longest.max(2) + 1);
            tr!(
                "我{dir}跑了 {command}{how}。输出的最后 {lines} 行{skipped}：\n{fence}\n{out}\n{fence}\n",
                dir = dir,
                command = command,
                how = how,
                lines = lines,
                skipped = skipped,
                fence = fence,
                out = out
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
            ("password: hunter2!", "password: «已隐去»"),
            ("password=p@ssw0rd! next", "password=«已隐去» next"),
            ("DB_PASSWORD=ab$cdefgh", "DB_PASSWORD=«已隐去»"),
            ("PGPASSWORD=x1", "PGPASSWORD=«已隐去»"),
            ("SECRET_KEY='django-insecure x'", "SECRET_KEY='«已隐去»'"),
            (
                "STRIPE_SECRET_KEY=sk_live_abcdefghijklmnop",
                "STRIPE_SECRET_KEY=«已隐去»",
            ),
            ("\"api_key\": \"AbCd1234\"", "\"api_key\": \"«已隐去»\""),
            (
                "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.e30.abc",
                "Authorization: Bearer «已隐去»",
            ),
            (
                "Authorization: Basic dXNlcjpwYXNzd29yZDEyMw==",
                "Authorization: Basic «已隐去»",
            ),
            ("key AKIAABCDEFGHIJKLMNOP done", "key «已隐去» done"),
            ("k AIzaSyA-abcdefghijklmnop", "k «已隐去»"),
            (
                "DATABASE_URL=postgres://admin:S3cret@db/app",
                "DATABASE_URL=postgres://admin:«已隐去»@db/app",
            ),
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
            "npm_config_cache=/Users/x/.npm",
            "the bearer token was rejected",
            "see https://example.com:8080/path and git@github.com:a/b",
            "the token was invalid; passwords: none set",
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
