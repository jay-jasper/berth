//! 表单弹层的描述（S3c：添加仓库、新建 worktree、工作区状态、删除确认）：与平台无关的纯数据。
//! 应用层给出一个 [`Form`]，外壳照着画；按钮按下时外壳把各输入项的当前值随动作一起交回（[`Submit`]）。

use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Text(String),
    /// 灰色的说明。
    Muted(String),
    /// 设置页的一组：组名（下面的 `Row` 画在同一张卡片里）。
    Section(String),
    /// 设置页的一行：标签在左、控件在右、说明在下；`tag` 是标签旁的小标签（空 = 没有）。
    /// `control` 是 `Toggle` / `Choice` / `Select` / `Input` 之一。
    Row {
        label: String,
        help: String,
        tag: String,
        control: Box<Item>,
    },
    /// 页头：大标题和一行概要（设置页、欢迎页）。
    Heading {
        title: String,
        summary: String,
    },
    /// 红色的警告。
    Danger(String),
    /// 等宽、行距紧的字（终端里画的二维码之类）。
    Mono(String),
    /// 一排小胶囊：(种类, 字)。种类决定图标：`dir`、`branch`、`changes`（现代输入框的上下文，界面重做 spec §5.1）。
    Chips(Vec<(String, String)>),
    /// 单行输入框。
    Input {
        key: String,
        label: String,
        initial: String,
    },
    /// 多行输入框：回车换行，关掉自动更正。从 `initial` 开始，光标在 `caret`（UTF-16）；`key` 换了就是一个新的框。
    /// 交回的值里另有 `CARET`：光标在哪。
    Area {
        key: String,
        initial: String,
        caret: usize,
        /// 不是图片的文件能不能直接插入路径（远端窗口不能：那边读不到）。
        paths: bool,
    },
    /// 可以点的一行；`current`：现在选中的。
    Pick {
        label: String,
        action: String,
        current: bool,
    },
    /// 开关。
    Toggle {
        key: String,
        label: String,
        on: bool,
    },
    /// 几选一：(值, 文字)。
    Choice {
        key: String,
        options: Vec<(String, String)>,
        selected: String,
    },
    /// 滑块（数值）：拖动、方向键改，松开时交回（`value` 写成最短的十进制）。
    Slider {
        key: String,
        label: String,
        min: f64,
        max: f64,
        step: f64,
        value: f64,
    },
    /// 下拉选择：显示现在的，点了弹出选项菜单。(值, 文字)。
    Select {
        key: String,
        options: Vec<(String, String)>,
        selected: String,
    },
    /// 录快捷键：点一下再按组合键就记下（`cmd+shift+t` 这样的写法）；Backspace 清空（回到默认）。`current` 空 = 默认。
    KeyRecorder {
        key: String,
        label: String,
        current: String,
    },
    /// 色板（外观页的主题）：每块画它的背景与强调色；`import` 有字时最后一块是「导入…」，点了弹出选文件的框。
    Swatches {
        key: String,
        options: Vec<Swatch>,
        selected: String,
        import: String,
    },
    /// AI 页的一个供应商：标记、名字、状态；点它展开 / 收起（动作 `action`）。
    /// `state`：0 = 能用、1 = 要设置一下、2 = 没装 / 没有。
    ProviderRow {
        id: String,
        name: String,
        note: String,
        state: u8,
        open: bool,
        action: String,
    },
    /// 带供应商标记的下拉（用不了的项灰着，悬停 / 副标题说为什么）。
    IconSelect {
        key: String,
        options: Vec<IconOption>,
        selected: String,
    },
    /// 带标记的多选胶囊；选中的值用 `|` 连起来存进 `key`。
    IconChips {
        key: String,
        options: Vec<IconOption>,
        selected: Vec<String>,
    },
    /// 一行小按钮（表单中间的，不是底部那排）。
    Buttons(Vec<Button>),
}

/// 键以它开头的输入框不显示打的字（API key）。
pub const SECRET_PREFIX: &str = "secret-";

/// 带标记的选项：值、名字、供应商 id（画标记用）、能不能选、不能选时的说明。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconOption {
    pub value: String,
    pub label: String,
    pub brand: String,
    pub enabled: bool,
    pub note: String,
}

