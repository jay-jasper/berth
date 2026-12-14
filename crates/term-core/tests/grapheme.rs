//! 字素簇断点：UCD 的一致性测试全过，再加终端里常见的几种。

use term_core::unicode::grapheme::{GraphemeState, step};

/// 把一串码点切成簇。
fn clusters(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut state = GraphemeState::default();
    for c in text.chars() {
        let (boundary, next) = step(state, c);
        state = next;
        if boundary {
            out.push(String::new());
        }
        out.last_mut()
            .expect("the first code point starts a cluster")
            .push(c);
    }
    out
}

#[test]
fn conforms_to_grapheme_break_test() {
    // `÷ 0020 × 0308 ÷ 0020 ÷	# …`：÷ 断、× 不断；开头与结尾的 ÷ 是文字的两端。
    let data = include_str!("data/GraphemeBreakTest.txt");
    let mut cases = 0;
    for (n, line) in data.lines().enumerate() {
        let body = line.split('#').next().unwrap().trim();
        if body.is_empty() {
            continue;
        }
        let mut text = String::new();
        let mut want: Vec<bool> = Vec::new();
        let mut pending = None;
        for token in body.split_whitespace() {
            match token {
                "÷" => pending = Some(true),
                "×" => pending = Some(false),
                hex => {
                    let cp = u32::from_str_radix(hex, 16).unwrap();
                    // 测试里有单独的代理码位（D800）：Rust 的 char 放不下，终端也收不到（解码时就换掉了）。
                    let Some(c) = char::from_u32(cp) else {
                        text.clear();
                        break;
                    };
                    text.push(c);
                    want.push(pending.take().expect("a mark before every code point"));
                }
            }
        }
        if text.is_empty() {
            continue;
        }
        let mut state = GraphemeState::default();
        let got: Vec<bool> = text
            .chars()
            .map(|c| {
                let (boundary, next) = step(state, c);
                state = next;
                boundary
            })
            .collect();
        assert_eq!(got, want, "line {}: {line}", n + 1);
        cases += 1;
    }
    assert!(cases > 800, "only {cases} cases ran");
}

#[test]
fn the_sequences_terminals_meet() {
    let one = |s: &str| assert_eq!(clusters(s).len(), 1, "{s:?} → {:?}", clusters(s));
    one("e\u{301}"); // 组合符号
    one("👨\u{200d}👩\u{200d}👧"); // 家庭：ZWJ 序列
    one("👋\u{1f3fd}"); // 肤色
    one("1\u{fe0f}\u{20e3}"); // 键帽
    one("☀\u{fe0f}"); // VS16
    one("🏳\u{fe0f}\u{200d}🌈"); // 彩虹旗
    one("\u{1100}\u{1161}\u{11a8}"); // 谚文字母 L + V + T
    one("각\u{11a8}"); // 音节 + 终声
    one("क\u{94d}ष"); // 天城文合体辅音（GB9c）
    one("ก\u{e33}"); // 泰文 SARA AM（SpacingMark）
    one("\r\n");
    // 旗帜是一对一对的：三个区域指示符 = 一面旗加一个落单的。
    assert_eq!(clusters("🇨🇳🇺🇸"), ["🇨🇳", "🇺🇸"]);
    assert_eq!(clusters("🇨🇳🇺").len(), 2);
    // ZWJ 后面不是 emoji：断开。emoji 之间没有 ZWJ：断开。
    assert_eq!(clusters("👨\u{200d}a"), ["👨\u{200d}", "a"]);
    assert_eq!(clusters("👨👩").len(), 2);
    // 控制字符前后都断；普通文字一字一簇。
    assert_eq!(clusters("a\u{301}\nb").len(), 3);
    assert_eq!(clusters("abc中文").len(), 5);
    // 落单的组合符号（前面没有东西）自己成一簇。
    assert_eq!(clusters("\u{301}"), ["\u{301}"]);
}

#[test]
fn every_scalar_value_can_follow_any_state() {
    // 不 panic；从几个有代表性的前缀出发喂遍所有码点。
    for prefix in ["", "a", "👨\u{200d}", "🇨", "क\u{94d}", "\u{1100}"] {
        let mut state = GraphemeState::default();
        for c in prefix.chars() {
            state = step(state, c).1;
        }
        for cp in (0..=0x10FFFFu32).filter_map(char::from_u32) {
            let _ = step(state, cp);
        }
    }
}
