//! 从 UCD 生成 term-core 的 Unicode 表（`crates/term-core/src/unicode/tables.rs`）。
//!
//! 用法：`gen-unicode [--check] <UCD 目录>`。目录里的文件由 `fetch.sh` 取来（锁定版本、核对校验和）。
//! `--check` 不写文件：生成的内容与入库的不一样就失败（CI 用它保证表可复现、没被手改）。
//!
//! 做法：每个属性先摊成「每个码点一个值」的数组（先填 `@missing` 的默认值，再按文件里的行覆盖），
//! 算出每个码点的结论，再压成有序、不相交、已合并的区间。数组比区间运算好写也不容易错，
//! 一百一十万个码点不算什么。

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// 这份生成器对应的 Unicode 版本（与 `fetch.sh` 的 `VERSION` 一致；文件头里的版本对不上就失败）。
const VERSION: &str = "18.0.0";
const CODE_POINTS: usize = 0x11_0000;

/// 文件里的一行数据：码点区间与分号隔开的各个字段（去掉了注释与空白）。
#[derive(Debug, PartialEq, Eq)]
struct Line {
    first: u32,
    last: u32,
    fields: Vec<String>,
}

fn parse_range(text: &str) -> Option<(u32, u32)> {
    let hex = |s: &str| u32::from_str_radix(s.trim(), 16).ok();
    let (first, last) = match text.split_once("..") {
        Some((a, b)) => (hex(a)?, hex(b)?),
        None => {
            let v = hex(text)?;
            (v, v)
        }
    };
    (first <= last && (last as usize) < CODE_POINTS).then_some((first, last))
}

/// 数据行（`XXXX[..YYYY] ; 字段 ; 字段 # 注释`）与默认值行（`# @missing: XXXX..YYYY; 字段`），按出现的顺序。
/// 默认值行排在它后面的数据行之前就行：文件里它们总在数据前面。看不懂的行是错误，不悄悄跳过。
fn parse(text: &str) -> Result<Vec<Line>, String> {
    let mut out = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let body = match raw.strip_prefix("# @missing:") {
            Some(rest) => rest,
            None => raw.split('#').next().unwrap_or(""),
        };
        let body = body.trim();
        if body.is_empty() {
            continue;
        }
        let mut parts = body.split(';').map(str::trim);
        let range = parts.next().unwrap_or("");
        let (first, last) =
            parse_range(range).ok_or_else(|| format!("line {}: bad range {range:?}", n + 1))?;
        let fields: Vec<String> = parts.map(str::to_owned).collect();
        if fields.is_empty() {
            return Err(format!("line {}: no fields", n + 1));
        }
        out.push(Line {
            first,
            last,
            fields,
        });
    }
    Ok(out)
}

/// 把满足 `pick` 的行摊到数组上：`pick` 给出这一行在数组里的值，None = 这一行与这张表无关。
fn spread<T: Copy>(lines: &[Line], default: T, pick: impl Fn(&[String]) -> Option<T>) -> Vec<T> {
    let mut table = vec![default; CODE_POINTS];
    for line in lines {
        if let Some(value) = pick(&line.fields) {
            table[line.first as usize..=line.last as usize].fill(value);
        }
    }
    table
}

/// 数组里值为真的码点压成区间。
fn ranges(table: &[bool]) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for (cp, on) in table.iter().enumerate() {
        if !*on {
            continue;
        }
        let cp = cp as u32;
        match out.last_mut() {
            Some((_, last)) if *last + 1 == cp => *last = cp,
            _ => out.push((cp, cp)),
        }
    }
    out
}

/// 字素断点属性里要存表的那些（`Other` 不存；`LV` / `LVT` 按谚文音节的算术规则算，不存）。
const GCB_NAMES: [&str; 10] = [
    "Prepend",
    "CR",
    "LF",
    "Control",
    "Extend",
    "Regional_Indicator",
    "SpacingMark",
    "L",
    "V",
    "T",
];

