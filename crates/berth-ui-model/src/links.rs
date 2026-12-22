//! 鼠标底下的链接（S5a 规格 6.7）：程序给的（OSC 8），或者屏幕上写着的 `http(s)://`。
//! 地址是 pane 里的程序给的，不可信：打开之前先过 `judge`。

use berth_i18n::tr;
use std::ops::Range;

use term_core::{CellWidth, RenderCell};

use crate::selection::{Lines, Point};

/// 找网址时往两边最多看多少行折行。
const MAX_ROWS: u64 = 50;
/// 地址最长多少字节（内核对 OSC 8 的上限也是它）。
const MAX_URI: usize = 2048;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub uri: String,
    /// 屏幕上的哪一段：(绝对行号, 缝)。
    pub(crate) span: Range<Point>,
}

impl Hit {
    /// 第 `row` 行的哪些格。
    pub(crate) fn columns(&self, row: u64, cols: u16) -> Range<usize> {
        term_core::selection::Span {
            start: self.span.start,
            end: self.span.end,
            block: false,
        }
        .columns(row, cols)
    }
}

/// (行, 格) 上的链接。`osc8`：链接编号对应的地址。
pub(crate) fn link_at<'a>(
    lines: Lines<'_>,
    osc8: impl Fn(u16) -> Option<&'a str>,
    row: u64,
    cell: u16,
) -> Option<Hit> {
    let (cells, _) = lines(row)?;
    let id = cells.get(usize::from(cell))?.link();
    if id != 0 {
        let uri = osc8(id)?.to_string();
        return Some(Hit {
            uri,
            span: run_of(lines, row, cell, id),
        });
    }
    text_link(lines, row, cell)
}

/// 编号相同、连着的一段，跨过自动折行。
fn run_of(lines: Lines<'_>, row: u64, cell: u16, id: u16) -> Range<Point> {
    let same = |cells: &[RenderCell], x: usize| cells[x].link() == id;
    let (mut start, mut end) = ((row, usize::from(cell)), (row, usize::from(cell) + 1));
    for _ in 0..MAX_ROWS {
        let Some((cells, _)) = lines(start.0) else {
            break;
        };
        start.1 = (0..start.1)
            .rev()
            .find(|x| !same(cells, *x))
            .map_or(0, |x| x + 1);
        match start.0.checked_sub(1).and_then(|r| Some((r, lines(r)?))) {
            Some((r, (above, true))) if start.1 == 0 && same(above, above.len() - 1) => {
                start = (r, above.len());
            }
            _ => break,
        }
    }
    for _ in 0..MAX_ROWS {
        let Some((cells, wrapped)) = lines(end.0) else {
            break;
        };
        end.1 = (end.1..cells.len())
            .find(|x| !same(cells, *x))
            .unwrap_or(cells.len());
        match lines(end.0 + 1) {
            Some((next, _)) if wrapped && end.1 == cells.len() && same(next, 0) => {
                end = (end.0 + 1, 0);
            }
            _ => break,
        }
    }
    (start.0, start.1 as u16)..(end.0, end.1 as u16)
}

/// 网址里可以有的字符：可打印的 ASCII，去掉空白与从来不裸写在网址里的那些。
/// 非 ASCII 的一律算断开：网址后面紧跟着中文很常见。
fn url_char(c: char) -> bool {
    c.is_ascii_graphic() && !matches!(c, '<' | '>' | '"' | '`' | '{' | '}' | '|' | '\\' | '^')
}

