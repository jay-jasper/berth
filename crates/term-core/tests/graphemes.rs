//! 模式 2027（按字素簇算宽度，terminal-unicode-core）。关着时每个码点各算各的（ADR-0017）。

use term_core::attach::{attach_sequence, detach_sequence};
use term_core::{CellWidth, TermEngine, Terminal};

const ON: &str = "\x1b[?2027h";

fn term(cols: u16, rows: u16, s: &str) -> Terminal {
    let mut t = Terminal::new(cols, rows);
    t.feed(s.as_bytes(), &mut Vec::new());
    t
}

fn ask(t: &mut Terminal, s: &str) -> String {
    t.feed(s.as_bytes(), &mut Vec::new());
    String::from_utf8(t.take_replies()).unwrap()
}

/// 第 y 行每个簇的 (起始列, 文字, 占几格)，不含空白格。
fn cells(t: &Terminal, y: u16) -> Vec<(u16, String, u8)> {
    let g = t.snapshot();
    (0..g.cols)
        .filter_map(|x| {
            let c = g.cell(x, y);
            let width = match c.width() {
                CellWidth::WideTail => return None,
                CellWidth::WideHead => 2,
                CellWidth::Narrow => 1,
            };
            (!matches!(c.text(), "" | " ")).then(|| (x, c.text().to_string(), width))
        })
        .collect()
}

/// (占的格数之和, 簇数, 光标列)。
type Measure = (u16, usize, u16);

/// 同一串字在 2027 关 / 开时各量一次。
fn measure(text: &str) -> [Measure; 2] {
    [false, true].map(|on| {
        let t = term(40, 2, &format!("{}{text}", if on { ON } else { "" }));
        let row = cells(&t, 0);
        let width = row.iter().map(|(_, _, w)| u16::from(*w)).sum();
        (width, row.len(), t.cursor().0)
    })
}

#[test]
fn clusters_take_one_position_only_when_the_mode_is_on() {
    // (文字, 关: (格数, 簇数, 光标), 开: 同)
    let cases: &[(&str, Measure, Measure, &str)] = &[
        (
            "👨\u{200d}👩\u{200d}👧",
            (6, 3, 6),
            (2, 1, 2),
            "family: a ZWJ sequence",
        ),
        (
            "🇨🇳",
            (2, 2, 2),
            (2, 1, 2),
            "flag: a pair of regional indicators",
        ),
        ("🇨🇳🇺", (3, 3, 3), (3, 2, 3), "a flag and a lone indicator"),
        (
            "☀\u{fe0f}",
            (1, 1, 1),
            (2, 1, 2),
            "VS16 widens a text-presentation emoji",
        ),
        (
            "⌚\u{fe0e}",
            (2, 1, 2),
            (2, 1, 2),
            "VS15 does not change the width",
        ),
        ("☀\u{fe0e}", (1, 1, 1), (1, 1, 1), "VS15 on a narrow base"),
        (
            "a\u{fe0f}",
            (1, 1, 1),
            (1, 1, 1),
            "VS16 after a letter is not an emoji sequence",
        ),
        ("👋\u{1f3fd}", (4, 2, 4), (2, 1, 2), "skin tone modifier"),
        (
            "☝\u{1f3fd}",
            (3, 2, 3),
            (2, 1, 2),
            "a modifier widens a narrow base",
        ),
        ("1\u{fe0f}\u{20e3}", (1, 1, 1), (2, 1, 2), "keycap"),
        ("e\u{301}", (1, 1, 1), (1, 1, 1), "combining mark"),
        (
            "\u{1100}\u{1161}\u{11a8}",
            (2, 1, 2),
            (2, 1, 2),
            "Hangul jamo L V T",
        ),
        ("क\u{94d}ष", (2, 2, 2), (1, 1, 1), "Devanagari conjunct"),
        ("中a", (3, 2, 3), (3, 2, 3), "ordinary text is unchanged"),
    ];
    for (text, off, on, what) in cases {
        assert_eq!(measure(text), [*off, *on], "{what}: {text:?}");
    }
}

