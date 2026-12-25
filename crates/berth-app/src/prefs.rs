//! 设置的分页（工作区与标签页规格 5.9）：通用 / 外观 / 快捷键 / 远端。快捷键页改 `[keys]`，冲突当场说；「恢复默认」删掉写过的键。

use berth_client::config::{KEY_ACTIONS, Setting};
use berth_i18n::tr;
use berth_shell::form::{Button, CANCEL, Form, Item, Submit};

/// 分页的动作名前缀：`page:general` 等。
pub const PAGE: &str = "page:";
pub const SAVE_KEYS: &str = "save-keys";
pub const RESET_KEYS: &str = "reset-keys";

/// 分页那一排（每页最上面）：点了切过去。
pub fn tabs(current: &str) -> Vec<Item> {
    [
        ("general", tr!("通用")),
        ("appearance", tr!("外观")),
        ("keys", tr!("快捷键")),
        ("remotes", tr!("远端")),
    ]
    .into_iter()
    .map(|(id, label)| Item::Pick {
        label: label.to_string(),
        action: format!("{PAGE}{id}"),
        current: id == current,
    })
    .collect()
}

/// 动作名的正式写法（`KEY_ACTIONS` 里的，'static）。
fn action_name(a: &str) -> Option<&'static str> {
    KEY_ACTIONS.iter().copied().find(|x| *x == a)
}

/// 快捷键页：每个动作一行，写着 `[keys]` 里的（空 = 默认）。改了重启 Berth 后生效。
pub fn keys_form(now: &[(String, String)], status: Option<String>) -> Form {
    let mut items = tabs("keys");
    items.push(Item::Muted(
        tr!("点一个框，再按想要的组合键；Backspace 回到默认。重启 Berth 后生效。").into(),
    ));
    for a in KEY_ACTIONS.iter().filter(|a| **a != "new_pane") {
        let current = now
            .iter()
            .rev()
            .find(|(k, _)| k == a || (*a == "new_tab" && k == "new_pane"))
            .map_or(String::new(), |(_, v)| v.clone());
        items.push(Item::KeyRecorder {
            key: format!("k:{a}"),
            label: (*a).to_string(),
            current,
        });
    }
    Form {
        id: "prefs-keys".into(),
        title: tr!("设置").into(),
        items,
        status: status.map(|s| (s, true)),
        buttons: vec![
            Button::new(tr!("恢复默认"), RESET_KEYS),
            Button::new(tr!("关闭"), CANCEL),
            Button::new(tr!("保存"), SAVE_KEYS),
        ],
        submit: SAVE_KEYS.into(),
        submit_shift: String::new(),
        // 设置窗口里改了就存：录下一个组合键就写进配置。
        change: SAVE_KEYS.into(),
        keys: Vec::new(),
        bottom: false,
    }
}

/// 快捷键页保存：只写改了的（清空 = 删掉回到默认）。`check` 是装上之后的快捷键表的问题（冲突、写错）：
/// 有说到这次改的动作的就不写，把问题说出来。
pub fn key_edits(
    now: &[(String, String)],
    s: &Submit,
    check: impl Fn(&[(String, String)]) -> Vec<String>,
) -> Result<Vec<(&'static str, &'static str, Setting)>, String> {
    let mut edits = Vec::new();
    let mut next: Vec<(String, String)> = now.to_vec();
    for (key, value) in &s.values {
        let Some(action) = key.strip_prefix("k:").and_then(action_name) else {
            continue;
        };
        let value = value.trim();
        // new_tab 以前叫 new_pane：两个名字都算它，改了、清了旧名字一起拿掉。
        let names: &[&'static str] = match action {
            "new_tab" => &["new_tab", "new_pane"],
            _ => std::slice::from_ref(&action),
        };
        let old = now
            .iter()
            .rev()
            .find(|(k, _)| names.contains(&k.as_str()))
            .map(|(_, v)| v.as_str());
        if old.unwrap_or("") == value {
            continue;
        }
        next.retain(|(k, _)| !names.contains(&k.as_str()));
        for n in names.iter().filter(|n| now.iter().any(|(k, _)| k == *n)) {
            if !value.is_empty() && *n == action {
                continue;
            }
            edits.push(("keys", *n, Setting::Remove));
        }
        if !value.is_empty() {
            next.push((action.to_string(), value.to_string()));
            edits.push(("keys", action, Setting::Str(value.to_string())));
        }
    }
    let changed: Vec<&str> = edits.iter().map(|(_, a, _)| *a).collect();
    let problems: Vec<String> = check(&next)
        .into_iter()
        .filter(|p| changed.iter().any(|a| p.starts_with(&format!("keys.{a}:"))))
        .collect();
    match problems.is_empty() {
        true => Ok(edits),
        false => Err(problems.join("; ")),
    }
}