struct Ucd {
    width: Vec<String>,
    category: Vec<String>,
    gcb: Vec<String>,
    extended_pictographic: Vec<bool>,
    default_ignorable: Vec<bool>,
    incb: Vec<String>,
    vs_base: Vec<bool>,
}

fn names(lines: &[Line], default: &str, field: usize) -> Vec<String> {
    let mut table = vec![default.to_owned(); CODE_POINTS];
    for line in lines {
        if let Some(value) = line.fields.get(field) {
            table[line.first as usize..=line.last as usize].fill(value.clone());
        }
    }
    table
}

fn read(dir: &Path, name: &str) -> Result<String, String> {
    let path = dir.join(name);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    // 文件头形如 `# EastAsianWidth-18.0.0.txt` 的核对版本；emoji 的两个文件头里不带版本号，
    // 它们靠 `fetch.sh` 的校验和。
    let first = text.lines().next().unwrap_or("");
    let versioned = first
        .split_once('-')
        .is_some_and(|(_, rest)| rest.starts_with(|c: char| c.is_ascii_digit()));
    if versioned && !first.contains(&format!("-{VERSION}.txt")) {
        return Err(format!(
            "{}: expected version {VERSION}, file says {first:?}",
            path.display()
        ));
    }
    Ok(text)
}

fn load(dir: &Path) -> Result<Ucd, String> {
    let eaw = parse(&read(dir, "EastAsianWidth.txt")?)?;
    let gc = parse(&read(dir, "DerivedGeneralCategory.txt")?)?;
    let gcb = parse(&read(dir, "GraphemeBreakProperty.txt")?)?;
    let emoji = parse(&read(dir, "emoji-data.txt")?)?;
    let core = parse(&read(dir, "DerivedCoreProperties.txt")?)?;
    let default_ignorable = spread(&core, false, |f| {
        (f[0] == "Default_Ignorable_Code_Point").then_some(true)
    });
    let incb: Vec<Line> = core
        .into_iter()
        .filter(|l| l.fields.first().is_some_and(|f| f == "InCB"))
        .collect();
    // 变体序列文件的格式不同：`基字符 FE0F ; emoji style; # …`，第一栏是两个码点。
    let mut vs_base = vec![false; CODE_POINTS];
    for raw in read(dir, "emoji-variation-sequences.txt")?.lines() {
        let body = raw.split('#').next().unwrap_or("").trim();
        if body.is_empty() {
            continue;
        }
        let mut cps = body.split(';').next().unwrap_or("").split_whitespace();
        let (Some(base), Some(selector)) = (cps.next(), cps.next()) else {
            return Err(format!("emoji-variation-sequences.txt: bad line {raw:?}"));
        };
        let (base, _) = parse_range(base).ok_or_else(|| format!("bad base in {raw:?}"))?;
        if !matches!(selector, "FE0E" | "FE0F") {
            return Err(format!(
                "emoji-variation-sequences.txt: bad selector in {raw:?}"
            ));
        }
        vs_base[base as usize] = true;
    }
    Ok(Ucd {
        width: names(&eaw, "N", 0),
        category: names(&gc, "Cn", 0),
        gcb: names(&gcb, "Other", 0),
        extended_pictographic: spread(&emoji, false, |f| {
            (f[0] == "Extended_Pictographic").then_some(true)
        }),
        default_ignorable,
        incb: names(&incb, "None", 1),
        vs_base,
    })
}

