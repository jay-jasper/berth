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
use berth_rec::snapshot::{CellView, Col, Paint, Sink, Snap, drive, to_text};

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

impl Sink for Oracle {
    fn output(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        self.term.resize(Size {
            cols: cols as usize,
            rows: rows as usize,
        });
    }

    fn snap(&mut self, index: usize, t_ms: u32) -> Snap {
        let term = &self.term;
        let (cols, rows) = (term.columns() as u16, term.screen_lines() as u16);
        let point = term.grid().cursor.point;
        let cursor = term
            .mode()
            .contains(TermMode::SHOW_CURSOR)
            .then_some((point.column.0 as u16, point.line.0 as u16));
        let alt = term.mode().contains(TermMode::ALT_SCREEN);
        Snap::build(index, t_ms, (cols, rows), cursor, alt, |x, y| {
            let cell = &term.grid()[Line(i32::from(y))][Column(x as usize)];
            let spacer = cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER);
            let mut text = String::new();
            // alacritty 把制表符本身存在跳过的第一格里（复制文本时用）；屏幕上它是空白。
            if !spacer && cell.c != ' ' && cell.c != '\t' {
                text.push(cell.c);
                if let Some(extra) = cell.zerowidth() {
                    text.extend(extra.iter());
                }
            }
            CellView {
                text,
                skip: cell.flags.contains(Flags::WIDE_CHAR_SPACER),
                paint: Paint {
                    fg: col(cell.fg),
                    bg: col(cell.bg),
                    bold: cell.flags.contains(Flags::BOLD),
                    inverse: cell.flags.contains(Flags::INVERSE),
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
        term: Term::new(Config::default(), &size, VoidListener),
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
struct Verdict {
    /// `raw/09-charset`（相对 corpus/，不带扩展名）。
    file: String,
    /// 哪些检查点；不写 = 这一段的全部。
    #[serde(default)]
    checkpoints: Vec<usize>,
    /// `term-core`（term-core 错或还没实现）、`oracle`（对照内核错）、`both-ok`（规范允许的差别）。
    who: String,
    why: String,
}

#[derive(serde::Deserialize, Default)]
struct Verdicts {
    #[serde(default)]
    verdict: Vec<Verdict>,
}

fn first_difference(a: &str, b: &str) -> String {
    for (i, (x, y)) in a.lines().zip(b.lines()).enumerate() {
        if x != y {
            return format!(
                "line {}:\n      term-core: {x}\n      oracle:    {y}",
                i + 1
            );
        }
    }
    format!(
        "line counts differ ({} vs {})",
        a.lines().count(),
        b.lines().count()
    )
}

/// 对 `corpus` 下每一段录制，逐个检查点比对 term-core 与对照内核；有结论的差异只计数。
/// 没有结论的差异、或者结论已经过时（那里不再有差异），都算失败。
fn compare(corpus: &Path, verbose: bool) -> Result<bool, String> {
    let verdicts: Verdicts = match std::fs::read_to_string(corpus.join("verdicts.toml")) {
        Ok(text) => toml::from_str(&text).map_err(|e| format!("verdicts.toml: {e}"))?,
        Err(_) => Verdicts::default(),
    };
    for v in &verdicts.verdict {
        if !matches!(v.who.as_str(), "term-core" | "oracle" | "both-ok") {
            return Err(format!("verdicts.toml: {}: who = {:?}", v.file, v.who));
        }
        if v.why.trim().is_empty() {
            return Err(format!("verdicts.toml: {}: 结论要写原因", v.file));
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
    let mut used = vec![false; verdicts.verdict.len()];
    let mut by_who: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for rec in &recordings {
        let name = rec
            .strip_prefix(corpus)
            .unwrap_or(rec)
            .with_extension("")
            .to_string_lossy()
            .replace('\\', "/");
        let (head, records) = load(rec)?;
        let ours = berth_rec::replay::replay(size_of(&head), &records);
        let theirs = oracle_snaps(&head, &records);
        if ours.len() != theirs.len() {
            return Err(format!(
                "{name}: 检查点数不一样（{} 与 {}）",
                ours.len(),
                theirs.len()
            ));
        }
        for (a, b) in ours.iter().zip(&theirs) {
            let (ta, tb) = (
                to_text(std::slice::from_ref(a)),
                to_text(std::slice::from_ref(b)),
            );
            if ta == tb {
                same += 1;
                continue;
            }
            let hit = verdicts.verdict.iter().position(|v| {
                v.file == name && (v.checkpoints.is_empty() || v.checkpoints.contains(&a.index))
            });
            match hit {
                Some(i) => {
                    used[i] = true;
                    explained += 1;
                    *by_who.entry(verdicts.verdict[i].who.as_str()).or_default() += 1;
                    if verbose {
                        println!(
                            "  已有结论 {name} #{}: {}",
                            a.index, verdicts.verdict[i].why
                        );
                    }
                }
                None => {
                    unexplained += 1;
                    println!(
                        "没有结论的差异 {name} 检查点 {}:\n    {}",
                        a.index,
                        first_difference(&ta, &tb)
                    );
                }
            }
        }
    }
    let stale: Vec<&Verdict> = verdicts
        .verdict
        .iter()
        .zip(&used)
        .filter(|(_, u)| !**u)
        .map(|(v, _)| v)
        .collect();
    for v in &stale {
        println!(
            "结论已经过时（那里不再有差异，删掉它）：{} — {}",
            v.file, v.why
        );
    }
    println!(
        "{} 段录制：{same} 个检查点一致，{explained} 个有结论的差异（{}），{unexplained} 个没有结论的差异，{} 条过时的结论",
        recordings.len(),
        by_who
            .iter()
            .map(|(k, n)| format!("{k} {n}"))
            .collect::<Vec<_>>()
            .join("、"),
        stale.len()
    );
    Ok(unexplained == 0 && stale.is_empty())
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
