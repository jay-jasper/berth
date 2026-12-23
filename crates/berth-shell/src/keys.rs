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
    /// 这是松开（不是按下）。松开不经过输入法、不触发快捷键，只交给输入处理器。
    pub release: bool,
}

/// 鼠标的哪个键（滚轮的一格也算一次「按下」）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseKind {
    Press,
    Release,
    /// 移动；`button` 是按着的那个键（没按键时为 None）。
    Move,
}

/// 画布里的一次鼠标事件。坐标是画布的物理像素，左上角为原点（可能落在画布外：拖出去了）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseInput {
    pub kind: MouseKind,
    pub button: Option<MouseButton>,
    pub x: f64,
    pub y: f64,
    pub mods: Mods,
    /// 滚轮的一格来自触控板之类的精细设备：一格只算一行。别的事件恒为假。
    pub precise: bool,
}

/// 按下已经交给输入处理器（或输入法）的键：只有它们的松开才送。快捷键吃掉的按下、输入法组合中的
/// 按下（比如提交组合的回车）没有交出去，它们的松开不能单独出现在程序面前。
#[derive(Debug, Default)]
pub struct PressedKeys(Vec<KeyCode>);

impl PressedKeys {
    /// 同时记着的键数上限（键盘按不了这么多；防止松开丢了之后越积越多）。
    const MAX: usize = 32;

    pub fn press(&mut self, code: KeyCode) {
        if self.0.contains(&code) {
            return;
        }
        if self.0.len() >= Self::MAX {
            self.0.remove(0);
        }
        self.0.push(code);
    }

    /// 这个键的按下交出去过吗？问过就忘掉它。
    pub fn release(&mut self, code: KeyCode) -> bool {
        match self.0.iter().position(|c| *c == code) {
            Some(i) => {
                self.0.swap_remove(i);
                true
            }
            None => false,
        }
    }

    /// 失去焦点：之后的松开到不了这里，记着的都作废。
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// 滚轮的累加器：平台给的位移（像素、行、120 分之一格……）攒够一个单位才算一格。
#[derive(Clone, Copy, Debug, Default)]
pub struct WheelAcc(f64);

impl WheelAcc {
    /// 一次最多报这么多格（惯性滚动的一大段位移不变成一长串事件）。
    pub const MAX_STEPS: i32 = 10;

    /// 加上 `delta`，返回攒出的整格数（符号同 `delta`）；零头留到下一次。掉头时零头清掉。
    pub fn steps(&mut self, delta: f64, unit: f64) -> i32 {
        if !delta.is_finite() || unit.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
            return 0;
        }
        if self.0 * delta < 0.0 {
            self.0 = 0.0;
        }
        self.0 += delta;
        let n = (self.0 / unit).trunc();
        self.0 -= n * unit;
        (n as i32).clamp(-Self::MAX_STEPS, Self::MAX_STEPS)
    }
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
    once: Vec<ShortcutId>,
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
            once: Vec::new(),
        }
    }

    pub fn style(&self) -> ShortcutStyle {
        self.style
    }

    /// 这个动作登记的组合键（菜单上显示的）。
    pub fn chord_of(&self, id: ShortcutId) -> Option<Chord> {
        self.entries.iter().find(|(_, i)| *i == id).map(|(c, _)| *c)
    }

    pub fn insert(&mut self, chord: Chord, id: ShortcutId) -> Result<(), ShortcutError> {
        let m = chord.mods;
        let styled = match self.style {
            ShortcutStyle::MacCmd => m.logo,
            // 加 Alt 的只放行方向键（分屏换栏）：Ctrl+Alt 加字母是 AltGr 打字。
            ShortcutStyle::CtrlShift => {
                let arrow = matches!(
                    chord.code,
                    KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down
                );
                m.ctrl && m.shift && !m.logo && (!m.alt || arrow)
            }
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

    /// 按着不放时只算一次（来回切换的那种）。
    pub fn once(&mut self, id: ShortcutId) {
        self.once.push(id);
    }

    /// 这次是按着不放重复出来的，而它只算一次：吃掉，什么也不做。
    pub fn ignores(&self, key: &KeyInput, id: ShortcutId) -> bool {
        key.repeat && self.once.contains(&id)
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
