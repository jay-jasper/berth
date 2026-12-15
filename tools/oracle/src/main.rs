//! `berth-oracle FILE.berthrec`：用 alacritty_terminal 回放，打印文本快照。
//! 检查点与快照格式都来自 `berth_rec::snapshot`，所以和 `berth-rec replay` 的输出可以直接 diff。

use std::path::Path;
use std::process::ExitCode;

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor};
use berth_rec::replay::size_of;
use berth_rec::snapshot::{CellView, Col, Head, Line as Stroke, Paint, Sink, Snap, drive, to_text};

struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

fn col(c: Color) -> Col {
    match c {
        Color::Spec(rgb) => Col::Rgb(rgb.r, rgb.g, rgb.b),
        Color::Indexed(n) => Col::Indexed(n),
        Color::Named(n) => match n {
            NamedColor::Foreground | NamedColor::Background => Col::Default,
            // 0–15：普通与亮色的调色板位置。
            other if (other as usize) < 16 => Col::Indexed(other as usize as u8),
            _ => Col::Default,
        },
    }
}

struct Oracle {
    term: Term<VoidListener>,
    parser: Processor,
}

/// 模式的词表：和 `berth_rec::replay::mode_words` 同一批词、同一个顺序。
/// alacritty 没有 modifyOtherKeys（`mok=`）、urxvt 的鼠标编码、整屏反显（`reverse`）和 `?12` 的光标闪烁
///（`blink`），比对时这几个词从 term-core 一边去掉。
fn mode_words(mode: TermMode) -> Vec<String> {
    let mut out = Vec::new();
    if mode.contains(TermMode::APP_CURSOR) {
        out.push("app-cursor".to_string());
    }
    if mode.contains(TermMode::BRACKETED_PASTE) {
        out.push("paste".to_string());
    }
    if mode.contains(TermMode::MOUSE_MOTION) {
        out.push("mouse=any".to_string());
    } else if mode.contains(TermMode::MOUSE_DRAG) {
        out.push("mouse=button".to_string());
    } else if mode.contains(TermMode::MOUSE_REPORT_CLICK) {
        out.push("mouse=normal".to_string());
    }
    if mode.contains(TermMode::SGR_MOUSE) {
        out.push("mouse-enc=sgr".to_string());
    }
    if mode.contains(TermMode::FOCUS_IN_OUT) {
        out.push("focus".to_string());
    }
    // Kitty 键盘协议的标志位（规范里的数值）。
    let kitty = [
        (TermMode::DISAMBIGUATE_ESC_CODES, 1),
        (TermMode::REPORT_EVENT_TYPES, 2),
        (TermMode::REPORT_ALTERNATE_KEYS, 4),
        (TermMode::REPORT_ALL_KEYS_AS_ESC, 8),
        (TermMode::REPORT_ASSOCIATED_TEXT, 16),
    ]
    .iter()
    .filter(|(flag, _)| mode.contains(*flag))
    .map(|(_, bit)| bit)
    .sum::<u32>();
    if kitty != 0 {
        out.push(format!("kitty={kitty}"));
    }
    for (on, word) in [
        (mode.contains(TermMode::INSERT), "insert"),
        (mode.contains(TermMode::LINE_FEED_NEW_LINE), "lnm"),
        (mode.contains(TermMode::ORIGIN), "origin"),
        (!mode.contains(TermMode::LINE_WRAP), "no-wrap"),
        (mode.contains(TermMode::APP_KEYPAD), "keypad"),
    ] {
        if on {
            out.push(word.to_string());
        }
    }
    out
}

impl Oracle {
    /// alacritty 的解析器在同步输出（DEC 2026）期间把字节攒着不处理，等结束、超时或攒满；
    /// 超时要调用方来查。看屏幕、改尺寸之前把攒着的处理掉——term-core 是边收边改网格的，
    /// 两边要在「同样多的字节已经生效」的状态下比。
    fn flush(&mut self) {
        self.parser.stop_sync(&mut self.term);
    }
}