#[test]
fn the_whole_cluster_lives_in_its_cell() {
    let t = term(10, 1, &format!("{ON}a👨\u{200d}👩\u{200d}👧b"));
    assert_eq!(
        cells(&t, 0),
        [
            (0, "a".to_string(), 1),
            (1, "👨\u{200d}👩\u{200d}👧".to_string(), 2),
            (3, "b".to_string(), 1)
        ]
    );
}

#[test]
fn widening_at_the_right_edge_moves_the_cluster_to_the_next_line() {
    // 5 列：☀ 落在最后一列；VS16 让它变宽、放不下，整个搬到下一行行首（和写一个放不下的宽字符一样）。
    let t = term(5, 3, &format!("{ON}abcd☀\u{fe0f}x"));
    assert_eq!(cells(&t, 0).len(), 4);
    assert_eq!(
        cells(&t, 1),
        [(0, "☀\u{fe0f}".to_string(), 2), (2, "x".to_string(), 1)]
    );
    assert_eq!(t.cursor(), (3, 1));
    // 倒数第二列：就地变宽，占满行尾，下一个字折行。
    let t = term(5, 3, &format!("{ON}abc☀\u{fe0f}x"));
    assert_eq!(cells(&t, 0)[3], (3, "☀\u{fe0f}".to_string(), 2));
    assert_eq!(cells(&t, 1), [(0, "x".to_string(), 1)]);
    // 没开自动换行：放不下就保持窄，光标留在最后一列。
    let t = term(5, 3, &format!("{ON}\x1b[?7labcd☀\u{fe0f}"));
    assert_eq!(cells(&t, 0)[4], (4, "☀\u{fe0f}".to_string(), 1));
    assert_eq!(t.cursor(), (4, 0));
    // 在最后一行的最后一列：搬到下一行时屏幕上滚一行。
    let t = term(3, 2, &format!("{ON}\r\nab☀\u{fe0f}"));
    assert_eq!(
        cells(&t, 0),
        [(0, "a".to_string(), 1), (1, "b".to_string(), 1)]
    );
    assert_eq!(cells(&t, 1), [(0, "☀\u{fe0f}".to_string(), 2)]);
}

#[test]
fn widening_overwrites_or_pushes_the_next_cell() {
    // 覆盖：☀ 写在 'a' 上，VS16 让它盖掉 'b'。
    let t = term(6, 1, &format!("{ON}abc\r☀\u{fe0f}"));
    assert_eq!(
        cells(&t, 0),
        [(0, "☀\u{fe0f}".to_string(), 2), (2, "c".to_string(), 1)]
    );
    // 插入模式：后面的内容被推开。
    let t = term(6, 1, &format!("{ON}abc\r\x1b[4h☀\u{fe0f}"));
    assert_eq!(
        cells(&t, 0),
        [
            (0, "☀\u{fe0f}".to_string(), 2),
            (2, "a".to_string(), 1),
            (3, "b".to_string(), 1),
            (4, "c".to_string(), 1)
        ]
    );
    // 右边是一个宽字符：整个清掉，不留半个。
    let t = term(6, 1, &format!("{ON}a中\r☀\u{fe0f}"));
    assert_eq!(cells(&t, 0), [(0, "☀\u{fe0f}".to_string(), 2)]);
}

#[test]
fn a_cluster_only_continues_right_after_it_was_written() {
    // ZWJ 之后隔了一次光标移动：后面的 emoji 是新的一簇，写在光标处。
    let t = term(12, 1, &format!("{ON}👨\u{200d}\x1b[2C👩"));
    assert_eq!(
        cells(&t, 0),
        [(0, "👨\u{200d}".to_string(), 2), (4, "👩".to_string(), 2)]
    );
    // 隔了一个 SGR 也算断开（任何转义序列都让簇作废）。
    let t = term(12, 1, &format!("{ON}🇨\x1b[1m🇳"));
    assert_eq!(cells(&t, 0).len(), 2);
    // 作废之后才到的组合符号：按默认规则并进光标前面那一格。
    let t = term(12, 1, &format!("{ON}e\x1b[m\u{301}"));
    assert_eq!(cells(&t, 0), [(0, "e\u{301}".to_string(), 1)]);
    // 前面什么都没有的组合符号、ZWJ、VS16：不崩，光标不动。
    let t = term(12, 1, &format!("{ON}\u{301}\u{200d}\u{fe0f}"));
    assert_eq!((cells(&t, 0).len(), t.cursor()), (0, (0, 0)));
    // 中途关掉模式：之后回到按码点算。
    let t = term(12, 1, &format!("{ON}👨\u{200d}\x1b[?2027l👩"));
    assert_eq!(cells(&t, 0).len(), 2);
}

