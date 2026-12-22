//! 界面语言：BERTH_LANG=en 时说英文，zh 时说中文；配置的 `[app] language` 也算。

mod common;

use std::process::Command;

use common::*;

fn status(p: &berth_client::paths::Paths, lang: Option<&str>) -> String {
    let mut c = Command::new(env!("CARGO_BIN_EXE_berth"));
    c.args(["daemon", "status"])
        .envs(envs(p))
        .env("BERTH_NO_AUTOSTART", "1");
    match lang {
        Some(l) => c.env("BERTH_LANG", l),
        None => c.env_remove("BERTH_LANG"),
    };
    let o = c.output().unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
}

#[test]
fn messages_follow_the_language() {
    let p = paths("lang");
    assert!(status(&p, Some("en")).contains("berthd is not running"));
    assert!(status(&p, Some("zh")).contains("berthd 未在运行"));
    // 配置文件里指定的优先于环境。
    std::fs::create_dir_all(&p.data_dir).unwrap();
    std::fs::write(p.data_dir.join("config.toml"), "[app]\nlanguage = \"en\"\n").unwrap();
    assert!(status(&p, Some("zh")).contains("berthd is not running"));
    let _ = std::fs::remove_dir_all(p.run_dir.parent().unwrap());
}
