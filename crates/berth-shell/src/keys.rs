//! 按键与外壳快捷键的第一道分发（docs/06 第 6 节）。
//!
//! 宿主把字母键报成小写的 `Char`（键位本身，不受 Shift、Caps Lock 影响），`text` 才是该键实际产生的文字。

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// macOS Cmd、Windows 徽标键、Linux Super。
    pub logo: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyCode {
    Char(char),
    Enter,
    Tab,
    Escape,
    Backspace,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    F(u8),
    Other(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyInput {
    pub code: KeyCode,
    pub mods: Mods,
    pub text: Option<String>,
    pub repeat: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub code: KeyCode,
    pub mods: Mods,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ShortcutId(pub u32);

/// 外壳快捷键用哪种修饰键：macOS 只用含 Cmd 的组合，其他平台只用 Ctrl+Shift+键。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutStyle {
    MacCmd,
    CtrlShift,
}

impl ShortcutStyle {
    pub fn current() -> ShortcutStyle {
        if cfg!(target_os = "macos") {
            ShortcutStyle::MacCmd
        } else {
            ShortcutStyle::CtrlShift
        }
    }
}

#[derive(Debug, PartialEq, thiserror::Error)]
pub enum ShortcutError {
    #[error("{0:?} is reserved for the terminal")]
    ReservedForTerminal(Chord),
    #[error("{0:?} cannot be bound on this platform")]
    Unbindable(Chord),
    #[error("{0:?} is already bound")]
    Duplicate(Chord),
}

#[derive(Clone, Debug)]
pub struct ShortcutTable {
    style: ShortcutStyle,
    entries: Vec<(Chord, ShortcutId)>,
}

fn normalize(code: KeyCode) -> KeyCode {
    match code {
        KeyCode::Char(c) => KeyCode::Char(c.to_lowercase().next().unwrap_or(c)),
        other => other,
    }
}

impl ShortcutTable {
    pub fn new(style: ShortcutStyle) -> ShortcutTable {
        ShortcutTable {
            style,
            entries: Vec::new(),
        }
    }

    pub fn style(&self) -> ShortcutStyle {
        self.style
    }

    pub fn insert(&mut self, chord: Chord, id: ShortcutId) -> Result<(), ShortcutError> {
        let m = chord.mods;
        let styled = match self.style {
            ShortcutStyle::MacCmd => m.logo,
            ShortcutStyle::CtrlShift => m.ctrl && m.shift && !m.logo && !m.alt,
        };
        if !styled {
            return Err(ShortcutError::ReservedForTerminal(chord));
        }
        let code = normalize(chord.code);
        let unbindable = self.style == ShortcutStyle::CtrlShift
            && (code == KeyCode::Char('q')
                || code == KeyCode::F(11)
                || (m.alt && code == KeyCode::F(4)));
        if unbindable {
            return Err(ShortcutError::Unbindable(chord));
        }
        let key = Chord { code, mods: m };
        if self.entries.iter().any(|(c, _)| *c == key) {
            return Err(ShortcutError::Duplicate(chord));
        }
        self.entries.push((key, id));
        Ok(())
    }

    /// 只比较键位与修饰键，忽略 `text` 与 `repeat`。
    pub fn lookup(&self, key: &KeyInput) -> Option<ShortcutId> {
        let chord = Chord {
            code: normalize(key.code),
            mods: key.mods,
        };
        self.entries
            .iter()
            .find(|(c, _)| *c == chord)
            .map(|(_, id)| *id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyRoute {
    Ime,
    Shell(ShortcutId),
    Terminal,
}

/// 终端视图的第一道分发：组合输入中交给输入法；AltGr 打字送终端；命中外壳快捷键交给外壳；其余送终端。
pub fn route_key(table: &ShortcutTable, key: &KeyInput, composing: bool) -> KeyRoute {
    if composing {
        return KeyRoute::Ime;
    }
    let typed = key.text.as_deref().is_some_and(|t| !t.is_empty());
    if key.mods.ctrl && key.mods.alt && typed {
        return KeyRoute::Terminal;
    }
    match table.lookup(key) {
        Some(id) => KeyRoute::Shell(id),
        None => KeyRoute::Terminal,
    }
}

/// 外壳快捷键之后、写终端之前的第二道分发。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImeRoute {
    /// 交给系统输入法（它决定组合、提交或回调 doCommandBySelector）。
    Ime,
    /// 不经输入法，直接按键编码写进终端（Ctrl / Alt 组合、没有文字的特殊键）。
    Raw,
}

/// 组合中一律交给输入法；Ctrl 组合、Option 当 Alt 时的 Alt 组合、不产生文字的键直接编码。
pub fn ime_route(key: &KeyInput, composing: bool, option_as_alt: bool) -> ImeRoute {
    if composing {
        return ImeRoute::Ime;
    }
    let typed = key.text.as_deref().is_some_and(|t| !t.is_empty());
    if key.mods.ctrl || (key.mods.alt && option_as_alt) || !typed {
        ImeRoute::Raw
    } else {
        ImeRoute::Ime
    }
}