/// 默认（wcwidth 兼容）规则下不占格的码点。和 glibc 的 `wcwidth` 用同一套规则
/// （localedata/unicode-gen/utf8_gen.py）：程序多半是拿它算宽度的，两边一致比哪一边「更对」要紧。
///
/// - 一般类别 Mn、Me（组合符号）；
/// - Default_Ignorable_Code_Point（ZWJ / ZWNJ、变体选择符、双向控制符、标签、谚文填充符……）；
/// - 谚文的中声与终声（字素断点属性 V、T，限谚文字母的三个区块）：跟在初声后面拼成一个音节；
/// - 例外：软连字符 U+00AD 占一格；谚文初声填充符 U+115F 按它的 East Asian Width 占两格。
///
/// 不在其中、因而占一格的：别的 Cf（阿拉伯数字符号、行间注释符、埃及圣书体的排版控制符）、
/// 行 / 段分隔符（U+2028 / U+2029）。
fn zero_width(ucd: &Ucd, cp: usize) -> bool {
    if matches!(cp, 0xAD | 0x115F) {
        return false;
    }
    let jamo = matches!(cp, 0x1100..=0x11FF | 0xA960..=0xA97F | 0xD7B0..=0xD7FF);
    matches!(ucd.category[cp].as_str(), "Mn" | "Me")
        || ucd.default_ignorable[cp]
        || (jamo && matches!(ucd.gcb[cp].as_str(), "V" | "T"))
}

/// 占两格：East Asian Width 是 W 或 F，且不是零宽。
fn wide(ucd: &Ucd, cp: usize) -> bool {
    matches!(ucd.width[cp].as_str(), "W" | "F") && !zero_width(ucd, cp)
}

fn check_hangul(ucd: &Ucd) -> Result<(), String> {
    // 生成的表不存 LV / LVT：term-core 按 (码点 - AC00) % 28 算。这里核对 UCD 确实如此。
    for (cp, got) in ucd.gcb.iter().enumerate() {
        let want = match cp {
            0xAC00..=0xD7A3 if (cp - 0xAC00) % 28 == 0 => "LV",
            0xAC00..=0xD7A3 => "LVT",
            _ => continue,
        };
        if got != want {
            return Err(format!("U+{cp:04X}: expected GCB {want}, UCD says {got}"));
        }
    }
    if let Some(cp) = (0..CODE_POINTS)
        .find(|cp| !(0xAC00..=0xD7A3).contains(cp) && matches!(ucd.gcb[*cp].as_str(), "LV" | "LVT"))
    {
        return Err(format!(
            "U+{cp:04X}: LV / LVT outside the Hangul syllable block"
        ));
    }
    Ok(())
}

fn emit_ranges(out: &mut String, doc: &str, name: &str, table: &[(u32, u32)]) {
    let _ = writeln!(out, "\n/// {doc}");
    let _ = writeln!(out, "pub static {name}: &[(u32, u32)] = &[");
    for (first, last) in table {
        let _ = writeln!(out, "    (0x{first:04X}, 0x{last:04X}),");
    }
    out.push_str("];\n");
}