/// 色板的一块。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Swatch {
    pub value: String,
    pub label: String,
    /// 0xRRGGBB。
    pub bg: u32,
    pub accent: u32,
    pub fg: u32,
    /// 风格卡片：画一个缩小的窗口（侧栏、标签、命令块），看得出这套风格的样子。配色的色块是 None。
    pub layout: Option<MiniLayout>,
}

/// 风格卡片里那个缩小的窗口照什么画（界面重做 spec §5.7 的卡片缩略图）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MiniLayout {
    /// 圆角（点，风格的 `shape.radius`）。
    pub radius: u8,
    /// 标签是胶囊（否则平贴加强调条）。
    pub pill_tabs: bool,
    /// 粗线分区。
    pub rules: bool,
    /// 侧栏任务行带彩条。
    pub stripes: bool,
    /// 命令块是卡片。
    pub card_blocks: bool,
    /// 水墨晕染背景。
    pub wash: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Button {
    pub label: String,
    /// 交回给应用层的动作名。
    pub action: String,
    /// 红色（会丢东西的操作）。
    pub danger: bool,
    pub enabled: bool,
}

/// 按钮画成哪种（界面改版 spec §6）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    /// 回车会按的那个（表单的 `submit`）：强调色。
    Primary,
    Secondary,
    /// 会丢东西的：危险色。
    Danger,
}

impl Form {
    pub fn kind_of(&self, b: &Button) -> ButtonKind {
        if b.danger {
            ButtonKind::Danger
        } else if !self.submit.is_empty() && b.action == self.submit && b.action != CANCEL {
            ButtonKind::Primary
        } else {
            ButtonKind::Secondary
        }
    }
}

impl Button {
    pub fn new(label: &str, action: &str) -> Button {
        Button {
            label: label.into(),
            action: action.into(),
            danger: false,
            enabled: true,
        }
    }

    pub fn danger(mut self) -> Button {
        self.danger = true;
        self
    }

    pub fn enabled(mut self, on: bool) -> Button {
        self.enabled = on;
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    /// 表单的身份（换了一个表单时，外壳清掉上一个表单里输入的东西）。
    pub id: String,
    pub title: String,
    pub items: Vec<Item>,
    /// 底部的一句话：(文字, 是不是错误)。
    pub status: Option<(String, bool)>,
    pub buttons: Vec<Button>,
    /// 输入框里按回车时的动作（空 = 不处理）。
    pub submit: String,
    /// 按 Shift+回车时的动作（空 = 和回车一样）。
    pub submit_shift: String,
    /// 输入框里的字变了时的动作（空 = 不说）。
    pub change: String,
    /// 弹层开着时归它的键：(`nsh` 的写法, 动作)。输入法正在拼字时仍归输入法。
    pub keys: Vec<(String, String)>,
    /// 贴着窗口底边画、宽一些（Compose 框）。
    pub bottom: bool,
}

/// `Item::Area` 的光标在哪（UTF-16）。
pub const CARET: &str = "caret";

/// 看不见、或者会打乱显示顺序的字符：控制字符、零宽字符、双向文字的控制符。
pub fn hidden(c: char) -> bool {
    (c.is_control() && c != '\t')
        || matches!(c, '\u{AD}' | '\u{61C}' | '\u{180E}' | '\u{200B}'..='\u{200F}'
            | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}'
            | '\u{E0000}'..='\u{E007F}')
}

/// 路径写进提示里的样子：有空白、引号的加引号。带看不见的字符的不写：没有。
pub fn path_text(path: &std::path::Path) -> Option<String> {
    let p = path.to_str().filter(|p| !p.contains(hidden))?;
    Some(match (p.contains(char::is_whitespace), p.contains('"')) {
        (_, true) => format!("'{p}'"),
        (true, _) => format!("\"{p}\""),
        _ => p.to_string(),
    })
}

/// 贴进、拖进多行输入框的一个文件。
#[derive(Clone, PartialEq, Eq)]
pub enum Dropped {
    /// 本机的一个路径。
    Path(std::path::PathBuf),
    /// 只有内容（截图、从网页里拖出来的图）：名字、内容。
    Data(String, Vec<u8>),
}

impl Dropped {
    /// 看上去是不是图片：路径只看扩展名（不读盘），内容当图片送去再认。
    pub fn looks_like_image(&self) -> bool {
        let Dropped::Path(p) = self else { return true };
        let ext = p.extension().unwrap_or_default().to_ascii_lowercase();
        ["png", "jpg", "jpeg", "gif", "webp"]
            .iter()
            .any(|e| ext == *e)
    }

