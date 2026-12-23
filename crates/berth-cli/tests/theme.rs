//! `berth theme ls` / `import`：导入写进配置目录的 themes/，列表里看得到。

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

fn sample(name: &str) -> String {
    format!(
        "{}/../berth-theme/tests/samples/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}

#[test]
fn import_then_list() {
    let dir = std::env::temp_dir().join(format!("berth-theme-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("config.toml");
    let src = dir.join("Night Owl");
    std::fs::copy(sample("sample-ghostty"), &src).unwrap();

    let o = berth(&config, &["theme", "import", src.to_str().unwrap()]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(dir.join("themes/Night Owl.toml").exists());
    let ls = String::from_utf8(berth(&config, &["theme", "ls"]).stdout).unwrap();
    assert!(ls.contains("Night Owl") && ls.contains("暮色"), "{ls}");
    assert!(
        ls.lines().any(|l| l.starts_with('*') && l.contains("暮色")),
        "{ls}"
    );

    // 再导入一次：名字带 2。
    let o = berth(&config, &["theme", "import", src.to_str().unwrap()]);
    assert!(o.status.success());
    assert!(dir.join("themes/Night Owl 2.toml").exists());

    let o = berth(&config, &["theme", "import", &sample("binary.plist")]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("XML"));
    let _ = std::fs::remove_dir_all(&dir);
}