fn generate(ucd: &Ucd) -> Result<String, String> {
    check_hangul(ucd)?;
    let flags = |f: &dyn Fn(usize) -> bool| -> Vec<(u32, u32)> {
        ranges(&(0..CODE_POINTS).map(f).collect::<Vec<bool>>())
    };
    let mut out = String::new();
    let _ = writeln!(
        out,
        "//! 由 `tools/gen-unicode` 从 UCD {VERSION} 生成。不要手改：改生成器，重新生成\n\
         //! （`sh tools/gen-unicode/fetch.sh target/ucd && cargo run -p gen-unicode -- target/ucd`）。\n\
         //! 每张表都是有序、不相交、已合并的闭区间。\n\n\
         /// 这些表对应的 Unicode 版本。\n\
         pub const UNICODE_VERSION: &str = \"{VERSION}\";\n\n\
         /// 字素断点属性（UAX #29）。表里没有的码点是 `Other`；谚文音节的 LV / LVT 按算术规则算，不在表里。\n\
         #[derive(Clone, Copy, Debug, PartialEq, Eq)]\n\
         pub enum Gcb {{"
    );
    for name in GCB_NAMES {
        let _ = writeln!(out, "    {},", name.replace('_', ""));
    }
    out.push_str("}\n");
    emit_ranges(
        &mut out,
        "默认规则下占两格的码点（East Asian Width 为 W 或 F，且不是零宽）。",
        "WIDE",
        &flags(&|cp| wide(ucd, cp)),
    );
    emit_ranges(
        &mut out,
        "默认规则下不占格的码点（Mn、Me、多数 Cf、行 / 段分隔符、谚文的中声与终声）。",
        "ZERO_WIDTH",
        &flags(&|cp| zero_width(ucd, cp)),
    );
    out.push_str("\n/// 字素断点属性：(起, 止, 属性)。ZWJ（U+200D）单独判断，不在表里。\n");
    out.push_str("pub static GRAPHEME_BREAK: &[(u32, u32, Gcb)] = &[\n");
    let mut start = 0usize;
    for cp in 1..=CODE_POINTS {
        if cp < CODE_POINTS && ucd.gcb[cp] == ucd.gcb[start] {
            continue;
        }
        let name = ucd.gcb[start].as_str();
        if GCB_NAMES.contains(&name) {
            let _ = writeln!(
                out,
                "    (0x{start:04X}, 0x{:04X}, Gcb::{}),",
                cp - 1,
                name.replace('_', "")
            );
        } else if !matches!(name, "Other" | "ZWJ" | "LV" | "LVT") {
            return Err(format!(
                "U+{start:04X}: unknown Grapheme_Cluster_Break {name:?}"
            ));
        }
        start = cp;
    }
    out.push_str("];\n");
    emit_ranges(
        &mut out,
        "Extended_Pictographic（UTS #51）：ZWJ 序列的两端（规则 GB11）。",
        "EXTENDED_PICTOGRAPHIC",
        &flags(&|cp| ucd.extended_pictographic[cp]),
    );
    for (value, name, doc) in [
        (
            "Consonant",
            "INCB_CONSONANT",
            "Indic_Conjunct_Break=Consonant（规则 GB9c）。",
        ),
        (
            "Linker",
            "INCB_LINKER",
            "Indic_Conjunct_Break=Linker（规则 GB9c）。",
        ),
        (
            "Extend",
            "INCB_EXTEND",
            "Indic_Conjunct_Break=Extend（规则 GB9c）。",
        ),
    ] {
        emit_ranges(&mut out, doc, name, &flags(&|cp| ucd.incb[cp] == value));
    }
    emit_ranges(
        &mut out,
        "能接变体选择符（VS15 文本样式 / VS16 emoji 样式）的基字符（emoji-variation-sequences.txt）。",
        "EMOJI_VS_BASE",
        &flags(&|cp| ucd.vs_base[cp]),
    );
    Ok(out)
}

fn tables_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates/term-core/src/unicode/tables.rs")
}

