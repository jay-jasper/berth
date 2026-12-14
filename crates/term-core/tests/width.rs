use term_core::width::{char_width, is_wide, is_zero_width};

#[test]
fn cjk_and_fullwidth_are_wide() {
    assert!(is_wide('中'));
    assert!(is_wide('한'));
    assert!(is_wide('Ａ'));
}

#[test]
fn common_emoji_are_wide() {
    for c in ['😀', '🚀', '✅', '⭐', '⌛', '❌', '⚡', '🧪', '🪄'] {
        assert!(is_wide(c), "{c} U+{:04X}", c as u32);
    }
}

#[test]
fn ascii_latin_and_text_symbols_are_narrow() {
    for c in ['a', 'é', '─', '➜', '✔', '✗', '❤', '☀', '→'] {
        assert!(!is_wide(c), "{c} U+{:04X}", c as u32);
    }
}

#[test]
fn combining_marks_are_zero_width() {
    for c in ['\u{0301}', '\u{200B}', '\u{200D}', '\u{FE0F}', '\u{0E34}'] {
        assert!(is_zero_width(c), "U+{:04X}", c as u32);
    }
    assert!(!is_zero_width('a'));
    assert!(!is_zero_width('ก'));
}

#[test]
fn hangul_medial_and_final_jamo_are_zero_width() {
    assert!(is_wide('\u{1112}'));
    assert!(is_zero_width('\u{1161}'));
    assert!(is_zero_width('\u{11AB}'));
}

#[test]
fn zero_width_takes_precedence_over_wide_ranges() {
    assert!(is_zero_width('\u{3099}'));
    assert!(!is_wide('\u{3099}'));
    assert!(!is_wide('\u{302A}'));
}

// ---- 表由 UCD 生成之后（S4a 计划 5）----

#[test]
fn widths_by_category() {
    let cases: &[(char, u8, &str)] = &[
        ('a', 1, "ASCII"),
        ('\u{00AD}', 1, "soft hyphen takes a cell"),
        ('é', 1, "Latin-1"),
        ('\u{0301}', 0, "combining acute (Mn)"),
        ('\u{0488}', 0, "enclosing mark (Me)"),
        (
            '\u{0600}',
            1,
            "Arabic number sign: a format character drawn before digits",
        ),
        ('\u{0903}', 1, "spacing combining mark (Mc)"),
        ('\u{1160}', 0, "Hangul medial filler"),
        ('\u{D7B0}', 0, "Hangul medial, extended-B"),
        ('\u{200B}', 0, "zero width space"),
        ('\u{200D}', 0, "ZWJ"),
        ('\u{2028}', 1, "line separator (as glibc)"),
        (
            '\u{FFF9}',
            1,
            "interlinear annotation anchor: a format character that is not ignorable",
        ),
        ('\u{3164}', 0, "Hangul filler: default ignorable"),
        ('\u{FFA0}', 0, "halfwidth Hangul filler: default ignorable"),
        ('\u{E0001}', 0, "language tag"),
        ('\u{E0FFF}', 0, "unassigned, default ignorable"),
        ('\u{16D63}', 1, "Kirat Rai vowel sign: GCB=V outside Hangul"),
        ('\u{FE0E}', 0, "VS15"),
        ('\u{FE0F}', 0, "VS16"),
        ('\u{E0100}', 0, "ideographic variation selector"),
        (
            '\u{1F3FB}',
            2,
            "skin tone modifier stands alone as an emoji",
        ),
        ('中', 2, "CJK unified"),
        ('\u{3400}', 2, "CJK extension A"),
        ('\u{20000}', 2, "CJK extension B"),
        (
            '\u{2A6E0}',
            2,
            "unassigned, inside the CJK planes: still wide",
        ),
        ('한', 2, "Hangul syllable"),
        ('\u{115F}', 2, "Hangul choseong filler"),
        ('Ａ', 2, "fullwidth Latin"),
        ('ｱ', 1, "halfwidth katakana"),
        ('\u{3000}', 2, "ideographic space"),
        ('\u{17000}', 2, "Tangut"),
        ('😀', 2, "emoji, supplementary plane"),
        ('⌚', 2, "emoji, BMP, emoji presentation"),
        ('☀', 1, "emoji, BMP, text presentation"),
        (
            '\u{1F321}',
            1,
            "emoji with text presentation by default (thermometer)",
        ),
        ('\u{1F1E6}', 1, "regional indicator, alone"),
        ('§', 1, "East Asian ambiguous: narrow"),
        ('─', 1, "box drawing: ambiguous, narrow"),
        ('\u{E000}', 1, "private use"),
        ('\u{10FFFF}', 1, "noncharacter"),
    ];
    for (c, want, what) in cases {
        assert_eq!(char_width(*c), *want, "U+{:04X} {what}", *c as u32);
    }
}

#[test]
fn every_scalar_value_has_a_width() {
    // 不 panic，结果只有 0 / 1 / 2，且三个函数说法一致。
    let mut counts = [0u32; 3];
    for cp in 0..=0x10FFFFu32 {
        let Some(c) = char::from_u32(cp) else {
            continue;
        };
        let w = char_width(c);
        counts[usize::from(w)] += 1;
        assert_eq!(is_zero_width(c), w == 0);
        assert_eq!(is_wide(c), w == 2);
    }
    // 量级对得上（换 Unicode 版本时数字会变一点，量级不会）。
    // 零宽的里面有三千多个是「默认可忽略」的未分配码位（E0000 平面）。
    assert!((4_000..8_000).contains(&counts[0]), "{counts:?}");
    assert!((150_000..250_000).contains(&counts[2]), "{counts:?}");
}