fn text_link(lines: Lines<'_>, row: u64, cell: u16) -> Option<Hit> {
    // 只收集点中的那一格两边、由网址字符组成的一段（每格一个字符）。
    let at = |p: (u64, usize)| -> Option<char> {
        let (cells, _) = lines(p.0)?;
        let c = cells.get(p.1)?;
        let mut chars = c.text().chars();
        let ch = chars.next()?;
        (chars.next().is_none() && c.width() == CellWidth::Narrow && url_char(ch)).then_some(ch)
    };
    let back = |p: (u64, usize)| -> Option<(u64, usize)> {
        if p.1 > 0 {
            return Some((p.0, p.1 - 1));
        }
        let above = p.0.checked_sub(1)?;
        let (cells, wrapped) = lines(above)?;
        (wrapped && row - above < MAX_ROWS).then(|| (above, cells.len() - 1))
    };
    let forward = |p: (u64, usize)| -> Option<(u64, usize)> {
        let (cells, wrapped) = lines(p.0)?;
        if p.1 + 1 < cells.len() {
            return Some((p.0, p.1 + 1));
        }
        (wrapped && p.0 - row < MAX_ROWS).then_some((p.0 + 1, 0))
    };
    let hit = (row, usize::from(cell));
    at(hit)?;
    let mut run = vec![(hit, at(hit)?)];
    let mut p = hit;
    while let Some(q) = back(p).filter(|_| run.len() < MAX_URI)
        && let Some(c) = at(q)
    {
        run.push((q, c));
        p = q;
    }
    run.reverse();
    let clicked = run.len() - 1;
    p = hit;
    while let Some(q) = forward(p).filter(|_| run.len() < clicked + MAX_URI)
        && let Some(c) = at(q)
    {
        run.push((q, c));
        p = q;
    }
    let text: String = run.iter().map(|(_, c)| *c).collect();
    // 全是 ASCII：字节下标就是格子下标。点中的位置左边最近的一个开头。
    let start = ["http://", "https://"]
        .iter()
        .flat_map(|s| text.match_indices(s).map(|(i, _)| i))
        .filter(|i| *i <= clicked)
        .max()?;
    let len = trim(&text[start..]).len();
    if clicked >= start + len || len > MAX_URI {
        return None;
    }
    let (first, last) = (run[start].0, run[start + len - 1].0);
    Some(Hit {
        uri: text[start..start + len].to_string(),
        span: (first.0, first.1 as u16)..(last.0, last.1 as u16 + 1),
    })
}

/// 去掉末尾不属于网址的：标点，和没有配对的右括号。
fn trim(url: &str) -> &str {
    let mut url = url;
    loop {
        let Some(last) = url.chars().next_back() else {
            return url;
        };
        let open = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' => None,
            ')' => Some('('),
            ']' => Some('['),
            _ => return url,
        };
        if let Some(open) = open
            && url.matches(open).count() >= url.matches(last).count()
        {
            return url;
        }
        url = &url[..url.len() - last.len_utf8()];
    }
}

/// 点了一个链接该怎么办。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Open,
    /// 先让用户看着完整地址确认；里面是要说的话。
    Confirm(&'static str),
    /// 本机的文件：确认之后只在文件管理器里显示它，不打开、不执行。
    Reveal(String),
    Refuse(&'static str),
}

pub fn judge(uri: &str) -> Verdict {
    if uri.len() > MAX_URI || uri.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Verdict::Refuse(tr!("地址里有空白或控制字符"));
    }
    let Some((scheme, rest)) = uri.split_once(':') else {
        return Verdict::Refuse(tr!("不是一个完整的地址"));
    };
    // 协议名至少两个字母：一个字母的是 Windows 的盘符，交给系统打开就成了运行那个文件。
    let named = scheme.len() > 1
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !named {
        return Verdict::Refuse(tr!("不认识的地址"));
    }
    match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" => {
            let Some(rest) = rest.strip_prefix("//") else {
                return Verdict::Refuse(tr!("不是一个完整的地址"));
            };
            // 反斜杠：有的解析器当作斜杠，有的不当，主机名因此会不一样。
            if rest.contains('\\') {
                return Verdict::Refuse(tr!("地址里有反斜杠"));
            }
            let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
            if authority.is_empty() {
                Verdict::Refuse(tr!("没有主机名"))
            } else if authority.contains('@') {
                Verdict::Confirm(tr!("地址里带着用户名，真正的主机名在 @ 后面"))
            } else if plain_host(authority) {
                Verdict::Open
            } else {
                Verdict::Confirm(tr!("主机名不寻常，可能是仿冒的网站"))
            }
        }
        "file" => {
            let path = rest.strip_prefix("//").unwrap_or(rest);
            let Some(slash) = path.find('/') else {
                return Verdict::Refuse(tr!("不是一个完整的地址"));
            };
            let (host, path) = path.split_at(slash);
            // 再一个斜杠开头的是网络共享：连一下就把登录凭据交出去了。
            if path.starts_with("//") {
                return Verdict::Refuse(tr!("文件在别的机器上"));
            }
            if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
                return Verdict::Refuse(tr!("文件在别的机器上"));
            }
            match decode(path) {
                Some(path) if !path.contains('\\') && !path.starts_with("//") => {
                    Verdict::Reveal(path)
                }
                _ => Verdict::Refuse(tr!("文件路径不对")),
            }
        }
        // 会直接运行程序、连到别的机器（把登录凭据交出去）、或者出过这类漏洞的：确认也不给。
        "shell" | "smb" | "cifs" | "nfs" | "afp" | "search" | "search-ms" | "ms-search"
        | "ms-msdt" | "ms-officecmd" | "javascript" | "vbscript" | "data" | "jar" => {
            Verdict::Refuse(tr!("不打开这种地址"))
        }
        _ => Verdict::Confirm(tr!("这个地址会交给别的程序打开")),
    }
}

