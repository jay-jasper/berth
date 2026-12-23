//! 导入别家的主题（spec §5.6）。样例都是自己造的。

use berth_theme::Rgba;
use berth_theme::import::{Format, import, sniff};

fn sample(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/samples/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

#[test]
fn each_format_is_recognised_and_read() {
    for (file, format) in [
        ("sample.itermcolors", Format::ITerm),
        ("sample-ghostty", Format::Ghostty),
        ("sample-base16.yaml", Format::Base16),
        ("sample-warp.yaml", Format::Warp),
        ("sample.toml", Format::Berth),
    ] {
        let bytes = sample(file);
        assert_eq!(sniff(&bytes), Some(format), "{file}");
        let (t, _) = import(&bytes, "fallback").unwrap();
        assert_eq!(t.seeds.background, Rgba::rgb(0x101820), "{file}");
        assert_eq!(t.seeds.text, Rgba::rgb(0xe0e8f0), "{file}");
        if format != Format::Berth {
            assert_eq!(t.terminal.palette.len(), 16, "{file}");
            assert_eq!(t.terminal.background, Some(Rgba::rgb(0x101820)), "{file}");
        }
    }
    let (t, _) = import(&sample("sample-ghostty"), "My Theme").unwrap();
    assert_eq!(t.name, "My Theme");
    assert_eq!(t.seeds.accent, Rgba::rgb(0xffaa00));
}

#[test]
fn ghostty_without_background_uses_default_and_warns() {
    let (t, w) = import(&sample("ghostty-no-bg"), "x").unwrap();
    assert_eq!(t.terminal.palette.len(), 16);
    assert!(w.iter().any(|w| w.contains("background")), "{w:?}");
}

#[test]
fn base16_with_8_colors_fills_the_rest_and_warns() {
    let (t, w) = import(&sample("short-base16.yaml"), "x").unwrap();
    assert_eq!(t.seeds.background, Rgba::rgb(0x101820));
    assert!(!w.is_empty());
}

#[test]
fn binary_plist_says_export_as_xml() {
    let e = import(&sample("binary.plist"), "x").unwrap_err();
    assert!(e.contains("XML"), "{e}");
}

#[test]
fn unknown_bytes_is_an_error() {
    assert_eq!(sniff(b"hello world"), None);
    assert!(import(b"hello world", "x").is_err());
    assert!(import(&[0xff, 0xfe, 0x00], "x").is_err());
}