impl Sink for Oracle {
    fn output(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        self.flush();
        self.term.resize(Size {
            cols: cols as usize,
            rows: rows as usize,
        });
    }

    fn snap(&mut self, index: usize, t_ms: u32) -> Snap {
        self.flush();
        let term = &self.term;
        let (cols, rows) = (term.columns() as u16, term.screen_lines() as u16);
        let point = term.grid().cursor.point;
        let mode = *term.mode();
        let head = Head {
            cursor: (point.column.0 as u16, point.line.0 as u16),
            cursor_hidden: !mode.contains(TermMode::SHOW_CURSOR),
            alt: mode.contains(TermMode::ALT_SCREEN),
            modes: mode_words(mode),
        };
        Snap::build(index, t_ms, (cols, rows), head, |x, y| {
            let cell = &term.grid()[Line(i32::from(y))][Column(x as usize)];
            let spacer = cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
            let extra = cell.zerowidth().unwrap_or(&[]);
            let mut text = String::new();
            // alacritty 把制表符本身存在跳过的第一格里（复制文本时用）；屏幕上它是空白。
            let base = if cell.c == '\t' { ' ' } else { cell.c };
            // 空格上带着组合字符时空格也要写出来（否则组合字符没有依附的字）。
            if !spacer && (base != ' ' || !extra.is_empty()) {
                text.push(base);
                text.extend(extra.iter());
            }
            CellView {
                text,
                skip: cell.flags.contains(Flags::WIDE_CHAR_SPACER),
                paint: Paint {
                    fg: col(cell.fg),
                    bg: col(cell.bg),
                    bold: cell.flags.contains(Flags::BOLD),
                    inverse: cell.flags.contains(Flags::INVERSE),
                    faint: cell.flags.contains(Flags::DIM),
                    italic: cell.flags.contains(Flags::ITALIC),
                    hidden: cell.flags.contains(Flags::HIDDEN),
                    strike: cell.flags.contains(Flags::STRIKEOUT),
                    underline: if cell.flags.contains(Flags::UNDERCURL) {
                        Stroke::Curly
                    } else if cell.flags.contains(Flags::DOTTED_UNDERLINE) {
                        Stroke::Dotted
                    } else if cell.flags.contains(Flags::DASHED_UNDERLINE) {
                        Stroke::Dashed
                    } else if cell.flags.contains(Flags::DOUBLE_UNDERLINE) {
                        Stroke::Double
                    } else if cell.flags.contains(Flags::UNDERLINE) {
                        Stroke::Single
                    } else {
                        Stroke::None
                    },
                    underline_color: cell.underline_color().map_or(Col::Default, col),
                    // alacritty 不记闪烁与上划线：term-core 一边在比对前去掉（见 `comparable`）。
                    ..Paint::DEFAULT
                },
            }
        })
    }
}

fn oracle_snaps(head: &serde_json::Value, records: &[berth_rec::Record]) -> Vec<Snap> {
    let (cols, rows) = size_of(head);
    let size = Size {
        cols: cols as usize,
        rows: rows as usize,
    };
    let mut oracle = Oracle {
        term: Term::new(
            Config {
                kitty_keyboard: true,
                ..Config::default()
            },
            &size,
            VoidListener,
        ),
        parser: Processor::new(),
    };
    drive(records, &mut oracle)
}

fn load(path: &Path) -> Result<(serde_json::Value, Vec<berth_rec::Record>), String> {
    std::fs::File::open(path)
        .and_then(|file| berth_rec::read_all(std::io::BufReader::new(file)))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// 一条结论：某一段录制的某些检查点上，term-core 与对照内核不一致，谁对、为什么。
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Verdict {
    /// `raw/09-charset`（相对 corpus/，不带扩展名）。
    file: String,
    /// 这条结论管哪些差异：`"检查点:指纹"`，一个检查点一项。指纹是那个检查点上两边差异的摘要
    ///（哪几行不同、两边各是什么）——差异变了（多了一处、少了一处、内容不同）指纹就对不上，
    /// 结论不再生效，要人重新看。`compare` 报差异时会把指纹打出来。
    diffs: Vec<String>,
    /// `term-core`（term-core 错或还没实现）、`oracle`（对照内核错）、`both-ok`（规范允许的差别）。
    who: String,
    why: String,
}

#[derive(serde::Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Verdicts {
    #[serde(default)]
    verdict: Vec<Verdict>,
}

