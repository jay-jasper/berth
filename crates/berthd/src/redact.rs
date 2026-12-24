//! 存盘前给命令行去敏（C5）：恢复记录里的 argv 可能带令牌、密码。看着像的换成 `‹redacted›`。
//! 只影响存进数据库的那份：运行中的 pane、窗口里显示的照旧是完整的。

pub const MARK: &str = "‹redacted›";

/// 名字里带这些的参数 / 环境变量，值当成机密。
const SENSITIVE: [&str; 8] = [
    "token", "password", "passwd", "secret", "api-key", "api_key", "apikey", "auth",
];
/// 这些开头的值是常见的令牌格式。
const PREFIXES: [&str; 10] = [
    "sk-",
    "sk_live_",
    "ghp_",
    "gho_",
    "ghs_",
    "github_pat_",
    "xoxb-",
    "xoxp-",
    "glpat-",
    "AKIA",
];

fn sensitive(name: &str) -> bool {
    let n = name.trim_start_matches('-').to_ascii_lowercase();
    SENSITIVE.iter().any(|s| n.contains(s))
}

/// 一个值看着像机密：常见令牌前缀；或者够长（≥ 32）、字母数字混着、不像路径也不是纯十六进制（提交号、校验和）。
fn looks_secret(v: &str) -> bool {
    if PREFIXES.iter().any(|p| v.starts_with(p)) && v.len() >= 16 {
        return true;
    }
    let token_chars = v
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "+/=_-".contains(c));
    let hex = v.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    let mixed = v.chars().any(|c| c.is_ascii_digit()) && v.chars().any(|c| c.is_ascii_alphabetic());
    v.len() >= 32 && token_chars && !hex && mixed && !v.contains('/')
}

fn one(arg: &str) -> String {
    // KEY=VALUE（`--token=…`、`GITHUB_TOKEN=…`）
    if let Some((k, v)) = arg.split_once('=')
        && !v.is_empty()
        && (sensitive(k) || looks_secret(v))
    {
        return format!("{k}={MARK}");
    }
    // 「Authorization: Bearer …」这种头
    if let Some(i) = arg.find("Bearer ") {
        return format!("{}Bearer {MARK}", &arg[..i]);
    }
    // 地址里的密码：scheme://user:pass@host
    if let Some(scheme_end) = arg.find("://") {
        let rest = &arg[scheme_end + 3..];
        let host_end = rest.find('/').unwrap_or(rest.len());
        if let Some(at) = rest[..host_end].rfind('@')
            && let Some(colon) = rest[..at].find(':')
        {
            let start = scheme_end + 3;
            return format!("{}:{MARK}{}", &arg[..start + colon], &arg[start + at..]);
        }
    }
    if looks_secret(arg) {
        return MARK.to_string();
    }
    arg.to_string()
}

pub fn argv(a: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(a.len());
    let mut next_secret = false;
    for arg in a {
        if next_secret {
            out.push(MARK.to_string());
            next_secret = false;
            continue;
        }
        // `--token VALUE`：下一个是值。
        if arg.starts_with("--") && !arg.contains('=') && sensitive(arg) {
            next_secret = true;
            out.push(arg.clone());
            continue;
        }
        out.push(one(arg));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(args: &[&str]) -> Vec<String> {
        argv(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn secrets_are_redacted() {
        let m = MARK;
        let cases: &[(&[&str], &[&str])] = &[
            (
                &["tool", "--token=abc123"],
                &["tool", &format!("--token={m}")],
            ),
            (&["tool", "--api-key", "abc123"], &["tool", "--api-key", m]),
            (
                &["tool", "--password", "hunter2"],
                &["tool", "--password", m],
            ),
            (
                &["curl", "-H", "Authorization: Bearer xyz"],
                &["curl", "-H", &format!("Authorization: Bearer {m}")],
            ),
            (
                &["env", "GITHUB_TOKEN=ghp_abcdefghijklmnop", "cmd"],
                &["env", &format!("GITHUB_TOKEN={m}"), "cmd"],
            ),
            (&["x", "sk-proj-0123456789abcdefABCDEF"], &["x", m]),
            (&["x", "AKIAABCDEFGHIJKLMNOP"], &["x", m]),
            (
                &["git", "clone", "https://bob:s3cret@host/r.git"],
                &["git", "clone", &format!("https://bob:{m}@host/r.git")],
            ),
            (
                &["x", "Zm9vYmFyYmF6cXV4MTIzNDU2Nzg5MGFiY2RlZmdo"],
                &["x", m],
            ),
        ];
        for (input, want) in cases {
            assert_eq!(
                r(input),
                want.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                "{input:?}"
            );
        }
    }

    #[test]
    fn ordinary_arguments_are_kept() {
        let keep: &[&[&str]] = &[
            &["/bin/zsh", "-l"],
            &[
                "git",
                "checkout",
                "0123456789abcdef0123456789abcdef01234567",
            ],
            &["cargo", "test", "--package", "berthd"],
            &["ssh", "-p", "2222", "me@host"],
            &[
                "vim",
                "/very/long/path/to/some/file_with_a_long_name_2026.rs",
            ],
            &["claude", "--resume", "0f8fad5b-d9cb-469f-a165-70867728950e"],
        ];
        for k in keep {
            assert_eq!(r(k), k.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        }
    }
}
