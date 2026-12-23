//! 文件标签（工作区与标签页规格 5.6）：只看。读文件、认出太大的和二进制的、截断过长的行。

use std::path::Path;

use berth_i18n::tr;
use berth_shell::nsh::FileView;
use berth_ui_model::highlight::{self, Token};

/// 超过就不打开。
pub const MAX_BYTES: u64 = 20 * 1024 * 1024;
/// 超过就不着色。
pub const HIGHLIGHT_MAX: usize = 2 * 1024 * 1024;
/// 一行最多显示这么多字，多的截掉。
pub const MAX_LINE_CHARS: usize = 2000;

#[derive(Debug, PartialEq)]
pub enum Loaded {
    /// `truncated`：被截断的行号（从 0 数）。
    Text {
        lines: Vec<String>,
        truncated: Vec<usize>,
    },
    TooLarge(u64),
    Binary,
    Missing,
    Error(String),
}

/// 着色用的颜色（0xRRGGBB）：正文与终端的 16 色。
pub struct Colors {
    pub fg: u32,
    pub ansi: [u32; 16],
}

impl Colors {
    pub fn from_theme(t: &berth_render::palette::Theme) -> Colors {
        let pack = |c: [u8; 4]| (u32::from(c[0]) << 16) | (u32::from(c[1]) << 8) | u32::from(c[2]);
        Colors {
            fg: pack(t.fg),
            ansi: t.ansi.map(pack),
        }
    }

    fn of(&self, t: Token) -> u32 {
        match t {
            Token::Plain => self.fg,
            Token::Keyword => self.ansi[5],
            Token::String => self.ansi[2],
            Token::Comment => self.ansi[8],
            Token::Number => self.ansi[3],
            Token::Type => self.ansi[6],
            Token::Heading => self.ansi[4],
            Token::Code => self.ansi[6],
        }
    }
}

/// 读到的内容变成文件视图：着色、说明（打不开的原因、截断了几行）。
pub fn view(path: &Path, loaded: Loaded, line: u32, colors: &Colors) -> FileView {
    let shown = path.display().to_string();
    let (lines, note) = match loaded {
        Loaded::Text { lines, truncated } => {
            // 大文件不着色：一行一段正文色（着色的区间比字本身还占地方）。
            let total: usize = lines.iter().map(|l| l.len() + 1).sum();
            let lang = match total > HIGHLIGHT_MAX {
                true => highlight::Lang::Plain,
                false => highlight::lang_of(&shown),
            };
            let mut state = highlight::State::default();
            let colored = lines
                .into_iter()
                .map(|l| {
                    let spans = highlight::line(lang, &mut state, &l)
                        .into_iter()
                        .map(|(a, b, t)| (a as u32, b as u32, colors.of(t)))
                        .collect();
                    (l, spans)
                })
                .collect();
            let note = (!truncated.is_empty()).then(|| {
                tr!(
                    "{n} 行太长，只显示前 {max} 个字",
                    n = truncated.len(),
                    max = MAX_LINE_CHARS
                )
                .to_string()
            });
            (colored, note)
        }
        Loaded::TooLarge(n) => (
            Vec::new(),
            Some(
                tr!(
                    "文件太大（{mb} MB），只打开 20 MB 以内的",
                    mb = format!("{:.1}", n as f64 / 1024.0 / 1024.0)
                )
                .to_string(),
            ),
        ),
        Loaded::Binary => (Vec::new(), Some(tr!("二进制文件，不显示").to_string())),
        Loaded::Missing => (Vec::new(), Some(tr!("文件不在了").to_string())),
        Loaded::Error(e) => (Vec::new(), Some(tr!("打不开：{e}", e = e).to_string())),
    };
    FileView {
        path: shown,
        lines,
        scroll_to: (line > 0).then_some(line),
        note,
    }
}

