//! 命令面板的条目（命令面板 spec）：操作、跳转、外观、快捷命令，条目 id 的解析与「最近用过」。

use berth_i18n::tr;
use berth_shell::nsh::icons::Icon;
use berth_shell::nsh::{PaletteGroup, PaletteItem};

/// 不进面板的动作：面板自己、复制粘贴（焦点在面板里时没意义）、第 N 个标签（用跳转）。
pub const EXCLUDED: [&str; 12] = [
    "commands", "copy", "paste", "tab_1", "tab_2", "tab_3", "tab_4", "tab_5", "tab_6", "tab_7",
    "tab_8", "tab_9",
];

/// 「最近用过」最多记几条。
const RECENT_KEEP: usize = 20;

/// 一条 id 指向什么。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Action(&'static str),
    Pane(String),
    Workspace(String),
    Style(String),
    Theme(String),
    /// 快捷命令：(来源, 名字)。
    Command(String, String),
}

/// 解析条目 id；动作名不在快捷键表里、或者是不进面板的，算没有。
pub fn parse(id: &str) -> Option<Target> {
    let (kind, rest) = id.split_once(':')?;
    Some(match kind {
        "action" => Target::Action(
            crate::app::NAMED
                .iter()
                .map(|(n, _)| *n)
                .find(|n| *n == rest && !EXCLUDED.contains(n))?,
        ),
        "pane" => Target::Pane(rest.into()),
        "ws" => Target::Workspace(rest.into()),
        "style" => Target::Style(rest.into()),
        "theme" => Target::Theme(rest.into()),
        "cmd" => {
            let (source, name) = rest.split_once(':')?;
            Target::Command(source.into(), name.into())
        }
        _ => return None,
    })
}

/// 放到最前、去重，最多 `RECENT_KEEP` 条。
pub fn push_recent(list: &mut Vec<String>, id: &str) {
    list.retain(|x| x != id);
    list.insert(0, id.to_string());
    list.truncate(RECENT_KEEP);
}

/// 动作在面板里叫什么（菜单上的名字；菜单上没有的新写）。
pub fn action_title(name: &str) -> &'static str {
    match name {
        "open_file" => tr!("打开文件…"),
        "new_tab" => tr!("新标签"),
        "close_tab" => tr!("关闭标签"),
        "next_tab" => tr!("下一个标签"),
        "prev_tab" => tr!("上一个标签"),
        "close_pane" => tr!("关闭 pane"),
        "new_window" => tr!("新窗口"),
        "find" => tr!("查找"),
        "copy_output" => tr!("复制上一条命令的输出"),
        "undo_close" => tr!("恢复刚关掉的"),
        "compose" => tr!("写一段长的再发给 agent"),
        "hand_off" => tr!("交给另一个 agent…"),
        "remote" => tr!("连接远端机器…"),
        "rename" => tr!("改名"),
        "split_right" => tr!("向右分屏"),
        "split_down" => tr!("向下分屏"),
        "collapse" => tr!("收起这一栏"),
        "bookmark" => tr!("加书签"),
        "maximize" => tr!("放大这一栏"),
        "settings" => tr!("设置…"),
        _ => "",
    }
}

fn action_icon(name: &str) -> Icon {
    match name {
        "new_tab" | "new_window" => Icon::Plus,
        "split_right" => Icon::SplitRight,
        "split_down" => Icon::SplitDown,
        "find" => Icon::Search,
        "close_tab" | "close_pane" | "collapse" => Icon::X,
        "undo_close" => Icon::Retry,
        "compose" | "hand_off" => Icon::Compose,
        "remote" => Icon::Server,
        "bookmark" => Icon::Bookmark,
        "settings" => Icon::Settings,
        "open_file" => Icon::Folder,
        _ => Icon::Terminal,
    }
}