    pub fn name(&self) -> String {
        match self {
            Dropped::Data(name, _) => name.clone(),
            Dropped::Path(p) => p.file_name().unwrap_or_default().to_string_lossy().into(),
        }
    }
}

impl std::fmt::Debug for Dropped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Dropped::Path(p) => f.debug_tuple("Path").field(p).finish(),
            Dropped::Data(name, data) => write!(f, "Data({name:?}, {} bytes)", data.len()),
        }
    }
}

/// 取消（Esc、「取消」按钮）的动作名。
pub const CANCEL: &str = "cancel";
/// 现代输入框：切到 Agent 模式 / 终端模式；表单里用 `Choice { key: MODE_KEY }` 带着现在的模式。
pub const SH_MODE_AGENT: &str = "shell.mode.agent";
pub const SH_MODE_SHELL: &str = "shell.mode.shell";
pub const MODE_KEY: &str = "shell.mode";
/// 现代输入框：执行（回车、工具栏的 ↩）；上一条失败时的「交给 agent」「不用了」。
pub const SH_SEND: &str = "shell.send";
pub const SH_FIX: &str = "shell.fix";
pub const SH_DISMISS: &str = "shell.dismiss";

/// 这个选项画进失败提示条（只认它自己的两个按钮）。
pub fn in_fail_strip(action: &str) -> bool {
    action == SH_FIX || action == SH_DISMISS
}

/// 一次按钮按下：动作名与各输入项的当前值。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Submit {
    pub action: String,
    pub values: BTreeMap<String, String>,
}

impl Submit {
    pub fn text(&self, key: &str) -> String {
        self.values.get(key).cloned().unwrap_or_default()
    }

    /// 开关的值（`"1"` 为开）。
    pub fn on(&self, key: &str) -> bool {
        self.values.get(key).is_some_and(|v| v == "1")
    }
}

