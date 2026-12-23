//! 快捷键页的「按下录制」：按下的键 → `[keys]` 里的写法（`cmd+shift+t`、`ctrl+shift+pagedown`）。

use nsh_core::keymap::Modifiers;

/// 录到了什么。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Recorded {
    /// 一个组合键。
    Chord(String),
    /// Backspace / Delete：清空，回到默认。
    Clear,
    /// 不算（只按了修饰键、Esc、认不得的键）。
    Ignore,
}

pub fn record(key: &str, m: &Modifiers) -> Recorded {
    let name = match key {
        "Backspace" | "Delete" => return Recorded::Clear,
        "Escape" | "Shift" | "Control" | "Alt" | "Meta" | "Super" | "Hyper" | "CapsLock" | "Fn" => {
            return Recorded::Ignore;
        }
        "Enter" => "enter".to_string(),
        "Tab" => "tab".to_string(),
        " " | "Space" => "space".to_string(),
        "ArrowUp" => "up".to_string(),
        "ArrowDown" => "down".to_string(),
        "ArrowLeft" => "left".to_string(),
        "ArrowRight" => "right".to_string(),
        "Home" => "home".to_string(),
        "End" => "end".to_string(),
        "PageUp" => "pageup".to_string(),
        "PageDown" => "pagedown".to_string(),
        "+" => "plus".to_string(),
        k if k.len() > 1
            && k.starts_with('F')
            && k[1..].parse::<u8>().is_ok_and(|n| (1..=12).contains(&n)) =>
        {
            k.to_lowercase()
        }
        k if k.chars().count() == 1 => k.to_lowercase(),
        _ => return Recorded::Ignore,
    };
    let function_key = name.starts_with('f') && name.len() > 1 && name[1..].parse::<u8>().is_ok();
    // 光按一个字（不带 Cmd / Ctrl / Alt）不能当快捷键：会把打字吃掉。功能键可以。
    if !(m.cmd || m.ctrl || m.alt || function_key) {
        return Recorded::Ignore;
    }
    let mut parts = Vec::new();
    // Windows / Linux 的徽标键写成 super（`[keys]` 里的 cmd 在那边当 Ctrl+Shift 用）。
    let logo = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "super"
    };
    for (on, word) in [
        (m.cmd, logo),
        (m.ctrl, "ctrl"),
        (m.alt, "alt"),
        (m.shift, "shift"),
    ] {
        if on {
            parts.push(word.to_string());
        }
    }
    parts.push(name);
    Recorded::Chord(parts.join("+"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(cmd: bool, ctrl: bool, alt: bool, shift: bool) -> Modifiers {
        Modifiers {
            cmd,
            ctrl,
            alt,
            shift,
            ..Default::default()
        }
    }

    #[test]
    fn keys_become_chords() {
        let cmd = if cfg!(target_os = "macos") {
            "cmd"
        } else {
            "super"
        };
        let c = |rest: &str| Recorded::Chord(rest.replace("cmd", cmd));
        assert_eq!(record("t", &mods(true, false, false, false)), c("cmd+t"));
        assert_eq!(
            record("T", &mods(true, false, false, true)),
            c("cmd+shift+t")
        );
        assert_eq!(
            record("PageDown", &mods(false, true, false, true)),
            Recorded::Chord("ctrl+shift+pagedown".into())
        );
        assert_eq!(
            record("ArrowUp", &mods(true, false, true, false)),
            c("cmd+alt+up")
        );
        assert_eq!(
            record("F5", &mods(false, false, false, false)),
            Recorded::Chord("f5".into())
        );
        assert_eq!(record("+", &mods(true, false, false, false)), c("cmd+plus"));
    }

    #[test]
    fn clearing_and_ignoring() {
        assert_eq!(
            record("Backspace", &mods(false, false, false, false)),
            Recorded::Clear
        );
        assert_eq!(
            record("Delete", &mods(false, false, false, false)),
            Recorded::Clear
        );
        assert_eq!(
            record("Escape", &mods(false, false, false, false)),
            Recorded::Ignore
        );
        assert_eq!(
            record("Shift", &mods(false, false, false, true)),
            Recorded::Ignore
        );
        assert_eq!(
            record("Meta", &mods(true, false, false, false)),
            Recorded::Ignore
        );
        // 单按一个字母不能当快捷键（会吃掉打字）。
        assert_eq!(
            record("a", &mods(false, false, false, false)),
            Recorded::Ignore
        );
    }
}