/// 一眼看得明白的主机名：只有英文字母、数字、点、短横（或方括号里的 IPv6），可以带数字端口。
/// 列出允许的而不是禁止的：百分号编码、`xn--`、怪端口在各家解析器里各有各的解释。
fn plain_host(authority: &str) -> bool {
    let (host, port) = match authority.strip_prefix('[') {
        Some(rest) => {
            let Some((host, port)) = rest.split_once(']') else {
                return false;
            };
            let v6 = |c: char| c.is_ascii_hexdigit() || matches!(c, ':' | '.');
            if host.is_empty() || !host.chars().all(v6) {
                return false;
            }
            (None, port)
        }
        None => {
            let at = authority.find(':').unwrap_or(authority.len());
            (Some(&authority[..at]), &authority[at..])
        }
    };
    let named = host.is_none_or(|h| {
        !h.is_empty()
            && h.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
            && !h.to_ascii_lowercase().contains("xn--")
    });
    let number = |p: &str| p.parse::<u16>().is_ok() && p.bytes().all(|b| b.is_ascii_digit());
    named && (port.is_empty() || port.strip_prefix(':').is_some_and(number))
}

/// 「协议://主机名」在 `shown` 里占多少个字符：这一段画不全的地址不能直接打开。
pub fn origin_len(uri: &str) -> usize {
    let start = uri.find("://").map_or(0, |i| i + 3);
    let end = uri[start..]
        .find(['/', '?', '#'])
        .map_or(uri.len(), |i| start + i);
    shown(&uri[..end]).len()
}

/// 解百分号编码。编码坏了、解出来有控制字符的不要。
fn decode(path: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut bytes = path.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            out.push(b);
            continue;
        }
        let mut digit = || char::from(bytes.next()?).to_digit(16);
        out.push((digit()? * 16 + digit()?) as u8);
    }
    String::from_utf8(out)
        .ok()
        .filter(|s| !s.chars().any(char::is_control))
}

