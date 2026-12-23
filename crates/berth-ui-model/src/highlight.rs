//! 文件标签的高亮（工作区与标签页规格 5.6）：按语言的一张小表，一行扫一遍（线性），跨行的只有块注释、多行字符串、Markdown 代码块。
//! 不求像编辑器那样准，看得清结构就行。

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    Plain,
    Keyword,
    String,
    Comment,
    Number,
    Type,
    Heading,
    Code,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Rust,
    Ts,
    Py,
    Go,
    Sh,
    Toml,
    Json,
    Yaml,
    Md,
    C,
    Swift,
    Plain,
}

/// 按扩展名（与几个常见的文件名）认语言。
pub fn lang_of(path: &str) -> Lang {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let lower = name.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "makefile" | "dockerfile" | ".bashrc" | ".zshrc" | ".profile"
    ) {
        return Lang::Sh;
    }
    match lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("") {
        "rs" => Lang::Rust,
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" => Lang::Ts,
        "py" | "pyi" => Lang::Py,
        "go" => Lang::Go,
        "sh" | "bash" | "zsh" | "fish" => Lang::Sh,
        "toml" => Lang::Toml,
        "json" | "jsonc" => Lang::Json,
        "yaml" | "yml" => Lang::Yaml,
        "md" | "markdown" => Lang::Md,
        "c" | "h" | "cc" | "cpp" | "hpp" | "cxx" | "m" | "mm" => Lang::C,
        "swift" => Lang::Swift,
        _ => Lang::Plain,
    }
}

/// 跨行带过去的：在块注释里、在没收尾的多行字符串里（记着收尾的引号）、在 Markdown 代码块里。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    comment: bool,
    string: Option<&'static str>,
    fence: bool,
}

struct Table {
    line: &'static [&'static str],
    block: Option<(&'static str, &'static str)>,
    /// 引号，与能不能跨行。长的写在前面（`"""` 先于 `"`）。
    quotes: &'static [(&'static str, bool)],
    keywords: &'static [&'static str],
    /// 大写开头的名字算类型。
    caps_are_types: bool,
    /// `'x'`、`'\n'` 是字符（Rust）：单引号不是字符串的开头，`'a` 是生命周期。
    char_literals: bool,
}

