//! 窗口里点出来的小状态，下次打开照旧（界面重做审查后补）：侧栏任务行改过的颜色、收起了侧栏的窗口。
//! 存在数据目录的 `ui-state.toml`；读不了就当没有。

use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UiState {
    /// pane → 行颜色（0–5）。
    pub row_colors: Vec<(String, u8)>,
    /// 收起了侧栏的窗口。
    pub sidebar_hidden: Vec<u64>,
    /// 拖过的右栏宽度（点）；没拖过用风格的。
    pub rail_width: Option<u32>,
    /// 命令面板里最近执行过的条目 id（最新的在前）。
    pub palette_recent: Vec<String>,
}

pub fn load(path: &Path) -> UiState {
    let Ok(text) = std::fs::read_to_string(path) else {
        return UiState::default();
    };
    let Ok(t) = text.parse::<toml::Table>() else {
        return UiState::default();
    };
    let row_colors = t
        .get("row_colors")
        .and_then(|v| v.as_table())
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| Some((k.clone(), (v.as_integer()?.clamp(0, 5)) as u8)))
                .collect()
        })
        .unwrap_or_default();
    let sidebar_hidden = t
        .get("sidebar_hidden")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_integer().map(|n| n as u64))
                .collect()
        })
        .unwrap_or_default();
    let rail_width = t
        .get("rail_width")
        .and_then(|v| v.as_integer())
        .map(|n| n.clamp(220, 720) as u32);
    let palette_recent = t
        .get("palette_recent")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .take(20)
                .collect()
        })
        .unwrap_or_default();
    UiState {
        row_colors,
        sidebar_hidden,
        rail_width,
        palette_recent,
    }
}

/// 写下去（先写旁边再改名）。
pub fn save(path: &Path, s: &UiState) -> Result<(), String> {
    let mut t = toml::Table::new();
    let mut colors = toml::Table::new();
    for (pane, c) in &s.row_colors {
        colors.insert(pane.clone(), toml::Value::Integer(i64::from(*c)));
    }
    t.insert("row_colors".into(), toml::Value::Table(colors));
    t.insert(
        "sidebar_hidden".into(),
        toml::Value::Array(
            s.sidebar_hidden
                .iter()
                .map(|w| toml::Value::Integer(*w as i64))
                .collect(),
        ),
    );
    if let Some(w) = s.rail_width {
        t.insert("rail_width".into(), toml::Value::Integer(i64::from(w)));
    }
    t.insert(
        "palette_recent".into(),
        toml::Value::Array(
            s.palette_recent
                .iter()
                .map(|x| toml::Value::String(x.clone()))
                .collect(),
        ),
    );
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, t.to_string()).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_tolerates_junk() {
        let dir = std::env::temp_dir().join(format!("berth-ui-state-{}", std::process::id()));
        let path = dir.join("ui-state.toml");
        let s = UiState {
            row_colors: vec![("p1".into(), 3), ("p 2".into(), 5)],
            sidebar_hidden: vec![1],
            rail_width: Some(300),
            palette_recent: vec!["action:split_right".into(), "pane:p1".into()],
        };
        save(&path, &s).unwrap();
        let mut got = load(&path);
        got.row_colors.sort();
        let mut want = s.clone();
        want.row_colors.sort();
        assert_eq!(got, want);
        std::fs::write(&path, "row_colors = 3\n[[").unwrap();
        assert_eq!(load(&path), UiState::default());
        assert_eq!(load(&dir.join("missing.toml")), UiState::default());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