/// 「恢复默认」：删掉 `[keys]` 里写过的每一项。
pub fn reset_edits(now: &[(String, String)]) -> Vec<(&'static str, &'static str, Setting)> {
    let mut out: Vec<(&'static str, &'static str, Setting)> = Vec::new();
    for (k, _) in now {
        if let Some(a) = action_name(k)
            && !out.iter().any(|(_, x, _)| *x == a)
        {
            out.push(("keys", a, Setting::Remove));
        }
    }
    out
}

/// 远端页：列出 `[[remote]]`，编辑去配置文件。
pub fn remotes_form(names: &[String]) -> Form {
    let mut items = tabs("remotes");
    if names.is_empty() {
        items.push(Item::Muted(tr!("配置文件里还没有远端。").into()));
    }
    items.extend(names.iter().map(|n| Item::Text(n.clone())));
    items.push(Item::Muted(tr!("在配置文件里加、改 [[remote]]。").into()));
    Form {
        id: "prefs-remotes".into(),
        title: tr!("设置").into(),
        items,
        status: None,
        buttons: vec![
            Button::new(tr!("关闭"), CANCEL),
            Button::new(tr!("打开配置文件"), crate::settings_form::OPEN_FILE),
        ],
        submit: CANCEL.into(),
        submit_shift: String::new(),
        change: String::new(),
        keys: Vec::new(),
        bottom: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn submit(values: &[(&str, &str)]) -> Submit {
        Submit {
            action: SAVE_KEYS.into(),
            values: values
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    #[test]
    fn changing_a_value_writes_only_that_key() {
        let now = vec![("copy".to_string(), "mod+shift+c".to_string())];
        let s = submit(&[
            ("k:copy", "mod+shift+c"),
            ("k:new_tab", "mod+shift+u"),
            ("k:find", ""),
        ]);
        let edits = key_edits(&now, &s, |_| Vec::new()).unwrap();
        assert_eq!(
            edits,
            vec![("keys", "new_tab", Setting::Str("mod+shift+u".into()))]
        );
        // 清空写过的：删掉，回到默认。
        let s = submit(&[("k:copy", "")]);
        assert_eq!(
            key_edits(&now, &s, |_| Vec::new()).unwrap(),
            vec![("keys", "copy", Setting::Remove)]
        );
    }

    #[test]
    fn recording_a_conflicting_key_reports_it() {
        let s = submit(&[("k:new_tab", "mod+f")]);
        let check = |keys: &[(String, String)]| {
            keys.iter()
                .filter(|(_, v)| v == "mod+f")
                .map(|(a, _)| format!("keys.{a}: already bound"))
                .collect()
        };
        let err = key_edits(&[], &s, check).unwrap_err();
        assert!(err.contains("new_tab"), "{err}");
    }

    #[test]
    fn reset_defaults_removes_the_keys() {
        let now = vec![
            ("copy".to_string(), "mod+shift+c".to_string()),
            ("new_pane".to_string(), "mod+u".to_string()),
        ];
        assert_eq!(
            reset_edits(&now),
            vec![
                ("keys", "copy", Setting::Remove),
                ("keys", "new_pane", Setting::Remove)
            ]
        );
    }

    #[test]
    fn clearing_new_tab_also_drops_the_old_new_pane_key() {
        let now = vec![("new_pane".to_string(), "mod+u".to_string())];
        let s = submit(&[("k:new_tab", "")]);
        let edits = key_edits(&now, &s, |_| Vec::new()).unwrap();
        assert_eq!(edits, vec![("keys", "new_pane", Setting::Remove)]);
    }
}