const RUST: Table = Table {
    line: &["//"],
    block: Some(("/*", "*/")),
    quotes: &[("\"", true)],
    keywords: &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
        "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move",
        "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait",
        "true", "type", "unsafe", "use", "where", "while",
    ],
    caps_are_types: true,
    char_literals: true,
};
const TS: Table = Table {
    line: &["//"],
    block: Some(("/*", "*/")),
    quotes: &[("`", true), ("\"", false), ("'", false)],
    keywords: &[
        "async",
        "await",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "default",
        "delete",
        "do",
        "else",
        "enum",
        "export",
        "extends",
        "false",
        "finally",
        "for",
        "from",
        "function",
        "if",
        "implements",
        "import",
        "in",
        "instanceof",
        "interface",
        "let",
        "new",
        "null",
        "of",
        "return",
        "static",
        "super",
        "switch",
        "this",
        "throw",
        "true",
        "try",
        "type",
        "typeof",
        "undefined",
        "var",
        "void",
        "while",
        "yield",
    ],
    caps_are_types: true,
    char_literals: false,
};
const PY: Table = Table {
    line: &["#"],
    block: None,
    quotes: &[("\"\"\"", true), ("'''", true), ("\"", false), ("'", false)],
    keywords: &[
        "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
        "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
        "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return",
        "try", "while", "with", "yield", "self",
    ],
    caps_are_types: true,
    char_literals: false,
};
const GO: Table = Table {
    line: &["//"],
    block: Some(("/*", "*/")),
    quotes: &[("`", true), ("\"", false), ("'", false)],
    keywords: &[
        "break",
        "case",
        "chan",
        "const",
        "continue",
        "default",
        "defer",
        "else",
        "fallthrough",
        "false",
        "for",
        "func",
        "go",
        "goto",
        "if",
        "import",
        "interface",
        "map",
        "nil",
        "package",
        "range",
        "return",
        "select",
        "struct",
        "switch",
        "true",
        "type",
        "var",
    ],
    caps_are_types: true,
    char_literals: false,
};
const SH: Table = Table {
    line: &["#"],
    block: None,
    quotes: &[("\"", false), ("'", false)],
    keywords: &[
        "case", "do", "done", "elif", "else", "esac", "export", "fi", "for", "function", "if",
        "in", "local", "return", "then", "until", "while",
    ],
    caps_are_types: false,
    char_literals: false,
};
const TOML: Table = Table {
    line: &["#"],
    block: None,
    quotes: &[("\"\"\"", true), ("'''", true), ("\"", false), ("'", false)],
    keywords: &["true", "false"],
    caps_are_types: false,
    char_literals: false,
};
const JSON: Table = Table {
    line: &[],
    block: None,
    quotes: &[("\"", false)],
    keywords: &["true", "false", "null"],
    caps_are_types: false,
    char_literals: false,
};
const YAML: Table = Table {
    line: &["#"],
    block: None,
    quotes: &[("\"", false), ("'", false)],
    keywords: &["true", "false", "null", "yes", "no"],
    caps_are_types: false,
    char_literals: false,
};
const C: Table = Table {
    line: &["//"],
    block: Some(("/*", "*/")),
    quotes: &[("\"", false), ("'", false)],
    keywords: &[
        "auto",
        "break",
        "case",
        "char",
        "class",
        "const",
        "continue",
        "default",
        "do",
        "double",
        "else",
        "enum",
        "extern",
        "float",
        "for",
        "goto",
        "if",
        "include",
        "define",
        "int",
        "long",
        "namespace",
        "nullptr",
        "public",
        "private",
        "return",
        "short",
        "signed",
        "sizeof",
        "static",
        "struct",
        "switch",
        "template",
        "typedef",
        "union",
        "unsigned",
        "void",
        "volatile",
        "while",
    ],
    caps_are_types: true,
    char_literals: false,
};
const SWIFT: Table = Table {
    line: &["//"],
    block: Some(("/*", "*/")),
    quotes: &[("\"\"\"", true), ("\"", false)],
    keywords: &[
        "as",
        "break",
        "case",
        "catch",
        "class",
        "continue",
        "default",
        "defer",
        "do",
        "else",
        "enum",
        "extension",
        "false",
        "for",
        "func",
        "guard",
        "if",
        "import",
        "in",
        "init",
        "let",
        "nil",
        "private",
        "protocol",
        "public",
        "return",
        "self",
        "static",
        "struct",
        "switch",
        "throw",
        "throws",
        "true",
        "try",
        "var",
        "where",
        "while",
    ],
    caps_are_types: true,
    char_literals: false,
};

fn table(lang: Lang) -> Option<&'static Table> {
    Some(match lang {
        Lang::Rust => &RUST,
        Lang::Ts => &TS,
        Lang::Py => &PY,
        Lang::Go => &GO,
        Lang::Sh => &SH,
        Lang::Toml => &TOML,
        Lang::Json => &JSON,
        Lang::Yaml => &YAML,
        Lang::C => &C,
        Lang::Swift => &SWIFT,
        Lang::Md | Lang::Plain => return None,
    })
}

/// 一行的着色：覆盖整行、相邻同色合并的字节区间。`state` 从上一行带过来，带到下一行。
pub fn line(lang: Lang, state: &mut State, text: &str) -> Vec<(usize, usize, Token)> {
    let mut out = Spans(Vec::new());
    if lang == Lang::Md {
        markdown(state, text, &mut out);
    } else if let Some(t) = table(lang) {
        code(t, state, text, &mut out);
    } else {
        out.push(0, text.len(), Token::Plain);
    }
    out.0
}

struct Spans(Vec<(usize, usize, Token)>);

impl Spans {
    fn push(&mut self, a: usize, b: usize, t: Token) {
        if a >= b {
            return;
        }
        match self.0.last_mut() {
            Some(last) if last.2 == t && last.1 == a => last.1 = b,
            _ => self.0.push((a, b, t)),
        }
    }
}