/// 两边的快照文本里不同的行：`(行号, term-core, oracle)`，行号从 1 起；一边没有的行记成空。
fn differing_lines(ours: &str, theirs: &str) -> Vec<(usize, String, String)> {
    let (a, b): (Vec<&str>, Vec<&str>) = (ours.lines().collect(), theirs.lines().collect());
    (0..a.len().max(b.len()))
        .filter_map(|i| {
            let (x, y) = (a.get(i).copied(), b.get(i).copied());
            (x != y).then(|| {
                (
                    i + 1,
                    x.unwrap_or("").to_string(),
                    y.unwrap_or("").to_string(),
                )
            })
        })
        .collect()
}

/// 差异的指纹：FNV-1a（32 位）。只为认出「还是不是上次看过的那处差异」，不防碰撞攻击。
fn fingerprint(diff: &[(usize, String, String)]) -> String {
    let mut h: u32 = 0x811c_9dc5;
    let mut eat = |bytes: &[u8]| {
        for b in bytes {
            h = (h ^ u32::from(*b)).wrapping_mul(0x0100_0193);
        }
        h = (h ^ 0xff).wrapping_mul(0x0100_0193);
    };
    // 表头里的时间是录制时的时刻，重录就变；它不是差异的一部分。
    let timeless = |text: &str| -> String {
        text.split(' ')
            .filter(|w| !(w.starts_with("t=") && w.ends_with("ms")))
            .collect::<Vec<_>>()
            .join(" ")
    };
    for (line, ours, theirs) in diff {
        eat(line.to_string().as_bytes());
        if *line == 1 {
            eat(timeless(ours).as_bytes());
            eat(timeless(theirs).as_bytes());
        } else {
            eat(ours.as_bytes());
            eat(theirs.as_bytes());
        }
    }
    format!("{h:08x}")
}

/// 对照内核表达不了的属性从 term-core 的画法里去掉（闪烁、上划线：alacritty 不记）。
fn comparable(paint: Paint) -> Paint {
    Paint {
        blink: false,
        overline: false,
        ..paint
    }
}

/// 对照内核表达不了的词从表头里去掉（它没有这个概念，不是差异）。
fn normalize(text: &str) -> String {
    let Some((head, rest)) = text.split_once('\n') else {
        return text.to_string();
    };
    let words: Vec<String> = head
        .split(' ')
        .filter_map(|word| match word.strip_prefix("modes=") {
            None => Some(word.to_string()),
            Some(list) => {
                let kept: Vec<&str> = list
                    .split(',')
                    .filter(|m| {
                        !m.starts_with("mok=")
                            && !m.starts_with("lr=")
                            && !matches!(
                                *m,
                                "mouse-enc=urxvt"
                                    | "reverse"
                                    | "blink"
                                    | "backarrow-bs"
                                    | "graphemes"
                                    | "rev-wrap"
                                    | "rev-wrap-ext"
                            )
                    })
                    .collect();
                (!kept.is_empty()).then(|| format!("modes={}", kept.join(",")))
            }
        })
        .collect();
    format!("{}\n{rest}", words.join(" "))
}