#[test]
fn the_mode_reports_saves_and_resets() {
    let mut t = Terminal::new(10, 2);
    assert_eq!(ask(&mut t, "\x1b[?2027$p"), "\x1b[?2027;2$y");
    assert_eq!(ask(&mut t, "\x1b[?2027h\x1b[?2027$p"), "\x1b[?2027;1$y");
    assert!(t.modes().grapheme_clusters);
    // 两个屏共用。
    assert_eq!(ask(&mut t, "\x1b[?1049h\x1b[?2027$p"), "\x1b[?2027;1$y");
    assert_eq!(ask(&mut t, "\x1b[?1049l\x1b[?2027$p"), "\x1b[?2027;1$y");
    // XTSAVE / XTRESTORE。
    assert_eq!(
        ask(&mut t, "\x1b[?2027s\x1b[?2027l\x1b[?2027r\x1b[?2027$p"),
        "\x1b[?2027;1$y"
    );
    // 软复位与全复位都关掉它（terminal-unicode-core）。
    assert_eq!(ask(&mut t, "\x1b[!p\x1b[?2027$p"), "\x1b[?2027;2$y");
    assert_eq!(
        ask(&mut t, "\x1b[?2027h\x1bc\x1b[?2027$p"),
        "\x1b[?2027;2$y"
    );
}

#[test]
fn attach_replays_the_mode_and_detach_turns_it_off() {
    let a = term(10, 2, &format!("{ON}☀\u{fe0f}"));
    let seq = String::from_utf8(attach_sequence(&a)).unwrap();
    assert!(seq.contains("\x1b[?2027h"), "{seq:?}");
    // 接上去的那个终端（也认这个模式）画面一样。
    let mut b = Terminal::new(10, 2);
    b.feed(seq.as_bytes(), &mut Vec::new());
    assert!(b.modes().grapheme_clusters);
    b.feed(&detach_sequence(&a.modes(), 10), &mut Vec::new());
    assert!(!b.modes().grapheme_clusters);
    // 没开时明说关掉（外层终端的默认值不一定是关）。
    let plain = String::from_utf8(attach_sequence(&term(10, 2, "x"))).unwrap();
    assert!(!plain.contains("2027h") && plain.contains("\x1b[?2027l"));
}

/// 每行的文字（去掉行尾空白）。
fn lines(t: &Terminal) -> Vec<String> {
    (0..t.size().1)
        .map(|y| t.row_text(y).trim_end().to_string())
        .collect()
}

#[test]
fn attach_sets_the_mode_before_repainting() {
    // 终审 I-A1：模式开着的 pane，行尾附近有一个 ZWJ 序列。重画必须在外层终端已经按簇算之后进行，
    // 否则序列按码点摊开、折行、把屏幕顶上去。
    let a = term(10, 3, &format!("{ON}TOP\x1b[3;9H👨\u{200d}👩\u{200d}👧"));
    let seq = attach_sequence(&a);
    let mut b = Terminal::new(10, 3);
    b.feed(&seq, &mut Vec::new());
    assert_eq!(lines(&b), lines(&a));
    assert_eq!(cells(&b, 2), cells(&a, 2));
    assert_eq!(b.cursor(), a.cursor());
    // 外层终端不认这个模式（这里把那一条从序列里拿掉来模拟）：行尾会画乱，但不许滚屏——第一行还在。
    let text = String::from_utf8(seq).unwrap().replace("\x1b[?2027h", "");
    let mut c = Terminal::new(10, 3);
    c.feed(text.as_bytes(), &mut Vec::new());
    assert_eq!(lines(&c)[0], "TOP");
    // pane 里模式关着、外层终端默认开着（有的终端如此）：attach 明说关掉。
    let off = term(10, 3, "x");
    let mut d = Terminal::new(10, 3);
    d.feed(ON.as_bytes(), &mut Vec::new());
    d.feed(&attach_sequence(&off), &mut Vec::new());
    assert!(!d.modes().grapheme_clusters);
    // 重画期间关掉的自动换行，画完恢复成 pane 的状态。
    assert!(!b.modes().autowrap_off);
    let nowrap = term(10, 3, "\x1b[?7lx");
    let mut e = Terminal::new(10, 3);
    e.feed(&attach_sequence(&nowrap), &mut Vec::new());
    assert!(e.modes().autowrap_off);
}

