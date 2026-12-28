//! 导入：按内容判断格式（不看扩展名），转成 Berth 的主题（spec §5.6）。别家的只有终端颜色，界面颜色由推导补。

use crate::model::{Backdrop, Seeds, TerminalColors};
use crate::{Rgba, ThemeFile};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Berth,
    ITerm,
    Ghostty,
    Base16,
    Warp,
}

pub fn sniff(bytes: &[u8]) -> Option<Format> {
    if bytes.starts_with(b"bplist") {
        return Some(Format::ITerm);
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let head: String = text.chars().take(4096).collect();
    if head.contains("<plist") || head.contains("<!DOCTYPE plist") {
        return Some(Format::ITerm);
    }
    // Berth 自己的主题也可能有 `palette =`：先认它。
    if head.lines().any(|l| l.trim() == "[seeds]") {
        return Some(Format::Berth);
    }
    if head.contains("base00") {
        return Some(Format::Base16);
    }
    if head.contains("palette =") || head.contains("palette=") {
        return Some(Format::Ghostty);
    }
    if head.contains("terminal_colors") {
        return Some(Format::Warp);
    }
    if head.contains("= #") {
        return Some(Format::Ghostty);
    }
    None
}

/// 别家格式读出来的终端颜色（缺的是 None）。
#[derive(Default)]
struct Terminal {
    background: Option<Rgba>,
    foreground: Option<Rgba>,
    cursor: Option<Rgba>,
    selection: Option<Rgba>,
    palette: [Option<Rgba>; 16],
}

fn hex(s: &str) -> Option<Rgba> {
    let s = s.trim().trim_matches('"').trim_matches('\'');
    Rgba::parse(s).or_else(|| Rgba::parse(&format!("#{s}")))
}

/// iTerm2 的 XML plist：`<key>名字</key><dict>…Red/Green/Blue Component <real>…</dict>`。
fn iterm(text: &str) -> Terminal {
    let mut t = Terminal::default();
    let mut rest = text;
    while let Some(k) = rest.find("<key>") {
        rest = &rest[k + 5..];
        let Some(end) = rest.find("</key>") else {
            break;
        };
        let key = rest[..end].trim().to_string();
        rest = &rest[end..];
        // 值是紧跟着的 dict（中间只有空白）才是颜色；不往后找，大文件不会平方级地慢。
        let after = rest[6..].trim_start();
        if !after.starts_with("<dict>") {
            continue;
        }
        let open = rest.len() - after.len();
        let Some(close) = rest.find("</dict>") else {
            break;
        };
        let body = &rest[open..close];
        let comp = |name: &str| -> Option<u8> {
            let at = body.find(&format!("<key>{name} Component</key>"))?;
            let after = &body[at..];
            let r = after.find("<real>")? + 6;
            let e = r + after[r..].find("</real>")?;
            let v: f32 = after[r..e].trim().parse().ok()?;
            Some((v.clamp(0.0, 1.0) * 255.0).round() as u8)
        };
        let color = (|| {
            Some(Rgba {
                r: comp("Red")?,
                g: comp("Green")?,
                b: comp("Blue")?,
                a: 255,
            })
        })();
        rest = &rest[close..];
        let Some(c) = color else { continue };
        match key.as_str() {
            "Background Color" => t.background = Some(c),
            "Foreground Color" => t.foreground = Some(c),
            "Cursor Color" => t.cursor = Some(c),
            "Selection Color" => t.selection = Some(c),
            k => {
                if let Some(n) = k
                    .strip_prefix("Ansi ")
                    .and_then(|k| k.strip_suffix(" Color"))
                    && let Ok(n) = n.trim().parse::<usize>()
                    && n < 16
                {
                    t.palette[n] = Some(c);
                }
            }
        }
    }
    t
}

fn ghostty(text: &str) -> Terminal {
    let mut t = Terminal::default();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') && !line.contains('=') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        match k.trim() {
            "background" => t.background = hex(v),
            "foreground" => t.foreground = hex(v),
            "cursor-color" => t.cursor = hex(v),
            "selection-background" => t.selection = hex(v),
            "palette" => {
                if let Some((n, c)) = v.split_once('=')
                    && let Ok(n) = n.trim().parse::<usize>()
                    && n < 16
                {
                    t.palette[n] = hex(c);
                }
            }
            _ => {}
        }
    }
    t
}

