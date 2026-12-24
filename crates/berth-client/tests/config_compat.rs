//! 旧版本的配置文件（tests/fixtures/config/<版本>.toml）：新代码读它不出警告（C3：升级不能让用户的配置突然报错）。

#[test]
fn every_released_config_still_parses_cleanly() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/config");
    let mut seen = 0;
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let text = std::fs::read_to_string(e.path()).unwrap();
        let (c, w) = berth_client::config::parse(&text);
        assert!(c.is_some(), "{}: unreadable", e.path().display());
        assert!(w.is_empty(), "{}: {w:?}", e.path().display());
        seen += 1;
    }
    assert!(seen >= 1);
}