fn markdown(state: &mut State, text: &str, out: &mut Spans) {
    let trimmed = text.trim_start();
    if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
        state.fence = !state.fence;
        out.push(0, text.len(), Token::Code);
        return;
    }
    if state.fence {
        out.push(0, text.len(), Token::Code);
        return;
    }
    if trimmed.starts_with('#') {
        out.push(0, text.len(), Token::Heading);
        return;
    }
    // 行内 `代码`。
    let b = text.as_bytes();
    let (mut i, mut plain) = (0, 0);
    while i < b.len() {
        if b[i] == b'`' {
            // 后面没有收尾的反引号：再往后也不会有，别每个都找一遍。
            let Some(end) = text[i + 1..].find('`') else {
                break;
            };
            out.push(plain, i, Token::Plain);
            out.push(i, i + end + 2, Token::Code);
            i += end + 2;
            plain = i;
            continue;
        }
        i += 1;
    }
    out.push(plain, b.len(), Token::Plain);
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

fn code(t: &Table, state: &mut State, text: &str, out: &mut Spans) {
    let b = text.as_bytes();
    let mut i = 0;
    // 接着上一行没完的块注释、字符串。
    if state.comment {
        let (_, close) = t.block.expect("only langs with block comments set it");
        match text.find(close) {
            Some(e) => {
                state.comment = false;
                i = e + close.len();
                out.push(0, i, Token::Comment);
            }
            None => {
                out.push(0, b.len(), Token::Comment);
                return;
            }
        }
    } else if let Some(q) = state.string {
        match close_quote(text, 0, q) {
            Some(e) => {
                state.string = None;
                i = e;
                out.push(0, i, Token::String);
            }
            None => {
                out.push(0, b.len(), Token::String);
                return;
            }
        }
    }
    let mut plain = i;
    while i < b.len() {
        let rest = &text[i..];
        if t.line.iter().any(|m| rest.starts_with(m)) {
            out.push(plain, i, Token::Plain);
            out.push(i, b.len(), Token::Comment);
            return;
        }
        if let Some((open, close)) = t.block
            && rest.starts_with(open)
        {
            out.push(plain, i, Token::Plain);
            match text[i + open.len()..].find(close) {
                Some(e) => {
                    let end = i + open.len() + e + close.len();
                    out.push(i, end, Token::Comment);
                    i = end;
                    plain = i;
                    continue;
                }
                None => {
                    state.comment = true;
                    out.push(i, b.len(), Token::Comment);
                    return;
                }
            }
        }
        if t.char_literals
            && b[i] == b'\''
            && let Some(end) = char_literal(b, i)
        {
            out.push(plain, i, Token::Plain);
            out.push(i, end, Token::String);
            i = end;
            plain = i;
            continue;
        }
        if let Some(&(q, multi)) = t.quotes.iter().find(|(q, _)| rest.starts_with(q)) {
            out.push(plain, i, Token::Plain);
            match close_quote(text, i + q.len(), q) {
                Some(end) => {
                    out.push(i, end, Token::String);
                    i = end;
                    plain = i;
                    continue;
                }
                None => {
                    if multi {
                        state.string = Some(q);
                    }
                    out.push(i, b.len(), Token::String);
                    return;
                }
            }
        }
        let c = b[i];
        if c >= 0x80 {
            // 非 ASCII 的一整串当普通字：区间不落在一个字的中间。
            while i < b.len() && b[i] >= 0x80 {
                i += 1;
            }
            continue;
        }
        if is_ident(c) && (i == 0 || !is_ident(b[i - 1])) {
            let start = i;
            while i < b.len() && is_ident(b[i]) {
                i += 1;
            }
            let word = &text[start..i];
            let token = if c.is_ascii_digit() {
                Token::Number
            } else if t.keywords.contains(&word) {
                Token::Keyword
            } else if t.caps_are_types && c.is_ascii_uppercase() {
                Token::Type
            } else {
                Token::Plain
            };
            if token != Token::Plain {
                out.push(plain, start, Token::Plain);
                out.push(start, i, token);
                plain = i;
            }
            continue;
        }
        i += 1;
    }
    out.push(plain, b.len(), Token::Plain);
}

