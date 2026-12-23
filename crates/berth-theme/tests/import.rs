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

#[test]
fn berth_theme_files_with_a_palette_import_as_berth() {
    let nord = std::fs::read(format!("{}/themes/nord.toml", env!("CARGO_MANIFEST_DIR"))).unwrap();
    assert_eq!(sniff(&nord), Some(Format::Berth));
    let (t, w) = import(&nord, "x").unwrap();
    assert_eq!(t.name, "Nord");
    assert!(w.is_empty(), "{w:?}");
}

#[test]
fn hostile_inputs_do_not_panic() {
    assert!(
        import(
            b"scheme: \"x\"\nbase0FF: \"111111\"\nbase00: \"000000\"\n",
            "x"
        )
        .is_ok()
    );
    let plist = b"<plist><dict><key>Background Color</key><dict><key>Red Component</key></real><real>1</real></dict></dict></plist>";
    let _ = import(plist, "x");
    // 很多没有 dict 的 key：要快。
    let mut many = String::from("<plist><dict>");
    for _ in 0..60_000 {
        many.push_str("<key>a</key>");
    }
    many.push_str("</dict></plist>");
    let start = std::time::Instant::now();
    let _ = import(many.as_bytes(), "x");
    assert!(
        start.elapsed() < std::time::Duration::from_secs(2),
        "{:?}",
        start.elapsed()
    );
}

#[test]
fn nested_base16_palette_and_comments() {
    let text = "system: \"base16\"\nname: 'Nested'\nvariant: \"dark\"\npalette:\n  base00: \"#101820\" # background\n  base05: \"#e0e8f0\"\n  base08: \"#ff0000\"\n";
    let (t, _) = import(text.as_bytes(), "x").unwrap();
    assert_eq!(t.seeds.background, Rgba::rgb(0x101820));
    assert_eq!(t.seeds.text, Rgba::rgb(0xe0e8f0));
    assert_eq!(t.name, "Nested");
}

#[test]
fn install_writes_into_the_folder_and_avoids_clashes() {
    let dir = std::env::temp_dir().join(format!("berth-install-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let bytes = sample("sample-ghostty");
    let (name, path, _) = berth_theme::import::install(&bytes, "Night Owl", &dir).unwrap();
    assert_eq!(name, "Night Owl");
    assert!(path.exists() && path.parent() == Some(dir.as_path()));
    let (name2, path2, _) = berth_theme::import::install(&bytes, "Night Owl", &dir).unwrap();
    assert_eq!(name2, "Night Owl 2");
    assert_ne!(path, path2);
    // 名字里的路径分隔符不会跑出这个目录。
    let (_, p3, _) = berth_theme::import::install(&bytes, "../../evil", &dir).unwrap();
    assert_eq!(p3.parent(), Some(dir.as_path()));
    assert!(berth_theme::import::install(b"nope", "x", &dir).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
