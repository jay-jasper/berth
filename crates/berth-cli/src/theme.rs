//! `berth theme ls` / `berth theme import <文件>`（界面改版 spec §5.6）。

use berth_i18n::tr;
use std::path::Path;

use crate::commands::Fail;

pub fn ls() -> Result<(), Fail> {
    let dir = berth_client::config::themes_dir();
    let config = berth_client::config::default_path()
        .and_then(|p| berth_client::config::load(&p).0)
        .unwrap_or_default();
    let (current, _) = berth_theme::resolve(
        &config.appearance,
        dir.as_deref(),
        berth_theme::Os::current(),
    );
    for (name, en, builtin) in berth_theme::list_themes(dir.as_deref()) {
        let mark = if name == current.theme.name { '*' } else { ' ' };
        let kind = if builtin {
            tr!("内置")
        } else {
            tr!("导入")
        };
        println!("{mark} {name}  {}  {kind}", en.unwrap_or_default());
    }
    Ok(())
}

/// 文件名里不能有的字符换成 `-`。
fn file_name(name: &str) -> String {
    let n: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '-'
            } else {
                c
            }
        })
        .collect();
    let n = n.trim().trim_matches('.').to_string();
    if n.is_empty() { "theme".into() } else { n }
}

pub fn import(file: &Path) -> Result<(), Fail> {
    let dir = berth_client::config::themes_dir().ok_or_else(|| Fail::new(tr!("找不到配置目录")))?;
    let meta =
        std::fs::metadata(file).map_err(|e| Fail::new(format!("{}: {e}", file.display())))?;
    if meta.len() > 1024 * 1024 {
        return Err(Fail::new(tr!("主题文件超过 1 MiB")));
    }
    let bytes = std::fs::read(file).map_err(|e| Fail::new(format!("{}: {e}", file.display())))?;
    let stem = file
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (mut theme, warnings) = berth_theme::import::import(&bytes, &stem)
        .map_err(|e| Fail::new(tr!("导入失败：{e}", e = e)))?;
    std::fs::create_dir_all(&dir).map_err(|e| Fail::new(format!("{}: {e}", dir.display())))?;
    // 重名（文件或主题名）加 2、3……，主题名跟着改，免得两个叫同一个名字。
    let taken: Vec<String> = berth_theme::list_themes(Some(&dir))
        .into_iter()
        .map(|t| t.0)
        .collect();
    let base = theme.name.clone();
    let mut n = 1;
    let path = loop {
        let name = if n == 1 {
            base.clone()
        } else {
            format!("{base} {n}")
        };
        let path = dir.join(format!("{}.toml", file_name(&name)));
        if !path.exists() && !taken.contains(&name) {
            theme.name = name;
            break path;
        }
        n += 1;
    };
    std::fs::write(&path, theme.to_toml())
        .map_err(|e| Fail::new(format!("{}: {e}", path.display())))?;
    for w in warnings {
        eprintln!("{}", tr!("提示：{w}", w = w));
    }
    println!(
        "{}",
        tr!(
            "导入为「{name}」：{path}",
            name = theme.name,
            path = path.display()
        )
    );
    Ok(())
}
