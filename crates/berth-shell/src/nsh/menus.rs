//! 系统菜单栏（工作区与标签页规格 5.9）：app 给一份菜单，这里交给 nsh 的 `set_application_menu`。
//! 菜单项按下走 app 的快捷键入口（同一个动作编号）。

use std::sync::Mutex;

use nsh_core::desktop::{MenuRole, Shortcut};
use nsh_core::element::desktop::{MenuItem, set_application_menu};

use crate::keys::{Chord, KeyCode, ShortcutId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuSpec {
    pub title: String,
    pub items: Vec<MenuEntry>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEntry {
    /// `keystroke`：显示的快捷键（nsh 的写法，如 `cmd+shift+]`）；None = 不显示。
    Item {
        label: String,
        action: ShortcutId,
        keystroke: Option<String>,
        /// macOS 菜单项左边的 SF Symbols 图标名（原生风格 spec §3）；别的平台不显示。
        symbol: Option<&'static str>,
    },
    Role(Role),
    Separator,
}

/// 系统做的那几项（关于、隐藏、退出、最小化……）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    About,
    Hide,
    HideOthers,
    ShowAll,
    Quit,
    Minimize,
    Zoom,
    FullScreen,
    /// 编辑的几项：系统发给有焦点的视图（输入框里用；终端画布不接，这时菜单项灰着、键照旧给快捷键表）。
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

type Handler = Box<dyn Fn(ShortcutId) + Send + Sync>;

static MENUS: Mutex<Option<Vec<MenuSpec>>> = Mutex::new(None);
static HANDLER: Mutex<Option<std::sync::Arc<Handler>>> = Mutex::new(None);

/// 任意线程：换菜单（没变就什么也不做）。
pub fn set_menus(menus: Vec<MenuSpec>) {
    let mut cur = MENUS.lock().expect("menu lock");
    if cur.as_ref() == Some(&menus) {
        return;
    }
    *cur = Some(menus);
    drop(cur);
    super::wake_engine();
}

/// 菜单项按下时调用（与快捷键同一个入口）。
pub fn set_menu_handler(h: Handler) {
    *HANDLER.lock().expect("menu lock") = Some(std::sync::Arc::new(h));
}

pub(super) fn current() -> Option<Vec<MenuSpec>> {
    MENUS.lock().expect("menu lock").clone()
}

/// GNOME 的主菜单（标题区右边的「☰」）：应用菜单的各组成了子菜单（原生风格 spec §5）。
pub(super) fn main_menu_items() -> Vec<MenuItem> {
    current()
        .unwrap_or_default()
        .iter()
        .map(|m| MenuItem::submenu(m.title.clone(), m.items.iter().map(item)))
        .collect()
}

/// engine 线程：交给系统。
pub(super) fn install(menus: &[MenuSpec]) {
    let items = menus
        .iter()
        .map(|m| MenuItem::submenu(m.title.clone(), m.items.iter().map(item)))
        .collect::<Vec<_>>();
    set_application_menu(items);
}

fn item(e: &MenuEntry) -> MenuItem {
    match e {
        MenuEntry::Separator => MenuItem::separator(),
        MenuEntry::Role(r) => MenuItem::role(match r {
            Role::About => MenuRole::About,
            Role::Hide => MenuRole::Hide,
            Role::HideOthers => MenuRole::HideOthers,
            Role::ShowAll => MenuRole::ShowAll,
            Role::Quit => MenuRole::Quit,
            Role::Minimize => MenuRole::Minimize,
            Role::Zoom => MenuRole::Zoom,
            Role::FullScreen => MenuRole::ToggleFullScreen,
            Role::Undo => MenuRole::Undo,
            Role::Redo => MenuRole::Redo,
            Role::Cut => MenuRole::Cut,
            Role::Copy => MenuRole::Copy,
            Role::Paste => MenuRole::Paste,
            Role::SelectAll => MenuRole::SelectAll,
        }),
        MenuEntry::Item {
            label,
            action,
            keystroke,
            symbol,
        } => {
            let id = *action;
            let mut m = MenuItem::new(label.clone()).on_select(move || {
                let h = HANDLER.lock().expect("menu lock").clone();
                if let Some(h) = h {
                    h(id);
                }
            });
            // 写不对的不显示（`shortcut` 遇到写错的会 panic）。
            if let Some(k) = keystroke
                .as_deref()
                .filter(|k| Shortcut::parse(k, false).is_ok())
            {
                m = m.shortcut(k);
            }
            if let Some(s) = symbol {
                m = m.symbol(*s);
            }
            m
        }
    }
}

/// 组合键 → nsh 的快捷键写法；写不出的（小键盘之类）是 None。
pub fn keystroke(c: &Chord) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if c.mods.logo {
        parts.push("cmd".into());
    }
    if c.mods.ctrl {
        parts.push("ctrl".into());
    }
    if c.mods.alt {
        parts.push("alt".into());
    }
    if c.mods.shift {
        parts.push("shift".into());
    }
    parts.push(match c.code {
        KeyCode::Char('+') => "plus".into(),
        KeyCode::Char(ch) => ch.to_string(),
        KeyCode::Enter => "enter".into(),
        KeyCode::Tab => "tab".into(),
        KeyCode::Escape => "escape".into(),
        KeyCode::Backspace => "backspace".into(),
        KeyCode::Up => "up".into(),
        KeyCode::Down => "down".into(),
        KeyCode::Left => "left".into(),
        KeyCode::Right => "right".into(),
        KeyCode::Home => "home".into(),
        KeyCode::End => "end".into(),
        KeyCode::PageUp => "pageup".into(),
        KeyCode::PageDown => "pagedown".into(),
        KeyCode::Delete => "delete".into(),
        KeyCode::F(n) => format!("f{n}"),
        KeyCode::Insert | KeyCode::Other(_) => return None,
    });
    Some(parts.join("+"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::Mods;

    #[test]
    fn keystrokes_are_written_the_nsh_way() {
        let c = Chord {
            code: KeyCode::Char(']'),
            mods: Mods {
                logo: true,
                shift: true,
                ..Mods::default()
            },
        };
        assert_eq!(keystroke(&c).as_deref(), Some("cmd+shift+]"));
        let c = Chord {
            code: KeyCode::PageDown,
            mods: Mods {
                ctrl: true,
                shift: true,
                ..Mods::default()
            },
        };
        assert_eq!(keystroke(&c).as_deref(), Some("ctrl+shift+pagedown"));
        for k in ["cmd+shift+]", "ctrl+shift+pagedown", "cmd+t", "cmd+,"] {
            assert!(Shortcut::parse(k, false).is_ok(), "{k}");
        }
    }
}
