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
    for (name, en, builtin, _) in berth_theme::list_themes(dir.as_deref()) {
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
    let (name, path, warnings) = berth_theme::import::install(&bytes, &stem, &dir)
        .map_err(|e| Fail::new(tr!("导入失败：{e}", e = e)))?;
    for w in warnings {
        eprintln!("{}", tr!("提示：{w}", w = w));
    }
    println!(
        "{}",
        tr!(
            "导入为「{name}」：{path}",
            name = name,
            path = path.display()
        )
    );
    Ok(())
}