pub fn load(path: &Path) -> Loaded {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Loaded::Missing,
        Err(e) => return Loaded::Error(e.to_string()),
    };
    // 只读普通文件：设备（/dev/zero 报的大小是 0）、FIFO、目录都不读（链接跟着走，看的是真正的文件）。
    if !meta.is_file() {
        return Loaded::Error(tr!("不是普通文件").to_string());
    }
    if meta.len() > MAX_BYTES {
        return Loaded::TooLarge(meta.len());
    }
    // 最多读到上限多一个字节：读的时候又变大了照样按上限算。
    let mut bytes = Vec::new();
    let read = std::fs::File::open(path).and_then(|f| {
        std::io::Read::read_to_end(&mut std::io::Read::take(f, MAX_BYTES + 1), &mut bytes)
    });
    if let Err(e) = read {
        return Loaded::Error(e.to_string());
    }
    if bytes.len() as u64 > MAX_BYTES {
        return Loaded::TooLarge(bytes.len() as u64);
    }
    if bytes.contains(&0) {
        return Loaded::Binary;
    }
    let text = String::from_utf8_lossy(&bytes);
    let bad = text
        .chars()
        .filter(|&c| c == char::REPLACEMENT_CHARACTER)
        .count();
    if bad * 100 > text.chars().count().max(1) {
        return Loaded::Binary;
    }
    let mut truncated = Vec::new();
    let lines = text
        .split('\n')
        .enumerate()
        .map(|(i, l)| {
            let l = l.strip_suffix('\r').unwrap_or(l);
            match l.char_indices().nth(MAX_LINE_CHARS) {
                Some((cut, _)) => {
                    truncated.push(i);
                    l[..cut].to_string()
                }
                None => l.to_string(),
            }
        })
        .collect();
    Loaded::Text { lines, truncated }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!(
            "berth-file-tab-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn large_file_is_refused() {
        let p = dir().join("big");
        let f = std::fs::File::create(&p).unwrap();
        // 稀疏文件：不真的写 21 MB。
        f.set_len(21 * 1024 * 1024).unwrap();
        assert_eq!(load(&p), Loaded::TooLarge(21 * 1024 * 1024));
    }

    #[test]
    fn binary_is_detected() {
        let p = dir().join("bin");
        std::fs::write(&p, b"abc\0def").unwrap();
        assert_eq!(load(&p), Loaded::Binary);
        // 不是 UTF-8 的字节太多（换成替换字符超过 1%）也算二进制。
        std::fs::write(
            &p,
            [0xffu8; 64]
                .iter()
                .chain(b"plain text".iter())
                .copied()
                .collect::<Vec<u8>>(),
        )
        .unwrap();
        assert_eq!(load(&p), Loaded::Binary);
    }

    #[test]
    fn long_lines_are_truncated() {
        let p = dir().join("long");
        let long = "界".repeat(1_000_000);
        std::fs::write(&p, format!("short\n{long}\r\nend")).unwrap();
        let Loaded::Text { lines, truncated } = load(&p) else {
            panic!()
        };
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1].chars().count(), MAX_LINE_CHARS);
        assert_eq!(truncated, vec![1]);
        assert_eq!((lines[0].as_str(), lines[2].as_str()), ("short", "end"));
    }

    #[test]
    fn missing_file_says_so() {
        assert_eq!(load(&dir().join("nope")), Loaded::Missing);
    }

    #[test]
    fn empty_file_is_one_empty_line() {
        let p = dir().join("empty");
        std::fs::write(&p, "").unwrap();
        assert_eq!(
            load(&p),
            Loaded::Text {
                lines: vec![String::new()],
                truncated: vec![]
            }
        );
    }

    #[test]
    fn views_are_colored_and_say_why_not() {
        let colors = Colors {
            fg: 1,
            ansi: std::array::from_fn(|i| 100 + i as u32),
        };
        let text = Loaded::Text {
            lines: vec!["fn x() {}".into()],
            truncated: vec![],
        };
        let v = view(Path::new("/w/a.rs"), text, 3, &colors);
        assert_eq!(v.lines[0].0, "fn x() {}");
        assert_eq!(v.lines[0].1[0], (0, 2, 105));
        assert_eq!(v.scroll_to, Some(3));
        assert_eq!(v.note, None);
        let v = view(Path::new("/w/a.bin"), Loaded::Binary, 0, &colors);
        assert!(v.lines.is_empty() && v.note.is_some() && v.scroll_to.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn special_files_are_refused() {
        // 大小报 0 的设备：不能一直读下去。
        assert!(matches!(load(Path::new("/dev/zero")), Loaded::Error(_)));
        assert!(matches!(load(Path::new("/")), Loaded::Error(_)));
    }

    #[test]
    fn big_files_are_not_highlighted() {
        let colors = Colors {
            fg: 1,
            ansi: [7; 16],
        };
        let lines: Vec<String> = (0..2).map(|_| "fn x() {}".repeat(200_000)).collect();
        let v = view(
            Path::new("/w/a.rs"),
            Loaded::Text {
                lines,
                truncated: vec![],
            },
            0,
            &colors,
        );
        // 超过 2 MB：一行一段正文色。
        assert_eq!(v.lines[0].1, vec![(0, v.lines[0].0.len() as u32, 1)]);
    }
}