fn run() -> Result<(), String> {
    let mut check = false;
    let mut dir = None;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--check" => check = true,
            _ if dir.is_none() => dir = Some(PathBuf::from(arg)),
            _ => return Err("usage: gen-unicode [--check] <ucd dir>".into()),
        }
    }
    let dir = dir.ok_or("usage: gen-unicode [--check] <ucd dir>")?;
    let generated = generate(&load(&dir)?)?;
    let path = tables_path();
    if check {
        let committed =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        // 检出时换行可能被改成 CRLF（Windows）：比较时不算。
        if committed.replace("\r\n", "\n") != generated {
            return Err(format!(
                "{} is not what the generator produces for UCD {VERSION}: regenerate it, do not edit by hand",
                path.display()
            ));
        }
        println!("gen-unicode: tables match UCD {VERSION}");
        return Ok(());
    }
    std::fs::write(&path, generated).map_err(|e| format!("{}: {e}", path.display()))?;
    println!("gen-unicode: wrote {}", path.display());
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("gen-unicode: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_data_lines_defaults_and_comments() {
        let text = "# EastAsianWidth-18.0.0.txt\n\
                    # @missing: 0000..10FFFF; N\n\
                    \n\
                    0020          ; Na # Zs       SPACE\n\
                    3400..4DBF    ; W  # Lo [6592] CJK\n\
                    094D          ; InCB; Linker # Mn\n";
        let lines = parse(text).unwrap();
        assert_eq!(lines.len(), 4);
        assert_eq!((lines[0].first, lines[0].last), (0, 0x10FFFF));
        assert_eq!(lines[0].fields, ["N"]);
        assert_eq!((lines[2].first, lines[2].last), (0x3400, 0x4DBF));
        assert_eq!(lines[3].fields, ["InCB", "Linker"]);
    }

    #[test]
    fn rejects_lines_it_does_not_understand() {
        assert!(parse("zzzz ; W\n").is_err());
        assert!(parse("0041\n").is_err());
        assert!(parse("0042..0041 ; W\n").is_err());
        assert!(parse("110000 ; W\n").is_err());
    }

    #[test]
    fn later_lines_override_defaults_and_ranges_merge() {
        let lines =
            parse("# @missing: 0000..10FFFF; N\n0041..0043 ; W\n0044 ; W\n0046 ; W\n0042 ; N\n")
                .unwrap();
        let table = spread(&lines, false, |f| Some(f[0] == "W"));
        // 0042 被后面的一行改回 N；0043、0044 相邻，合成一段。
        assert_eq!(ranges(&table), [(0x41, 0x41), (0x43, 0x44), (0x46, 0x46)]);
    }

    fn ucd(set: impl Fn(&mut Ucd)) -> Ucd {
        let mut u = Ucd {
            width: vec!["N".into(); CODE_POINTS],
            category: vec!["Lo".into(); CODE_POINTS],
            gcb: vec!["Other".into(); CODE_POINTS],
            extended_pictographic: vec![false; CODE_POINTS],
            default_ignorable: vec![false; CODE_POINTS],
            incb: vec!["None".into(); CODE_POINTS],
            vs_base: vec![false; CODE_POINTS],
        };
        set(&mut u);
        u
    }

    #[test]
    fn zero_width_wins_over_wide_and_has_its_exceptions() {
        let u = ucd(|u| {
            // 一个 East Asian Width 为 W 的组合符号（U+302A 就是这样）。
            u.width[0x302A] = "W".into();
            u.category[0x302A] = "Mn".into();
            u.width[0x4E00] = "W".into();
            for cp in [0xAD, 0x200B, 0x115F, 0x3164] {
                u.default_ignorable[cp] = true;
            }
            u.width[0x115F] = "W".into();
            u.width[0x3164] = "W".into();
            u.category[0x600] = "Cf".into();
            u.category[0x2028] = "Zl".into();
            u.gcb[0x1160] = "V".into();
            // 谚文区块之外的 V（别的文字的元音符号）不算。
            u.gcb[0x16D63] = "V".into();
        });
        assert!(zero_width(&u, 0x302A) && !wide(&u, 0x302A));
        assert!(wide(&u, 0x4E00) && !zero_width(&u, 0x4E00));
        assert!(!zero_width(&u, 0xAD), "soft hyphen takes a cell");
        assert!(zero_width(&u, 0x200B));
        assert!(wide(&u, 0x115F), "the choseong filler keeps its two cells");
        assert!(
            zero_width(&u, 0x3164) && !wide(&u, 0x3164),
            "other fillers are ignorable"
        );
        assert!(
            !zero_width(&u, 0x600),
            "format characters that are not ignorable take a cell"
        );
        assert!(!zero_width(&u, 0x2028), "line separator takes a cell");
        assert!(
            zero_width(&u, 0x1160),
            "Hangul medial vowels join the syllable"
        );
        assert!(!zero_width(&u, 0x16D63));
    }

    #[test]
    fn hangul_syllables_must_follow_the_arithmetic_rule() {
        let good = ucd(|u| {
            for (i, gcb) in u.gcb[0xAC00..=0xD7A3].iter_mut().enumerate() {
                *gcb = if i % 28 == 0 { "LV" } else { "LVT" }.into();
            }
        });
        assert!(check_hangul(&good).is_ok());
        let bad = ucd(|u| u.gcb[0xAC01] = "LV".into());
        assert!(check_hangul(&bad).is_err());
    }
}