impl Form {
    /// 各输入项的初值：输入框的初始文字、开关（`"1"` / `"0"`）、选中的选项。
    pub fn defaults(&self) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for item in &self.items {
            // 设置行：值在它的控件里。
            let item = match item {
                Item::Row { control, .. } => control.as_ref(),
                other => other,
            };
            match item {
                Item::Input { key, initial, .. } => {
                    out.insert(key.clone(), initial.clone());
                }
                Item::Toggle { key, on, .. } => {
                    out.insert(key.clone(), if *on { "1" } else { "0" }.to_string());
                }
                Item::Slider { key, value, .. } => {
                    out.insert(key.clone(), number(*value));
                }
                Item::Select { key, selected, .. } => {
                    out.insert(key.clone(), selected.clone());
                }
                Item::KeyRecorder { key, current, .. } => {
                    out.insert(key.clone(), current.clone());
                }
                Item::Choice { key, selected, .. }
                | Item::Swatches { key, selected, .. }
                | Item::IconSelect { key, selected, .. } => {
                    out.insert(key.clone(), selected.clone());
                }
                Item::IconChips { key, selected, .. } => {
                    out.insert(key.clone(), selected.join("|"));
                }
                Item::Area {
                    key,
                    initial,
                    caret,
                    ..
                } => {
                    out.insert(key.clone(), initial.clone());
                    out.insert(CARET.into(), caret.to_string());
                }
                Item::Text(_)
                | Item::Muted(_)
                | Item::Section(_)
                | Item::Row { .. }
                | Item::Heading { .. }
                | Item::Danger(_)
                | Item::Mono(_)
                | Item::Chips(_)
                | Item::Pick { .. }
                | Item::ProviderRow { .. }
                | Item::Buttons(_) => {}
            }
        }
        out
    }

    /// 用户改过的值盖在初值上。只留这个表单里有的项。
    pub fn values(&self, edited: &BTreeMap<String, String>) -> BTreeMap<String, String> {
        let mut out = self.defaults();
        for (k, v) in out.iter_mut() {
            if let Some(e) = edited.get(k) {
                *v = e.clone();
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn submit_button_is_primary() {
        let mut f = Form {
            id: "x".into(),
            title: String::new(),
            items: vec![],
            status: None,
            buttons: vec![
                Button::new("取消", CANCEL),
                Button::new("改名", "rename"),
                Button::new("删", "rm").danger(),
            ],
            submit: "rename".into(),
            submit_shift: String::new(),
            change: String::new(),
            keys: vec![],
            bottom: false,
        };
        let kinds: Vec<ButtonKind> = f.buttons.iter().map(|b| f.kind_of(b)).collect();
        assert_eq!(
            kinds,
            [
                ButtonKind::Secondary,
                ButtonKind::Primary,
                ButtonKind::Danger
            ]
        );
        f.submit = CANCEL.into();
        assert_eq!(f.kind_of(&f.buttons[0]), ButtonKind::Secondary);
    }

    use super::*;

    fn form() -> Form {
        Form {
            id: "new".into(),
            title: "新建".into(),
            items: vec![
                Item::Text("说明".into()),
                Item::Input {
                    key: "branch".into(),
                    label: "分支名".into(),
                    initial: String::new(),
                },
                Item::Toggle {
                    key: "setup".into(),
                    label: "运行 setup".into(),
                    on: true,
                },
                Item::Choice {
                    key: "status".into(),
                    options: vec![("todo".into(), "待办".into())],
                    selected: "todo".into(),
                },
            ],
            status: None,
            buttons: vec![Button::new("新建", "submit"), Button::new("取消", CANCEL)],
            submit: "submit".into(),
            submit_shift: String::new(),
            change: String::new(),
            keys: Vec::new(),
            bottom: false,
        }
    }

    #[test]
    fn swatches_have_a_value() {
        let f = Form {
            items: vec![Item::Swatches {
                key: "theme".into(),
                options: vec![],
                selected: "暮色".into(),
                import: String::new(),
            }],
            ..form()
        };
        assert_eq!(f.defaults()["theme"], "暮色");
    }

    #[test]
    fn defaults_and_edits() {
        let f = form();
        let d = f.defaults();
        assert_eq!(d.len(), 3);
        assert_eq!(d["setup"], "1");
        assert_eq!(d["status"], "todo");
        let mut edited = BTreeMap::new();
        edited.insert("branch".to_string(), "feat/x".to_string());
        edited.insert("setup".to_string(), "0".to_string());
        // 别的表单留下的项不带进来
        edited.insert("path".to_string(), "/old".to_string());
        let s = Submit {
            action: "submit".into(),
            values: f.values(&edited),
        };
        assert_eq!(s.text("branch"), "feat/x");
        assert!(!s.on("setup"));
        assert_eq!(s.text("status"), "todo");
        assert!(!s.values.contains_key("path"));
        assert_eq!(s.text("missing"), "");
    }

    #[test]
    fn buttons() {
        let b = Button::new("强制删除", "remove:force")
            .danger()
            .enabled(false);
        assert!(b.danger && !b.enabled);
    }

    #[test]
    fn paths_are_written_so_an_agent_can_read_them() {
        let text = |p: &str| path_text(std::path::Path::new(p));
        assert_eq!(text("/a/b.txt").unwrap(), "/a/b.txt");
        assert_eq!(text("/a b/c.txt").unwrap(), "\"/a b/c.txt\"");
        assert_eq!(text("/a\"b c").unwrap(), "'/a\"b c'");
        assert!(text("/a\nb").is_none() && text("/a\u{202e}b").is_none());
        let image = |p: &str| Dropped::Path(p.into()).looks_like_image();
        assert!(image("/x/a.PNG") && !image("/x/png") && !image("/x/a.txt"));
    }
}

/// 滑块的值写成字：整数不带小数点，别的最多两位小数（0.25、1.2）。
pub fn number(v: f64) -> String {
    let r = (v * 100.0).round() / 100.0;
    if r.fract() == 0.0 {
        format!("{}", r as i64)
    } else {
        format!("{r}")
    }
}

#[cfg(test)]
mod number_tests {
    #[test]
    fn numbers_are_short() {
        assert_eq!(super::number(12.0), "12");
        assert_eq!(super::number(0.25), "0.25");
        assert_eq!(super::number(1.2000001), "1.2");
        assert_eq!(super::number(0.95), "0.95");
    }
}

#[cfg(test)]
mod strip_tests {
    /// 失败提示条只收它自己的两个按钮；补全候选等别的选项照常一行一行画。
    #[test]
    fn fail_strip_takes_only_its_actions() {
        assert!(super::in_fail_strip(super::SH_FIX));
        assert!(super::in_fail_strip(super::SH_DISMISS));
        assert!(!super::in_fail_strip("shell.pick:0"));
    }
}