/// 对 `corpus` 下每一段录制，逐个检查点比对 term-core 与对照内核；有结论的差异只计数。
/// 没有结论的差异（包括指纹对不上的）、或者结论里列了但那里已经没有这处差异，都算失败。
fn compare(corpus: &Path, verbose: bool) -> Result<bool, String> {
    let verdicts: Verdicts = match std::fs::read_to_string(corpus.join("verdicts.toml")) {
        Ok(text) => toml::from_str(&text).map_err(|e| format!("verdicts.toml: {e}"))?,
        Err(_) => Verdicts::default(),
    };
    // (文件, 检查点) → (指纹, 结论的下标)
    let mut known: std::collections::BTreeMap<(String, usize), (String, usize)> =
        std::collections::BTreeMap::new();
    for (i, v) in verdicts.verdict.iter().enumerate() {
        if !matches!(v.who.as_str(), "term-core" | "oracle" | "both-ok") {
            return Err(format!("verdicts.toml: {}: who = {:?}", v.file, v.who));
        }
        if v.why.trim().is_empty() {
            return Err(format!("verdicts.toml: {}: 结论要写原因", v.file));
        }
        if v.diffs.is_empty() {
            return Err(format!("verdicts.toml: {}: diffs 是空的", v.file));
        }
        for d in &v.diffs {
            let parsed = d
                .split_once(':')
                .and_then(|(n, fp)| Some((n.parse::<usize>().ok()?, fp.to_string())));
            let Some((n, fp)) = parsed else {
                return Err(format!(
                    "verdicts.toml: {}: diffs 里的 {d:?} 不是「检查点:指纹」",
                    v.file
                ));
            };
            if known.insert((v.file.clone(), n), (fp, i)).is_some() {
                return Err(format!("verdicts.toml: {} 的检查点 {n} 有两条结论", v.file));
            }
        }
    }
    let mut recordings = Vec::new();
    for app in std::fs::read_dir(corpus)
        .map_err(|e| e.to_string())?
        .flatten()
    {
        if !app.path().is_dir() {
            continue;
        }
        for f in std::fs::read_dir(app.path())
            .map_err(|e| e.to_string())?
            .flatten()
        {
            if f.path().extension().is_some_and(|e| e == "berthrec") {
                recordings.push(f.path());
            }
        }
    }
    recordings.sort();
    let (mut same, mut explained, mut unexplained) = (0usize, 0usize, 0usize);
    let mut used: std::collections::BTreeSet<(String, usize)> = std::collections::BTreeSet::new();
    let mut changed: std::collections::BTreeSet<(String, usize)> =
        std::collections::BTreeSet::new();
    let mut by_who: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for rec in &recordings {
        let name = rec
            .strip_prefix(corpus)
            .unwrap_or(rec)
            .with_extension("")
            .to_string_lossy()
            .replace('\\', "/");
        let (head, records) = load(rec)?;
        let ours = berth_rec::replay::replay_with(size_of(&head), &records, comparable);
        let theirs = oracle_snaps(&head, &records);
        if ours.len() != theirs.len() {
            return Err(format!(
                "{name}: 检查点数不一样（{} 与 {}）",
                ours.len(),
                theirs.len()
            ));
        }
        for (a, b) in ours.iter().zip(&theirs) {
            let ta = normalize(&to_text(std::slice::from_ref(a)));
            let tb = normalize(&to_text(std::slice::from_ref(b)));
            if ta == tb {
                same += 1;
                continue;
            }
            let diff = differing_lines(&ta, &tb);
            let fp = fingerprint(&diff);
            let key = (name.clone(), a.index);
            match known.get(&key) {
                Some((want, i)) if *want == fp => {
                    used.insert(key);
                    explained += 1;
                    let v = &verdicts.verdict[*i];
                    *by_who.entry(v.who.as_str()).or_default() += 1;
                    if verbose {
                        println!("  已有结论 {name} #{}（{}）: {}", a.index, v.who, v.why);
                    }
                }
                other => {
                    unexplained += 1;
                    match other {
                        Some((want, _)) => {
                            changed.insert(key);
                            println!(
                                "差异变了 {name} 检查点 {}：结论里的指纹是 {want}，现在是 {fp}（重新看，再改 diffs 里的 \"{}:{fp}\"）",
                                a.index, a.index
                            );
                        }
                        None => println!(
                            "没有结论的差异 {name} 检查点 {}（写进 diffs：\"{}:{fp}\"）",
                            a.index, a.index
                        ),
                    }
                    let shown = if verbose { diff.len() } else { 6 };
                    for (line, x, y) in diff.iter().take(shown) {
                        println!("    第 {line} 行\n      term-core: {x}\n      oracle:    {y}");
                    }
                    if diff.len() > shown {
                        println!(
                            "    ……还有 {} 行不同（--verbose 全部列出）",
                            diff.len() - shown
                        );
                    }
                }
            }
        }
    }
    // 结论里列了、但那个检查点现在两边一致（或者已经没有那个检查点）：过时。
    // 指纹对不上的上面已经报过「差异变了」，不重复算。
    let mut gone = 0usize;
    for (file, n) in known
        .keys()
        .filter(|k| !used.contains(*k) && !changed.contains(*k))
    {
        gone += 1;
        println!("结论已经过时：{file} 的检查点 {n} 不再有差异（从 diffs 里删掉它）");
    }
    println!(
        "{} 段录制：{same} 个检查点一致，{explained} 个有结论的差异（{}），{unexplained} 个没有结论的差异，{gone} 条过时的结论",
        recordings.len(),
        by_who
            .iter()
            .map(|(k, n)| format!("{k} {n}"))
            .collect::<Vec<_>>()
            .join("、"),
    );
    Ok(unexplained == 0 && gone == 0)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["compare", dir] | ["compare", dir, "--verbose"] => {
            match compare(Path::new(dir), args.len() == 3) {
                Ok(true) => ExitCode::SUCCESS,
                Ok(false) => ExitCode::FAILURE,
                Err(e) => {
                    eprintln!("berth-oracle: {e}");
                    ExitCode::from(2)
                }
            }
        }
        [path] if *path != "compare" => match load(Path::new(path)) {
            Ok((head, records)) => {
                print!("{}", to_text(&oracle_snaps(&head, &records)));
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("berth-oracle: {e}");
                ExitCode::FAILURE
            }
        },
        _ => {
            eprintln!(
                "usage:\n  berth-oracle FILE.berthrec\n  berth-oracle compare CORPUS_DIR [--verbose]"
            );
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use berth_rec::{DIR_INPUT, DIR_OUTPUT, Record};

    fn head() -> serde_json::Value {
        serde_json::json!({ "v": 1, "cols": 10, "rows": 2 })
    }

    fn out(t_ms: u32, s: &str) -> Record {
        Record {
            t_ms,
            dir: DIR_OUTPUT,
            bytes: s.as_bytes().to_vec(),
        }
    }

    #[test]
    fn output_inside_synchronized_update_is_visible_at_checkpoints() {
        // alacritty 在 2026 期间把字节攒着；检查点落在帧中间、或者录制结束时还没关，都要看得到已经收到的内容。
        let input = Record {
            t_ms: 2,
            dir: DIR_INPUT,
            bytes: b"x".to_vec(),
        };
        let records = [out(1, "\x1b[?2026hab"), input, out(3, "cd")];
        let snaps = oracle_snaps(&head(), &records);
        assert_eq!(snaps.len(), 2);
        assert_eq!(snaps[0].lines[0], "ab");
        assert_eq!(snaps[1].lines[0], "abcd");
        // 和 term-core 在同样的检查点上一致。
        let ours = berth_rec::replay::replay((10, 2), &records);
        assert_eq!(to_text(&ours), to_text(&snaps));
    }

    #[test]
    fn modes_and_hidden_cursor_use_the_shared_vocabulary() {
        let on = "\x1b[?1h\x1b[?2004h\x1b[?1002h\x1b[?1006h\x1b[?1004h\x1b[>3u\x1b[?25l\x1b[2;4H";
        let records = [out(1, on)];
        let theirs = to_text(&oracle_snaps(&head(), &records));
        assert!(
            theirs.starts_with(
                "# checkpoint 0 t=1ms 10x2 cursor=3,1 hidden \
                 modes=app-cursor,paste,mouse=button,mouse-enc=sgr,focus,kitty=3\n"
            ),
            "{theirs}"
        );
        assert_eq!(
            to_text(&berth_rec::replay::replay((10, 2), &records)),
            theirs
        );
    }

    #[test]
    fn attributes_agree_with_term_core() {
        // 两边都认的属性，写法各试一种；闪烁与上划线对照内核不记，比对前从 term-core 一边去掉。
        let sgr = "\x1b[1ma\x1b[0;2mb\x1b[0;3mc\x1b[0;4md\x1b[0;4:2me\x1b[0;4:3;58:5:9mf\
                   \x1b[0;4:4mg\x1b[0;4:5;58:2::1:2:3mh\x1b[0;7mi\x1b[0;8mj\x1b[0;9mk\
                   \x1b[0;5;53;31ml";
        let records = [out(1, sgr)];
        let head = serde_json::json!({ "v": 1, "cols": 16, "rows": 1 });
        let theirs = to_text(&oracle_snaps(&head, &records));
        let ours = to_text(&berth_rec::replay::replay_with(
            (16, 1),
            &records,
            comparable,
        ));
        assert_eq!(ours, theirs);
        assert!(
            ours.contains("5-5 ul=curly ulc=9") && ours.contains("11-11 fg=1"),
            "{ours}"
        );
        // 不去掉的话 term-core 一边多两个词。
        let raw = to_text(&berth_rec::replay::replay((16, 1), &records));
        assert!(raw.contains("11-11 fg=1 blink overline"), "{raw}");
        // 已知的不同：SGR 21 在 xterm（与 ECMA-48）里是双下划线，alacritty 当成「取消粗体」。
        // term-core 跟 xterm；语料里出现它时要在 verdicts.toml 里下结论（who = "oracle"）。
        let records = [out(1, "\x1b[1;21mx")];
        let ours = to_text(&berth_rec::replay::replay_with(
            (16, 1),
            &records,
            comparable,
        ));
        let theirs = to_text(&oracle_snaps(&head, &records));
        assert!(ours.ends_with("@ 0: 0-0 bold ul=double\n"), "{ours}");
        assert!(
            !theirs.contains("ul=double") && !theirs.contains("bold"),
            "{theirs}"
        );
    }

    #[test]
    fn combining_mark_on_a_space_is_kept() {
        let snaps = oracle_snaps(&head(), &[out(1, "a \u{301}b")]);
        assert_eq!(snaps[0].lines[0], "a \u{301}b");
    }

    #[test]
    fn fingerprint_follows_the_difference_not_the_time() {
        let a = "# checkpoint 2 t=10ms 4x1 cursor=1,0\n|ab|\n";
        let b = "# checkpoint 2 t=10ms 4x1 cursor=2,0\n|abc|\n";
        let later = |s: &str| s.replace("t=10ms", "t=977ms");
        let base = fingerprint(&differing_lines(a, b));
        // 重录之后时间变了，差异还是那处差异。
        assert_eq!(base, fingerprint(&differing_lines(&later(a), &later(b))));
        // 差异多了一行、或者内容变了，指纹就变。
        let more = fingerprint(&differing_lines(a, &b.replace("|abc|", "|abc|\n|x|")));
        assert_ne!(base, more);
        assert_ne!(
            base,
            fingerprint(&differing_lines(a, &b.replace("abc", "abd")))
        );
        // 一样的两段没有差异。
        assert!(differing_lines(a, a).is_empty());
    }

    #[test]
    fn words_the_oracle_cannot_express_are_dropped_from_the_header() {
        let ours = "# checkpoint 0 t=1ms 4x1 cursor=0,0 modes=paste,mouse-enc=urxvt,mok=2\n||\n";
        assert_eq!(
            normalize(ours),
            "# checkpoint 0 t=1ms 4x1 cursor=0,0 modes=paste\n||\n"
        );
        let only = "# checkpoint 0 t=1ms 4x1 cursor=0,0 alt modes=mok=1\n||\n";
        assert_eq!(
            normalize(only),
            "# checkpoint 0 t=1ms 4x1 cursor=0,0 alt\n||\n"
        );
    }

    #[test]
    fn verdicts_reject_unknown_fields() {
        let text = "[[verdict]]\nfile = \"a\"\ndiffs = [\"0:00000000\"]\nwho = \"oracle\"\nwhy = \"x\"\ncheckpoint = 3\n";
        assert!(toml::from_str::<Verdicts>(text).is_err());
    }
}