/// 两层的 YAML：`键: 值`（值可带引号），返回 (上一级, 键, 值)。
fn yaml(text: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mut parent = String::new();
    let mut grand = String::new();
    for line in text.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        let Some((k, v)) = line.trim().split_once(':') else {
            continue;
        };
        let (k, v) = (k.trim().to_string(), unquote(strip_comment(v.trim())));
        if v.is_empty() {
            if indent == 0 {
                grand = k;
                parent.clear();
            } else {
                parent = k;
            }
            continue;
        }
        if indent == 0 {
            // 最上层带值的键结束了前面的一节。
            grand.clear();
            parent.clear();
        }
        let at = match indent {
            0 => String::new(),
            _ if parent.is_empty() => grand.clone(),
            _ => format!("{grand}.{parent}"),
        };
        out.push((at, k, v));
    }
    out
}

/// 行尾的 ` # 注释`；引号里的 `#`（颜色写成 "#rrggbb"）不算。
fn strip_comment(v: &str) -> &str {
    let mut quote = None;
    let bytes = v.as_bytes();
    for (i, c) in v.char_indices() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '#') if i > 0 && bytes[i - 1] == b' ' => return v[..i].trim_end(),
            _ => {}
        }
    }
    v
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    for q in ['"', '\''] {
        if v.len() >= 2 && v.starts_with(q) && v.ends_with(q) {
            return v[1..v.len() - 1].to_string();
        }
    }
    v.to_string()
}

fn base16(text: &str) -> Terminal {
    let mut base = [None; 16];
    for (at, k, v) in yaml(text) {
        // 旧格式在最上层，新格式（tinted-theming）在 `palette:` 下面。
        if (at.is_empty() || at == "palette")
            && let Some(n) = k.strip_prefix("base0")
            && n.len() == 1
            && let Ok(n) = usize::from_str_radix(n, 16)
        {
            base[n] = hex(&v);
        }
    }
    // base16 的标准映射：00 背景、05 前景、08–0E 红黄绿青蓝紫等。
    const MAP: [usize; 16] = [
        0x0, 0x8, 0xB, 0xA, 0xD, 0xE, 0xC, 0x5, 0x3, 0x8, 0xB, 0xA, 0xD, 0xE, 0xC, 0x7,
    ];
    Terminal {
        background: base[0],
        foreground: base[5],
        cursor: base[5],
        selection: base[2],
        palette: MAP.map(|i| base[i]),
    }
}

fn warp(text: &str) -> Terminal {
    const NAMES: [&str; 8] = [
        "black", "red", "green", "yellow", "blue", "magenta", "cyan", "white",
    ];
    let mut t = Terminal::default();
    for (at, k, v) in yaml(text) {
        match (at.as_str(), k.as_str()) {
            ("", "background") => t.background = hex(&v),
            ("", "foreground") => t.foreground = hex(&v),
            ("", "accent") => t.cursor = hex(&v),
            (group, name) => {
                let base = match group {
                    "terminal_colors.normal" => 0,
                    "terminal_colors.bright" => 8,
                    _ => continue,
                };
                if let Some(i) = NAMES.iter().position(|n| *n == name) {
                    t.palette[base + i] = hex(&v);
                }
            }
        }
    }
    t
}

