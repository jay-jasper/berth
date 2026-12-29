//! `berth style ls` / `import` / `export`（界面重做 spec §5.7）：导入写进配置目录的 styles/，列表里看得到；导出的能读回。

use std::process::Command;

fn berth(config: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_berth"))
        .args(args)
        .env("BERTH_CONFIG", config)
        .env("BERTH_LANG", "zh")
        .env("BERTH_NO_AUTOSTART", "1")
        .output()
        .unwrap()
}

fn fresh(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("berth-style-cli-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn import_then_list() {
    let dir = fresh("import");
    let config = dir.join("config.toml");
    let src = dir.join("calm.toml");
    std::fs::write(&src, "name = \"安静\"\n[shape]\nradius = 4\n").unwrap();
    let o = berth(&config, &["style", "import", src.to_str().unwrap()]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(dir.join("styles").read_dir().unwrap().count() == 1);
    let ls = String::from_utf8(berth(&config, &["style", "ls"]).stdout).unwrap();
    assert!(ls.contains("安静") && ls.contains("玻璃"), "{ls}");
    assert!(
        ls.lines().any(|l| l.starts_with('*') && l.contains("水滴")),
        "{ls}"
    );
}

#[test]
fn export_reads_back() {
    let dir = fresh("export");
    let config = dir.join("config.toml");
    let out = dir.join("out.toml");
    let o = berth(&config, &["style", "export", "水墨", out.to_str().unwrap()]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let s = berth_theme::style::parse_style(&std::fs::read_to_string(&out).unwrap()).unwrap();
    assert_eq!(s.name, "水墨");
    assert!(s.values.iter().any(|(k, _)| k == "window.background"));
}

#[test]
fn bad_file_is_refused() {
    let dir = fresh("bad");
    let config = dir.join("config.toml");
    let src = dir.join("bad.toml");
    std::fs::write(&src, "radius = = 3").unwrap();
    let o = berth(&config, &["style", "import", src.to_str().unwrap()]);
    assert!(!o.status.success());
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("风格文件"),
        "{o:?}"
    );
}

/// 和内置风格撞名：导入时改叫「名字（我的）」，列表里看得到、选得到。
#[test]
fn a_colliding_name_is_renamed() {
    let dir = fresh("collide");
    let config = dir.join("config.toml");
    let src = dir.join("g.toml");
    std::fs::write(&src, "name = \"玻璃\"\n[shape]\nradius = 2\n").unwrap();
    let o = berth(&config, &["style", "import", src.to_str().unwrap()]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let ls = String::from_utf8(berth(&config, &["style", "ls"]).stdout).unwrap();
    assert!(ls.contains("玻璃（我的）"), "{ls}");
}
