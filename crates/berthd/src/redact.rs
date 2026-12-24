//! 存盘前给命令行去敏（C5）：恢复记录里的 argv 可能带令牌、密码。看着像的换成 `‹redacted›`。
//! 只影响存进数据库的那份：运行中的 pane、窗口里显示的照旧是完整的。

pub const MARK: &str = "‹redacted›";

/// 名字里带这些的参数、环境变量、请求头、JSON 键，值当成机密。（不收单独的 auth：`--author` 不是。）
const SENSITIVE: [&str; 13] = [
    "token",
    "password",
    "passwd",
    "secret",
    "api-key",
    "api_key",
    "apikey",
    "authorization",
    "auth-token",
    "auth_token",
    "private-key",
    "private_key",
    "credential",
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
    SENSITIVE.iter().any(|s| n.contains(s)) || n == "key"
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

/// 一个词（不含空白）。
fn word(arg: &str) -> String {
    // KEY=VALUE（`--token=…`、`GITHUB_TOKEN=…`）；值里还可能是「名字: 值」的头（`--header=Authorization: …`）。
    if let Some((k, v)) = arg.split_once('=')
        && !v.is_empty()
    {
        if sensitive(k) || looks_secret(v) {
            return format!("{k}={MARK}");
        }
        if let Some(h) = header(v) {
            return format!("{k}={h}");
        }
    }
    // 地址里的身份：scheme://user:pass@host、scheme://TOKEN@host
    if let Some(scheme_end) = arg.find("://") {
        let start = scheme_end + 3;
        let rest = &arg[start..];
        let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        if let Some(at) = rest[..host_end].rfind('@') {
            let info = &rest[..at];
            return match info.find(':') {
                Some(colon) => format!("{}:{MARK}{}", &arg[..start + colon], &arg[start + at..]),
                None if looks_secret(info) || PREFIXES.iter().any(|p| info.starts_with(p)) => {
                    format!("{}{MARK}{}", &arg[..start], &arg[start + at..])
                }
                None => arg.to_string(),
            };
        }
    }
    if looks_secret(arg) {
        return MARK.to_string();
    }
    arg.to_string()
}

/// 「名字: 值」的请求头：Authorization、名字敏感的（X-API-Key），值换掉；不是这种就 None。
fn header(v: &str) -> Option<String> {
    let (name, value) = v.split_once(':')?;
    // 头的名字只有字母、数字、横线、下划线（不把 JSON 的 `{"password":` 当成头）。
    let header_name = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if value.trim().is_empty() || !header_name {
        return None;
    }
    if !sensitive(name) {
        return None;
    }
    // 「Bearer xxx」「token xxx」：留着方式，换掉凭证。
    let value = value.trim_start();
    let scheme = value
        .split_once(' ')
        .filter(|(s, _)| ["bearer", "token", "basic"].contains(&s.to_ascii_lowercase().as_str()));
    Some(match scheme {
        Some((s, _)) => format!("{name}: {s} {MARK}"),
        None => format!("{name}: {MARK}"),
    })
}

/// JSON 里敏感键的字符串值（`{"password":"x"}`）。
fn json_values(arg: &str) -> String {
    let mut out = arg.to_string();
    for key in SENSITIVE {
        let mut from = 0;
        while let Some(i) = out[from..].to_ascii_lowercase().find(&format!("{key}\"")) {
            let k_end = from + i + key.len() + 1;
            let rest = &out[k_end..];
            let colon = rest.find(':').filter(|c| rest[..*c].trim().is_empty());
            let Some(colon) = colon else {
                from = k_end;
                continue;
            };
            let after = &rest[colon + 1..];
            let Some(q1) = after.find('"').filter(|q| after[..*q].trim().is_empty()) else {
                from = k_end;
                continue;
            };
            let v_start = k_end + colon + 1 + q1 + 1;
            let Some(len) = out[v_start..].find('"') else {
                break;
            };
            out.replace_range(v_start..v_start + len, MARK);
            from = v_start + MARK.len();
        }
    }
    out
}

/// 一个参数：有空白的（`sh -c "…"`、请求头）先当请求头看，再一个词一个词地看。
fn one(arg: &str) -> String {
    let arg = &json_values(arg);
    if let Some(h) = header(arg) {
        return h;
    }
    // 「Authorization: Bearer …」之外的「… Bearer xxx」
    if let Some(i) = arg.find("Bearer ") {
        return format!("{}Bearer {MARK}", &arg[..i]);
    }
    if arg.contains(' ') {
        return arg.split(' ').map(word).collect::<Vec<_>>().join(" ");
    }
    word(arg)
}

pub fn argv(a: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(a.len());
    let mut next_secret = false;
    let mut next_userinfo = false;
    for arg in a {
        if next_secret {
            out.push(MARK.to_string());
            next_secret = false;
            continue;
        }
        if next_userinfo {
            // `curl -u user:pass`
            next_userinfo = false;
            if let Some((user, _)) = arg.split_once(':') {
                out.push(format!("{user}:{MARK}"));
                continue;
            }
        }
        // `--token VALUE`、`-token VALUE`：下一个是值。
        let flag = arg.starts_with('-') && !arg.contains('=') && arg.len() > 2;
        if flag && sensitive(arg) {
            next_secret = true;
            out.push(arg.clone());
            continue;
        }
        // `-p 密码`、`-p密码`（mysql 一类）；`-p 2222`（端口）不算。
        if arg == "-p" {
            out.push(arg.clone());
            next_secret = false;
            if let Some(next) = a.get(out.len()).filter(|n| !n.starts_with('-'))
                && !next.chars().all(|c| c.is_ascii_digit())
            {
                next_secret = true;
            }
            continue;
        }
        if let Some(v) = arg.strip_prefix("-p")
            && !v.is_empty()
            && !arg.starts_with("--")
            && !v.chars().all(|c| c.is_ascii_digit())
        {
            out.push(format!("-p{MARK}"));
            continue;
        }
        if arg == "-u" || arg == "--user" {
            next_userinfo = true;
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
            (&["mysql", "-phunter2"], &["mysql", &format!("-p{m}")]),
            (&["mysql", "-p", "hunter2"], &["mysql", "-p", m]),
            (&["tool", "-token", "abc"], &["tool", "-token", m]),
            (
                &["curl", "-u", "bob:pw"],
                &["curl", "-u", &format!("bob:{m}")],
            ),
            (
                &["curl", "-H", "X-API-Key: k1"],
                &["curl", "-H", &format!("X-API-Key: {m}")],
            ),
            (
                &[
                    "curl",
                    "--header=Authorization: token ghp_abcdefghijklmnopqrst",
                ],
                &["curl", &format!("--header=Authorization: token {m}")],
            ),
            (
                &[
                    "git",
                    "clone",
                    "https://ghp_abcdefghijklmnopqrst@github.com/o/r",
                ],
                &["git", "clone", &format!("https://{m}@github.com/o/r")],
            ),
            (
                &["sh", "-c", "a=1 GITHUB_TOKEN=abc make"],
                &["sh", "-c", &format!("a=1 GITHUB_TOKEN={m} make")],
            ),
            (
                &["x", r#"{"password":"x1"}"#],
                &["x", &format!(r#"{{"password":"{m}"}}"#)],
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
            &["git", "commit", "--author=bob <b@x>"],
            &["sh", "-c", "echo hello world"],
            &["open", "https://example.com/a?b=c"],
        ];
        for k in keep {
            assert_eq!(r(k), k.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        }
    }
}
