use term_core::width::{is_wide, is_zero_width};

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
