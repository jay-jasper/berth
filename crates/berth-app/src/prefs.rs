//! 设置的分页（工作区与标签页规格 5.9）：通用 / 外观 / 快捷键 / 远端。快捷键页改 `[keys]`，冲突当场说；「恢复默认」删掉写过的键。

use berth_client::config::{KEY_ACTIONS, Setting};
use berth_i18n::tr;
use berth_shell::form::{Button, CANCEL, Form, Item, Submit};

/// 分页的动作名前缀：`page:general` 等。
pub const PAGE: &str = "page:";
pub const SAVE_KEYS: &str = "save-keys";
pub const RESET_KEYS: &str = "reset-keys";

/// 左边的页面列表（每页最前面，设置窗口把它画成左边一列）：点了切过去。
pub fn tabs(current: &str) -> Vec<Item> {
    let all: Vec<&str> = crate::settings_pages::pages()
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    tabs_only(current, &all)
}

/// 只列这几页（搜索时只留有匹配项的）。
pub fn tabs_only(current: &str, ids: &[&str]) -> Vec<Item> {
    crate::settings_pages::pages()
        .into_iter()
        .filter(|(id, _)| ids.contains(id))
        .map(|(id, label)| Item::Pick {
            label: label.to_string(),
            action: format!("{PAGE}{id}"),
            current: id == current,
        })
        .collect()
}

pub const REMOTE_ADD: &str = "remote-add";
/// `remote-del:<名字>`（按名字删：列表可能在别处改过）。
pub const REMOTE_DEL: &str = "remote-del:";
pub const RC_SAVE: &str = "rc-save";
pub const RC_PAIR: &str = "rc-pair";
/// `rc-revoke:<设备 id>`。
pub const RC_REVOKE: &str = "rc-revoke:";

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

/// 远端机器页：每台一行（名字、怎么连）和「删除」；底下填名字与 ssh 目标「添加」。
pub fn remotes_form(remotes: &[berth_client::config::Remote], status: Option<String>) -> Form {
    use berth_client::config::RemoteVia;
    let mut items = tabs("remotes");
    items.push(Item::Muted(tr!("远端机器").into()));
    if remotes.is_empty() {
        items.push(Item::Muted(tr!("还没有远端机器：在下面加一台。").into()));
    }
    for r in remotes {
        let how = match &r.via {
            RemoteVia::Ssh(t) => format!("ssh {t}"),
            RemoteVia::Command(argv) => argv.join(" "),
        };
        items.push(Item::Text(format!("{}  ·  {how}", r.name)));
        items.push(Item::Pick {
            label: tr!("删除 {name}", name = r.name),
            action: format!("{REMOTE_DEL}{}", r.name),
            current: false,
        });
    }
    items.push(Item::Muted(tr!("添加一台").into()));
    items.push(Item::Input {
        key: "remote_name".into(),
        label: tr!("名字（侧栏里显示的）").into(),
        initial: String::new(),
    });
    items.push(Item::Input {
        key: "remote_ssh".into(),
        label: tr!("ssh 目标（user@host 或 ~/.ssh/config 里的别名）").into(),
        initial: String::new(),
    });
    items.push(Item::Muted(
        tr!("用自定义命令连的（command = [...]）在配置文件里写。").into(),
    ));
    Form {
        id: "prefs-remotes".into(),
        title: tr!("设置").into(),
        items,
        status: status.map(|s| {
            let error = s != tr!("已保存");
            (s, error)
        }),
        buttons: vec![
            Button::new(tr!("添加"), REMOTE_ADD),
            Button::new(tr!("打开配置文件"), crate::settings_pages::OPEN_FILE),
        ],
        submit: REMOTE_ADD.into(),
        submit_shift: String::new(),
        change: String::new(),
        keys: Vec::new(),
        bottom: false,
    }
}

/// 从表单里的名字与 ssh 目标加一台（照配置的规则查一遍：名字不重复、目标写法对）。
pub fn remote_added(
    now: &[berth_client::config::Remote],
    s: &Submit,
) -> Result<berth_client::config::Remote, String> {
    let (name, target) = (
        s.text("remote_name").trim().to_string(),
        s.text("remote_ssh").trim().to_string(),
    );
    if name.is_empty() || target.is_empty() {
        return Err(tr!("名字和 ssh 目标都要填").into());
    }
    if now.iter().any(|r| r.name == name) {
        return Err(tr!("已经有一台叫 {name} 的了", name = name));
    }
    Ok(berth_client::config::Remote {
        name,
        via: berth_client::config::RemoteVia::Ssh(target),
    })
}

/// 远程控制页：开没开、地址、证书指纹、配对新设备、已配对的设备（能吊销）。
/// `configured`：配置里写的监听地址（输入框从它开始，不是 daemon 现在听的——没重启时两边不一样）。
pub fn remote_control_form(
    reply: Option<&term_proto::msg::RemoteControlReply>,
    status: Option<String>,
    configured: &str,
) -> Form {
    let mut items = tabs("remote");
    items.push(Item::Muted(tr!("远程控制").into()));
    items.push(Item::Input {
        key: "rc_listen".into(),
        label: tr!("监听地址（地址:端口，空着 = 关）").into(),
        initial: configured.to_string(),
    });
    items.push(Item::Muted(
        tr!("只写你信得过的网卡的地址（比如家里的局域网、Tailscale）；改了要重启 daemon 才生效。")
            .into(),
    ));
    match reply {
        None => items.push(Item::Muted(tr!("正在问 daemon…").into())),
        Some(r) if r.listen.is_empty() => items.push(Item::Text(tr!("没开").into())),
        Some(r) => {
            items.push(Item::Text(tr!("在 https://{listen} 上", listen = r.listen)));
            items.push(Item::Muted(tr!("证书指纹：{fp}", fp = r.fingerprint)));
            items.push(Item::Muted(tr!("配过对的设备").into()));
            if r.devices.is_empty() {
                items.push(Item::Muted(tr!("还没有").into()));
            }
            for d in &r.devices {
                items.push(Item::Pick {
                    label: tr!("吊销 {name}", name = d.name),
                    action: format!("{RC_REVOKE}{}", d.id),
                    current: false,
                });
            }
        }
    }
    let on = reply.is_some_and(|r| !r.listen.is_empty());
    let mut buttons = Vec::new();
    if on {
        buttons.push(Button::new(tr!("配对新设备…"), RC_PAIR));
    }
    Form {
        id: "prefs-remote".into(),
        title: tr!("设置").into(),
        items,
        status: status.map(|s| {
            let ok = [tr!("已保存"), tr!("已吊销")].contains(&s.as_str())
                || s.starts_with(tr!("已保存，"));
            let error = !ok;
            (s, error)
        }),
        buttons,
        submit: RC_SAVE.into(),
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