/// 面板的全部条目。`actions`：(动作名, 键帽)；`panes`：(id, 标题, 目录)；`workspaces`：(id, 显示的路径)；
/// `commands`：(名字, 来源)，None = 还在取。
pub fn items(
    actions: &[(&str, String)],
    panes: &[(String, String, String)],
    workspaces: &[(String, String)],
    styles: &[(String, Option<String>)],
    themes: &[String],
    commands: Option<&[(String, String)]>,
) -> Vec<PaletteItem> {
    let item =
        |id: String, group, title: String, subtitle: String, key: String, icon| PaletteItem {
            id,
            group,
            title,
            subtitle,
            key,
            icon,
        };
    let mut out = Vec::new();
    for (name, key) in actions {
        let title = action_title(name);
        if EXCLUDED.contains(name) || title.is_empty() {
            continue;
        }
        let icon = action_icon(name);
        out.push(item(
            format!("action:{name}"),
            PaletteGroup::Action,
            title.into(),
            String::new(),
            key.clone(),
            icon,
        ));
    }
    for (id, title, dir) in panes {
        out.push(item(
            format!("pane:{id}"),
            PaletteGroup::Jump,
            title.clone(),
            dir.clone(),
            String::new(),
            Icon::Terminal,
        ));
    }
    for (id, path) in workspaces {
        out.push(item(
            format!("ws:{id}"),
            PaletteGroup::Jump,
            path.clone(),
            tr!("工作区").into(),
            String::new(),
            Icon::Folder,
        ));
    }
    for (s, en) in styles {
        // 英文界面写英文名；另一个名字放在副标题里（两种都搜得到）。
        let english = berth_i18n::lang() == berth_i18n::Lang::En;
        let (shown, other) = match (english, en) {
            (true, Some(en)) => (en.clone(), s.clone()),
            (_, Some(en)) => (s.clone(), en.clone()),
            (_, None) => (s.clone(), String::new()),
        };
        let title = tr!("切换风格：{name}", name = shown).to_string();
        out.push(item(
            format!("style:{s}"),
            PaletteGroup::Look,
            title,
            other,
            String::new(),
            Icon::Palette,
        ));
    }
    for t in themes {
        let title = tr!("切换主题：{name}", name = t).to_string();
        out.push(item(
            format!("theme:{t}"),
            PaletteGroup::Look,
            title,
            String::new(),
            String::new(),
            Icon::Palette,
        ));
    }
    for (name, source) in commands.unwrap_or_default() {
        let label = match source.as_str() {
            "repo" => tr!("仓库").to_string(),
            "user" => tr!("我的").to_string(),
            other => other.to_string(),
        };
        out.push(item(
            format!("cmd:{source}:{name}"),
            PaletteGroup::Command,
            name.clone(),
            label,
            String::new(),
            Icon::Terminal,
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip() {
        assert_eq!(
            parse("action:split_right"),
            Some(Target::Action("split_right"))
        );
        assert_eq!(parse("pane:p1"), Some(Target::Pane("p1".into())));
        assert_eq!(
            parse("ws:dir:abc"),
            Some(Target::Workspace("dir:abc".into()))
        );
        assert_eq!(parse("style:水滴"), Some(Target::Style("水滴".into())));
        assert_eq!(
            parse("cmd:repo:deploy"),
            Some(Target::Command("repo".into(), "deploy".into()))
        );
        assert_eq!(parse("action:nope"), None);
        assert_eq!(parse("action:copy"), None);
        assert_eq!(parse("junk"), None);
    }

    /// 快捷命令按「来源 + 名字」认，不按在单子里的位置（换了仓库、单子变了，「最近」不会指错）。
    #[test]
    fn saved_commands_are_named_by_source_and_name() {
        let cmds = [("deploy".to_string(), "repo".to_string())];
        let it = items(&[], &[], &[], &[], &[], Some(&cmds));
        assert_eq!(it[0].id, "cmd:repo:deploy");
    }

    #[test]
    fn recent_is_deduped_and_capped() {
        let mut r = Vec::new();
        for i in 0..25 {
            push_recent(&mut r, &format!("pane:{i}"));
        }
        push_recent(&mut r, "pane:10");
        assert_eq!(r.len(), 20);
        assert_eq!(r[0], "pane:10");
        assert_eq!(r.iter().filter(|x| *x == "pane:10").count(), 1);
    }

    #[test]
    fn actions_carry_their_shortcut() {
        let it = items(&[("split_right", "⌘D".into())], &[], &[], &[], &[], None);
        assert!(it.iter().all(|i| i.id != "pane:gone"));
        assert!(
            it.iter()
                .any(|i| i.id == "action:split_right" && i.key == "⌘D")
        );
    }

    /// 风格带着英文名：搜「Liquid」也找得到水滴（副标题里有）。
    #[test]
    fn styles_are_findable_by_english_name() {
        let styles = vec![("水滴".to_string(), Some("Liquid".to_string()))];
        let it = items(&[], &[], &[], &styles, &[], None);
        let s = it
            .iter()
            .find(|i| i.id == "style:水滴")
            .expect("style item");
        assert!(
            s.title.contains("Liquid") || s.subtitle.contains("Liquid"),
            "{s:?}"
        );
    }

    #[test]
    fn excluded_actions_are_not_listed() {
        let it = items(
            &[("copy", String::new()), ("commands", String::new())],
            &[],
            &[],
            &[],
            &[],
            None,
        );
        assert!(it.is_empty());
    }
}