/// 给人看的地址：非 ASCII 与看不见的字符写成百分号编码，看上去像什么就是什么。
pub fn shown(uri: &str) -> String {
    let mut out = String::new();
    for c in uri.chars() {
        if c.is_ascii_graphic() {
            out.push(c);
        } else {
            let mut buf = [0; 4];
            for b in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{b:02X}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use term_core::{TermEngine, Terminal};

    fn find(cols: u16, s: &str, row: u64, cell: u16) -> Option<(String, Range<Point>)> {
        let mut t = Terminal::new(cols, 8);
        t.feed(s.as_bytes(), &mut Vec::new());
        let g = t.snapshot();
        let n = usize::from(cols);
        let wrapped: Vec<bool> = (0..8).map(|y| t.row_wrapped(y)).collect();
        let lines = |at: u64| {
            let y = at as usize;
            Some((g.cells.get(y * n..(y + 1) * n)?, wrapped[y]))
        };
        link_at(&lines, |id| t.link(id).map(|l| l.uri), row, cell).map(|h| (h.uri, h.span))
    }

    #[test]
    fn plain_addresses_are_found_where_they_are_written() {
        let uri = |s: &str, cell| find(60, s, 0, cell).map(|(u, _)| u);
        for (s, want) in [
            ("see https://a.com/b.", "https://a.com/b"),
            ("(http://a.com/x_(y))", "http://a.com/x_(y)"),
            ("[t](https://a.com/?q=1&r=[2])", "https://a.com/?q=1&r=[2]"),
            ("见https://a.com，谢谢", "https://a.com"),
            ("<https://a.com>", "https://a.com"),
            ("\"https://a.com/a,b\",", "https://a.com/a,b"),
        ] {
            let at = s
                .chars()
                .take_while(|c| *c != 'h')
                .map(|c| if c.is_ascii() { 1 } else { 2 });
            let at: u16 = at.sum::<u16>() + 9;
            assert_eq!(uri(s, at).as_deref(), Some(want), "{s}");
        }
        assert_eq!(uri("see https://a.com/b.", 1), None);
        assert_eq!(uri("see https://a.com/b.", 19), None, "the full stop");
        assert_eq!(uri("plain words only", 3), None);
        // 两个挨着的：点哪个是哪个。
        let two = "https://a.com/https://b.com";
        assert_eq!(uri(two, 3).as_deref(), Some(two));
        assert_eq!(uri(two, 20).as_deref(), Some("https://b.com"));
        // 跨过折行，从哪一段点都一样。
        for (row, cell) in [(0, 8), (1, 3), (2, 2)] {
            let (u, span) = find(10, "go https://example.com/ab ok", row, cell).unwrap();
            assert_eq!(
                (u.as_str(), span),
                ("https://example.com/ab", (0, 3)..(2, 5))
            );
        }
    }

    #[test]
    fn links_given_by_the_program_win_over_the_text() {
        let s = "\x1b]8;;https://evil.example/x\x1b\\https://good.com\x1b]8;;\x1b\\ z";
        let (u, span) = find(10, s, 1, 2).unwrap();
        assert_eq!(
            (u.as_str(), span),
            ("https://evil.example/x", (0, 0)..(1, 6))
        );
        assert_eq!(find(10, s, 1, 7), None);
    }

    #[test]
    fn only_plain_web_addresses_open_without_asking() {
        let ok = |u: &str| judge(u) == Verdict::Open;
        assert!(ok("https://a.com") && ok("HTTP://a.com:8080/x?y#z"));
        assert!(ok("http://[::1]:3000/") && ok("http://localhost:5173"));
        assert_eq!(origin_len("https://a.com/b/c"), 13);
        assert_eq!(origin_len("https://а.com?x"), 18);
        for u in [
            "https://аpple.com", // 西里尔字母的 а
            "https://xn--pple-43d.com/",
            "https://google.com@evil.com/",
            "vscode://file/x",
            "mailto:a@b.c",
            "https://%D0%B0pple.com/",
            "https://%78n--pple-43d.com/",
            "https://a.com:b/",
            "https://a.com:99999/",
            "https://a.com:+80/",
            "https://[::1/",
            "https://[x]/",
            "https://a_b.com/",
        ] {
            assert!(matches!(judge(u), Verdict::Confirm(_)), "{u}");
        }
        for u in [
            "C:\\windows\\system32\\calc.exe",
            "c:/x.exe",
            "/etc/passwd",
            "calc.exe",
            "\\\\host\\share",
            "https:",
            "https:///x",
            "https:a.com",
            "https://good.com\\@evil.com/x",
            "https://good.com/\\evil.com",
            "ms-msdt:/id",
            "shell:Downloads",
            "SMB://evil/share",
            "javascript:alert(1)",
            "https://a.com/\u{7}x",
            "https://a.com/ x",
            "file://other/share/x",
            "file:///a%0ab",
            "file:////server/share",
            "file:///%2Fserver/share",
            "file:///%5C%5Cserver/share",
            "file:///a%zz",
            ":x",
        ] {
            assert!(matches!(judge(u), Verdict::Refuse(_)), "{u}");
        }
        let long = format!("https://a.com/{}", "x".repeat(3000));
        assert!(matches!(judge(&long), Verdict::Refuse(_)));
        let path = |p: &str| Verdict::Reveal(p.into());
        assert_eq!(judge("file:///tmp/a%20b"), path("/tmp/a b"));
        assert_eq!(judge("file://localhost/tmp/x"), path("/tmp/x"));
    }

    #[test]
    fn the_shown_address_hides_nothing() {
        assert_eq!(shown("https://аpple.com"), "https://%D0%B0pple.com");
        // 从右往左的控制符、零宽字符。
        assert_eq!(shown("a\u{202E}b\u{200B}c"), "a%E2%80%AEb%E2%80%8Bc");
    }
}
