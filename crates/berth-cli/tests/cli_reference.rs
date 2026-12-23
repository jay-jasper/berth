//! 给用户看的命令行参考（docs/user/{zh,en}/cli.md）由 `--help` 生成，和代码不能对不上。
//! 改了命令或说明之后：`BERTH_UPDATE_DOCS=1 cargo test -p berth-cli --test cli_reference`。

mod common;

use std::path::Path;
use std::process::Command;

use common::*;

fn help(p: &berth_client::paths::Paths, lang: &str, words: &[String]) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_berth"))
        .args(words)
        .arg("--help")
        .envs(envs(p))
        .env("BERTH_LANG", lang)
        .env("BERTH_NO_AUTOSTART", "1")
        // 文档里不要颜色转义。
        .env_remove("CLICOLOR_FORCE")
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    assert!(o.status.success(), "{words:?}");
    // Windows 上 clap 用 argv[0] 的文件名（berth.exe）。
    String::from_utf8(o.stdout)
        .unwrap()
        .replace("berth.exe", "berth")
}

/// `Commands:` 下面列的子命令（不算 help）。
fn subcommands(text: &str) -> Vec<String> {
    text.lines()
        .skip_while(|l| !l.ends_with("Commands:"))
        .skip(1)
        .take_while(|l| l.starts_with("  "))
        .filter_map(|l| l.split_whitespace().next())
        .filter(|w| *w != "help")
        .map(str::to_string)
        .collect()
}

fn walk(p: &berth_client::paths::Paths, lang: &str, words: Vec<String>, out: &mut String) {
    let text = help(p, lang, &words);
    let title = std::iter::once("berth".to_string())
        .chain(words.iter().cloned())
        .collect::<Vec<_>>()
        .join(" ");
    out.push_str(&format!(
        "\n## `{title}`\n\n```text\n{}\n```\n",
        text.trim_end()
    ));
    for sub in subcommands(&text) {
        let mut next = words.clone();
        next.push(sub);
        walk(p, lang, next, out);
    }
}

#[test]
fn cli_reference_is_current() {
    let p = paths("cliref");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/user");
    for (lang, head) in [
        (
            "zh",
            "# 命令行参考\n\n由 `berth --help` 生成，不要手改（见 crates/berth-cli/tests/cli_reference.rs）。\n",
        ),
        (
            "en",
            "# Command-line reference\n\nGenerated from `berth --help`; do not edit by hand (see crates/berth-cli/tests/cli_reference.rs).\n",
        ),
    ] {
        let mut doc = head.to_string();
        walk(&p, lang, Vec::new(), &mut doc);
        let file = root.join(lang).join("cli.md");
        if std::env::var_os("BERTH_UPDATE_DOCS").is_some() {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, &doc).unwrap();
        } else {
            let old = std::fs::read_to_string(&file)
                .unwrap_or_default()
                .replace("\r\n", "\n");
            assert!(
                old == doc,
                "{} is out of date: BERTH_UPDATE_DOCS=1 cargo test -p berth-cli --test cli_reference",
                file.display()
            );
        }
    }
    let _ = std::fs::remove_dir_all(p.run_dir.parent().unwrap());
}
