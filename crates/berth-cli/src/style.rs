//! `berth style ls` / `import <文件>` / `export <名字> [文件]`（界面重做 spec §5.7）。

use berth_i18n::tr;
use std::path::Path;

use crate::commands::Fail;

pub fn ls() -> Result<(), Fail> {
    let themes = berth_client::config::themes_dir();
    let config = berth_client::config::default_path()
        .and_then(|p| berth_client::config::load(&p).0)
        .unwrap_or_default();
    let (current, _) = berth_theme::resolve(
        &config.appearance,
        themes.as_deref(),
        berth_theme::Os::current(),
    );
    for (name, en, builtin) in berth_theme::style::list_styles(themes.as_deref()) {
        let mark = if name == current.style { '*' } else { ' ' };
        let kind = if builtin {
            tr!("内置")
        } else {
            tr!("导入")
        };
        println!("{mark} {name}  {}  {kind}", en.unwrap_or_default());
    }
    Ok(())
}

/// 文件名：风格名里的字母数字（含中文）留着，其余换成 `-`。
fn file_stem(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    match s.trim_matches('-') {
        "" => "style".into(),
        t => t.chars().take(60).collect(),
    }
}

pub fn import(file: &Path) -> Result<(), Fail> {
    let dir = berth_client::config::styles_dir().ok_or_else(|| Fail::new(tr!("找不到配置目录")))?;
    let meta =
        std::fs::metadata(file).map_err(|e| Fail::new(format!("{}: {e}", file.display())))?;
    if meta.len() > 256 * 1024 {
        return Err(Fail::new(tr!("风格文件超过 256 KiB")));
    }
    let text =
        std::fs::read_to_string(file).map_err(|e| Fail::new(format!("{}: {e}", file.display())))?;
    let style = berth_theme::style::parse_style(&text)
        .map_err(|e| Fail::new(tr!("不是风格文件：{e}", e = e)))?;
    // 和内置风格撞名：改成「名字（我的）」，不然选它时用的是内置的。
    let own = berth_theme::style::own_name(&style.name);
    let renamed = own != style.name;
    let text = berth_theme::style::with_name(&text, &own);
    let style = berth_theme::style::StyleFile { name: own, ..style };
    std::fs::create_dir_all(&dir).map_err(|e| Fail::new(format!("{}: {e}", dir.display())))?;
    let stem = file_stem(&style.name);
    let mut path = dir.join(format!("{stem}.toml"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem}-{n}.toml"));
        n += 1;
    }
    std::fs::write(&path, &text).map_err(|e| Fail::new(format!("{}: {e}", path.display())))?;
    if renamed {
        eprintln!(
            "{}",
            tr!("提示：和内置风格重名，改叫「{name}」", name = style.name)
        );
    }
    println!(
        "{}",
        tr!(
            "导入为「{name}」：{path}",
            name = style.name,
            path = path.display()
        )
    );
    Ok(())
}

pub fn export(name: &str, file: Option<&Path>) -> Result<(), Fail> {
    let themes = berth_client::config::themes_dir();
    let style = berth_theme::style::find_style(name, themes.as_deref())
        .ok_or_else(|| Fail::new(tr!("没有叫「{name}」的风格", name = name)))?;
    // 不套平台调整（macOS 的细线 0.5 之类）：导出的文件在哪个平台打开都一样。
    let mut form = berth_theme::form::glass();
    for (k, v) in &style.values {
        let _ = berth_theme::resolve::apply_key(&mut form, k, v);
    }
    let mut text = berth_theme::style::style_text(
        &style.name,
        style.name_en.as_deref(),
        &form,
        style.theme.as_deref(),
    );
    if let Some(p) = &style.pairs_with {
        text = text.replacen(
            '\n',
            &format!("\npairs_with = {}\n", toml::Value::String(p.clone())),
            1,
        );
    }
    match file {
        Some(f) => {
            std::fs::write(f, text).map_err(|e| Fail::new(format!("{}: {e}", f.display())))?
        }
        None => print!("{text}"),
    }
    Ok(())
}