/// `b[i]` 是单引号：`'x'`、`'\n'`、`'\u{1F600}'`、`'界'` 这样的字符，返回收尾引号之后的位置；`'a`（生命周期）不是。
fn char_literal(b: &[u8], i: usize) -> Option<usize> {
    let body = i + 1;
    let close = match *b.get(body)? {
        b'\\' => (body + 2..(body + 12).min(b.len())).find(|&j| b[j] == b'\'')?,
        c => {
            // 一个字（UTF-8 的长度看第一个字节）。
            let len = match c {
                0..=0x7f => 1,
                0xc0..=0xdf => 2,
                0xe0..=0xef => 3,
                _ => 4,
            };
            let j = body + len;
            (b.get(j) == Some(&b'\'')).then_some(j)?
        }
    };
    Some(close + 1)
}

/// 从 `from` 起找收尾的引号（跳过反斜杠转义），返回引号之后的位置。
fn close_quote(text: &str, from: usize, q: &str) -> Option<usize> {
    let b = text.as_bytes();
    let mut i = from;
    while i < b.len() {
        if b[i] == b'\\' {
            i += 2;
            continue;
        }
        // 按字节比：`i` 可能落在多字节字的中间（转义跳两个字节）。
        if b[i..].starts_with(q.as_bytes()) {
            return Some(i + q.len());
        }
        i += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(lang: Lang, text: &str) -> Vec<(String, Token)> {
        let mut s = State::default();
        line(lang, &mut s, text)
            .into_iter()
            .filter(|(_, _, t)| *t != Token::Plain)
            .map(|(a, b, t)| (text[a..b].to_string(), t))
            .collect()
    }

    fn has(lang: Lang, text: &str, want: &[(&str, Token)]) {
        let got = tokens(lang, text);
        for (w, t) in want {
            assert!(
                got.iter().any(|(g, k)| g == w && k == t),
                "{lang:?} {text:?}: want {w:?} {t:?} in {got:?}"
            );
        }
    }

    #[test]
    fn a_typical_line_per_language() {
        use Token::*;
        has(
            Lang::Rust,
            "fn main() { let x = 1; // c }",
            &[
                ("fn", Keyword),
                ("let", Keyword),
                ("1", Number),
                ("// c }", Comment),
            ],
        );
        has(
            Lang::Ts,
            "const s: Foo = `a${b}`; // x",
            &[
                ("const", Keyword),
                ("Foo", Type),
                ("`a${b}`", String),
                ("// x", Comment),
            ],
        );
        has(
            Lang::Py,
            "def f(x): return 'a'  # c",
            &[
                ("def", Keyword),
                ("return", Keyword),
                ("'a'", String),
                ("# c", Comment),
            ],
        );
        has(
            Lang::Go,
            "func main() { x := 42 }",
            &[("func", Keyword), ("42", Number)],
        );
        has(
            Lang::Sh,
            "if [ -f \"$x\" ]; then echo 1; fi # c",
            &[
                ("if", Keyword),
                ("\"$x\"", String),
                ("then", Keyword),
                ("# c", Comment),
            ],
        );
        has(
            Lang::Toml,
            "name = \"berth\" # c",
            &[("\"berth\"", String), ("# c", Comment)],
        );
        has(
            Lang::Json,
            "{\"a\": 1, \"b\": true}",
            &[("\"a\"", String), ("1", Number), ("true", Keyword)],
        );
        has(
            Lang::Yaml,
            "key: 'v' # c",
            &[("'v'", String), ("# c", Comment)],
        );
        has(
            Lang::C,
            "int main(void) { return 0; } /* c */",
            &[("int", Keyword), ("0", Number), ("/* c */", Comment)],
        );
        has(
            Lang::Swift,
            "let x: Int = 3",
            &[("let", Keyword), ("Int", Type), ("3", Number)],
        );
        assert!(tokens(Lang::Plain, "fn let 1").is_empty());
    }

    #[test]
    fn spans_cover_the_line() {
        let text = "let a = \"é\"; // 注释";
        let spans = line(Lang::Rust, &mut State::default(), text);
        assert_eq!(spans.first().unwrap().0, 0);
        assert_eq!(spans.last().unwrap().1, text.len());
        assert!(spans.windows(2).all(|w| w[0].1 == w[1].0));
        // 区间都落在字的边界上（能切片）。
        for (a, b, _) in spans {
            let _ = &text[a..b];
        }
    }

    #[test]
    fn block_comment_spans_lines() {
        let mut s = State::default();
        let a = line(Lang::Rust, &mut s, "let x = 1; /* start");
        assert_eq!(a.last().unwrap().2, Token::Comment);
        assert_eq!(
            line(Lang::Rust, &mut s, "still"),
            vec![(0, 5, Token::Comment)]
        );
        let c = line(Lang::Rust, &mut s, "end */ let y");
        assert_eq!(c[0], (0, 6, Token::Comment));
        assert!(
            c.iter()
                .any(|(a, b, t)| &"end */ let y"[*a..*b] == "let" && *t == Token::Keyword)
        );
        assert_eq!(s, State::default());
    }

    #[test]
    fn python_triple_quote_spans_lines() {
        let mut s = State::default();
        line(Lang::Py, &mut s, "x = \"\"\"doc");
        assert_eq!(
            line(Lang::Py, &mut s, "def not_code"),
            vec![(0, 12, Token::String)]
        );
        let c = line(Lang::Py, &mut s, "end\"\"\" + 1");
        assert_eq!(c[0], (0, 6, Token::String));
        // 单引号的字符串不跨行。
        let mut s = State::default();
        line(Lang::Py, &mut s, "x = 'open");
        assert_eq!(s, State::default());
    }

    #[test]
    fn markdown_heading_and_fence() {
        let mut s = State::default();
        assert_eq!(
            line(Lang::Md, &mut s, "# Title"),
            vec![(0, 7, Token::Heading)]
        );
        line(Lang::Md, &mut s, "```rust");
        assert_eq!(
            line(Lang::Md, &mut s, "# not a heading"),
            vec![(0, 15, Token::Code)]
        );
        line(Lang::Md, &mut s, "```");
        let t = "use `x` here";
        assert!(line(Lang::Md, &mut s, t).contains(&(4, 7, Token::Code)));
    }

    #[test]
    fn long_line_is_linear() {
        // 200 ms 说的是发布版；调试版、机器忙的时候宽一些（平方的话要几分钟，照样抓得到）。
        let budget =
            std::time::Duration::from_millis(if cfg!(debug_assertions) { 2000 } else { 200 });
        let text = "let a = 1; ".repeat(100_000);
        let start = std::time::Instant::now();
        let spans = line(Lang::Rust, &mut State::default(), &text);
        assert!(start.elapsed() < budget, "{:?}", start.elapsed());
        assert!(!spans.is_empty());
        // 没收尾的引号、反引号也不会每个位置往后找一遍。
        let ticks = format!("`{}", "a".repeat(1_000_000));
        let start = std::time::Instant::now();
        line(Lang::Md, &mut State::default(), &ticks);
        assert!(start.elapsed() < budget, "{:?}", start.elapsed());
        let quotes = "\"".repeat(1_000_000);
        let start = std::time::Instant::now();
        line(Lang::Ts, &mut State::default(), &quotes);
        assert!(start.elapsed() < budget, "{:?}", start.elapsed());
    }

    #[test]
    fn languages_from_paths() {
        assert_eq!(lang_of("/a/b/main.rs"), Lang::Rust);
        assert_eq!(lang_of("C:\\x\\App.TSX"), Lang::Ts);
        assert_eq!(lang_of("Makefile"), Lang::Sh);
        assert_eq!(lang_of("README.md"), Lang::Md);
        assert_eq!(lang_of("notes"), Lang::Plain);
    }

    #[test]
    fn rust_char_literals_are_not_strings_that_run_on() {
        let mut s = State::default();
        let t = "let q = '\"'; let e = '\\''; fn f<'a>(x: &'a str) {}";
        let spans = line(Lang::Rust, &mut s, t);
        assert_eq!(s, State::default(), "nothing carried to the next line");
        assert!(
            spans
                .iter()
                .any(|(a, b, k)| &t[*a..*b] == "'\"'" && *k == Token::String),
            "{spans:?}"
        );
        assert!(
            spans
                .iter()
                .any(|(a, b, k)| &t[*a..*b] == "fn" && *k == Token::Keyword)
        );
    }
}