/// 终端颜色 → 主题：缺的用默认补，缺了什么写进警告。
fn theme_of(t: Terminal, name: &str) -> (ThemeFile, Vec<String>) {
    let mut w = Vec::new();
    let background = t.background.unwrap_or_else(|| {
        w.push("no background color; using #1e1e2e".into());
        Rgba::rgb(0x1e1e2e)
    });
    let dark = crate::color::to_oklch(background).0 < 0.6;
    let foreground = t.foreground.unwrap_or_else(|| {
        w.push("no foreground color; using a default".into());
        if dark {
            Rgba::rgb(0xe0e0e0)
        } else {
            Rgba::rgb(0x202020)
        }
    });
    let missing: Vec<String> = (0..16)
        .filter(|i| t.palette[*i].is_none())
        .map(|i| i.to_string())
        .collect();
    if !missing.is_empty() {
        w.push(format!(
            "palette colors {} missing; derived from the background",
            missing.join(", ")
        ));
    }
    let derived = {
        let probe = ThemeFile {
            name: String::new(),
            name_en: None,
            appearance: None,
            pairs_with_icon: None,
            family: None,
            seeds: Seeds {
                background,
                text: foreground,
                accent: foreground,
                accent2: None,
                success: None,
                warning: None,
                danger: None,
            },
            backdrop: Backdrop::Solid,
            terminal: TerminalColors::default(),
            overrides: Vec::new(),
        };
        crate::derive(&probe).0.term.ansi
    };
    let palette: Vec<Rgba> = (0..16)
        .map(|i| t.palette[i].unwrap_or(derived[i]))
        .collect();
    let accent = t.cursor.unwrap_or(palette[4]);
    let file = ThemeFile {
        name: name.to_string(),
        name_en: None,
        appearance: None,
        pairs_with_icon: None,
        family: None,
        seeds: Seeds {
            background,
            text: foreground,
            accent,
            accent2: Some(palette[5]),
            success: Some(palette[2]),
            warning: Some(palette[3]),
            danger: Some(palette[1]),
        },
        backdrop: Backdrop::Solid,
        terminal: TerminalColors {
            background: Some(background),
            foreground: Some(foreground),
            cursor: t.cursor,
            selection: t.selection,
            palette,
        },
        overrides: Vec::new(),
    };
    (file, w)
}

pub fn import(bytes: &[u8], fallback_name: &str) -> Result<(ThemeFile, Vec<String>), String> {
    let format =
        sniff(bytes).ok_or("unrecognised theme file (iTerm2, Ghostty, base16, Warp or Berth)")?;
    if bytes.starts_with(b"bplist") {
        return Err("binary plist: export it from iTerm2 as XML (.itermcolors)".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "not UTF-8 text")?;
    let terminal = match format {
        Format::Berth => return ThemeFile::parse(text),
        Format::ITerm => iterm(text),
        Format::Ghostty => ghostty(text),
        Format::Base16 => base16(text),
        Format::Warp => warp(text),
    };
    // base16 / Warp 文件里写着名字的用它的。
    let named = yaml(text)
        .into_iter()
        .find(|(at, k, _)| at.is_empty() && (k == "scheme" || k == "name"))
        .map(|(_, _, v)| v.trim().to_string())
        .filter(|n| !n.is_empty() && matches!(format, Format::Base16 | Format::Warp));
    Ok(theme_of(
        terminal,
        named.as_deref().unwrap_or(fallback_name),
    ))
}

/// 文件名里不能有的字符换成 `-`。
fn file_name(name: &str) -> String {
    let n: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '-'
            } else {
                c
            }
        })
        .collect();
    let n = n.trim().trim_matches('.').to_string();
    if n.is_empty() { "theme".into() } else { n }
}

/// 导入并装进 themes 目录：(主题名, 写到哪, 提示)。重名（文件或主题名）加 2、3……，主题名跟着改。
pub fn install(
    bytes: &[u8],
    fallback_name: &str,
    dir: &std::path::Path,
) -> Result<(String, std::path::PathBuf, Vec<String>), String> {
    if bytes.len() > 1024 * 1024 {
        return Err("larger than 1 MiB".into());
    }
    let (mut theme, warnings) = import(bytes, fallback_name)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let taken: Vec<String> = crate::list_themes(Some(dir))
        .into_iter()
        .map(|t| t.0)
        .collect();
    let base = theme.name.clone();
    let mut n = 1;
    let path = loop {
        let name = if n == 1 {
            base.clone()
        } else {
            format!("{base} {n}")
        };
        let path = dir.join(format!("{}.toml", file_name(&name)));
        if !path.exists() && !taken.contains(&name) {
            theme.name = name;
            break path;
        }
        n += 1;
    };
    std::fs::write(&path, theme.to_toml()).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok((theme.name, path, warnings))
}