#[test]
fn rep_does_not_build_clusters() {
    // 终审：重复出来的字各是各的，后面的码点也不并进最后一个。
    let t = term(12, 1, &format!("{ON}🇨\x1b[2b"));
    assert_eq!(cells(&t, 0).len(), 3);
    assert!(
        cells(&t, 0)
            .iter()
            .all(|(_, text, w)| text == "🇨" && *w == 1)
    );
    let t = term(12, 1, &format!("{ON}☀\x1b[1b\u{fe0f}"));
    let row = cells(&t, 0);
    assert_eq!((row[0].2, row[1].2), (1, 1));
}

/// 每一行：宽字符的头后面一定是尾，尾前面一定是头；光标在屏幕里。
fn check_invariants(t: &Terminal, what: &str) {
    let g = t.snapshot();
    for y in 0..g.rows {
        let mut x = 0;
        while x < g.cols {
            match g.cell(x, y).width() {
                CellWidth::Narrow => x += 1,
                CellWidth::WideHead => {
                    assert!(
                        x + 1 < g.cols,
                        "{what}: wide head in the last column ({x}, {y})"
                    );
                    assert_eq!(
                        g.cell(x + 1, y).width(),
                        CellWidth::WideTail,
                        "{what}: head without tail at ({x}, {y})"
                    );
                    x += 2;
                }
                CellWidth::WideTail => panic!("{what}: tail without head at ({x}, {y})"),
            }
        }
    }
    let (x, y) = t.cursor();
    assert!(x < g.cols && y < g.rows, "{what}: cursor ({x}, {y})");
}

#[test]
fn random_sequences_keep_the_grid_well_formed() {
    // 固定种子的线性同余：码点池里是簇的各种零件，夹着光标移动、擦除、模式开关。
    const POOL: &[&str] = &[
        "a",
        "中",
        "☀",
        "⌚",
        "👨",
        "👩",
        "👧",
        "🇨",
        "🇳",
        "🇺",
        "\u{200d}",
        "\u{fe0f}",
        "\u{fe0e}",
        "\u{301}",
        "\u{1f3fd}",
        "\u{20e3}",
        "1",
        "\u{1100}",
        "\u{1161}",
        "\u{11a8}",
        "क",
        "\u{94d}",
        "\u{600}",
        "\r",
        "\n",
        "\x08",
        "\t",
        "\x1b[C",
        "\x1b[D",
        "\x1b[A",
        "\x1b[K",
        "\x1b[@",
        "\x1b[P",
        "\x1b[4h",
        "\x1b[4l",
        "\x1b[?7l",
        "\x1b[?7h",
        "\x1b[?2027h",
        "\x1b[?2027l",
        "\x1b[?1049h",
        "\x1b[?1049l",
        "\x1b[H",
        "\x1b[2J",
        "\x1b[L",
        "\x1b[M",
    ];
    let mut seed = 0x5eed_2027_u64;
    let mut next = move || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize
    };
    for (cols, rows) in [(1, 1), (2, 2), (3, 2), (5, 3), (10, 4)] {
        for round in 0..200 {
            let mut t = Terminal::new(cols, rows);
            // 多数时候一开始就开着模式。
            if round % 4 != 0 {
                t.feed(ON.as_bytes(), &mut Vec::new());
            }
            let mut fed = String::new();
            for _ in 0..40 {
                let piece = POOL[next() % POOL.len()];
                fed.push_str(piece);
                t.feed(piece.as_bytes(), &mut Vec::new());
                check_invariants(&t, &format!("{cols}x{rows} after {fed:?}"));
            }
            // 改尺寸之后也成立。
            t.resize((cols % 7) + 1, rows);
            check_invariants(&t, &format!("{cols}x{rows} resized after {fed:?}"));
        }
    }
}
