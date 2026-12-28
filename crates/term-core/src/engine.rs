//! TermEngine：把持有终端状态的一方（S1 起是 daemon，P0a 是客户端进程）与具体内核隔开。
//! P0a 子集，完整形态见 docs/01 第 1 节。

use crate::grid::{Attrs, CellText, CellWidth, Color, FullCell, Underline};
use crate::keys::KeyEvent;

/// 以后还会加事件，别的 crate 匹配时要留兜底分支。
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TermEvent {
    /// OSC 0 / 2 设置的标题（或标题栈弹出来的），控制字符已剥掉。
    Title(String),
    /// OSC 52：程序要往剪贴板里写东西（已经解了 base64；可能不是文本）。写不写由收事件的一方按策略定。
    Clipboard {
        selection: ClipboardSelection,
        data: Vec<u8>,
    },
    /// OSC 133：shell 集成标出的提示符、命令、输出的边界；命令结束时可能带退出码。
    Mark {
        kind: MarkKind,
        exit: Option<i32>,
    },
    /// OSC 7：程序所在的目录。`host` 可能是空的；是不是本机由收事件的一方判断。
    /// `path` 是绝对路径，已做百分号解码，没有控制字符与 `..`。
    Cwd {
        host: String,
        path: String,
    },
    Bell,
    /// OSC 7501 记录表变了（一次 `feed` 至多一个；新状态用 `Terminal::status` 读）。
    Status,
    /// OSC 9 通知的文本（控制字符已剥掉；`9;4;…` 这类第二段是数字的不产生）。
    Osc9(String),
    /// OSC 777 `notify;标题;正文` 与 OSC 99（单段）的通知（控制字符已剥掉）。
    Notify {
        title: String,
        body: String,
    },
}

/// 渲染器消费的单元格（计划 3）。字段不公开，S4 换成 8 字节 cell 与 style 表时访问器不变。
/// 颜色未解析：`Default` 与调色板索引由渲染器按主题解析，`inverse` 由渲染器交换前景背景。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RenderCell {
    text: CellText,
    fg: Color,
    bg: Color,
    underline_color: Color,
    attrs: Attrs,
    link: u16,
    width: CellWidth,
}

/// 一个单元格的完整样式（协议两端用它整体搬运：`RenderCell::style` 读，`RenderCell::styled` 造）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CellStyle {
    pub fg: Color,
    pub bg: Color,
    /// 下划线的颜色；`Default` = 跟前景色。
    pub underline_color: Color,
    pub bold: bool,
    pub faint: bool,
    pub italic: bool,
    pub blink: bool,
    pub inverse: bool,
    pub hidden: bool,
    pub strike: bool,
    pub overline: bool,
    pub underline: Underline,
    /// 超链接的编号；0 = 没有。
    pub link: u16,
}

impl RenderCell {
    /// 带完整样式的构造（`new` 只有颜色、粗体、反显）。文字的规则与 `new` 相同。
    pub fn styled(text: &str, style: &CellStyle, width: CellWidth) -> RenderCell {
        let mut cell = RenderCell::new(text, style.fg, style.bg, style.bold, style.inverse, width);
        for (on, flag) in [
            (style.faint, Attrs::FAINT),
            (style.italic, Attrs::ITALIC),
            (style.blink, Attrs::BLINK),
            (style.hidden, Attrs::HIDDEN),
            (style.strike, Attrs::STRIKE),
            (style.overline, Attrs::OVERLINE),
        ] {
            cell.attrs.set(flag, on);
        }
        cell.attrs.underline = style.underline;
        cell.underline_color = style.underline_color;
        cell.link = style.link;
        cell
    }

    /// 这一格的完整样式。
    pub fn style(&self) -> CellStyle {
        CellStyle {
            fg: self.fg,
            bg: self.bg,
            underline_color: self.underline_color,
            bold: self.bold(),
            faint: self.faint(),
            italic: self.italic(),
            blink: self.blink(),
            inverse: self.inverse(),
            hidden: self.hidden(),
            strike: self.strike(),
            overline: self.overline(),
            underline: self.underline(),
            link: self.link,
        }
    }

    /// 由各字段构造（客户端从屏幕增量还原网格用，S1b）。`text` 为空且不是宽字符尾格时当作
    /// 空格；超过字素簇上限（31 字节）的码点丢弃，与内核里的 cell 一致。
    pub fn new(
        text: &str,
        fg: Color,
        bg: Color,
        bold: bool,
        inverse: bool,
        width: CellWidth,
    ) -> RenderCell {
        let text = if text.is_empty() {
            if width == CellWidth::WideTail {
                CellText::EMPTY
            } else {
                CellText::SPACE
            }
        } else {
            let mut t = CellText::EMPTY;
            for c in text.chars() {
                if !t.push(c) {
                    break;
                }
            }
            t
        };
        let mut attrs = Attrs::NONE;
        attrs.set(Attrs::BOLD, bold);
        attrs.set(Attrs::INVERSE, inverse);
        RenderCell {
            text,
            fg,
            bg,
            underline_color: Color::Default,
            attrs,
            link: 0,
            width,
        }
    }

    pub(crate) fn from_cell(cell: FullCell) -> RenderCell {
        RenderCell {
            text: cell.text,
            fg: cell.pen.fg,
            bg: cell.pen.bg,
            underline_color: cell.pen.underline_color,
            // 保护属性不画出来：两格只差它时渲染上是同一格。
            attrs: cell.pen.attrs.visible(),
            link: cell.pen.link,
            width: cell.width,
        }
    }

    /// 这个 cell 的字素簇：基础字符加上并入它的零宽码点。
    /// 空白 cell 是 `" "`，宽字符尾部占位（`CellWidth::WideTail`）是 `""`。
    pub fn text(&self) -> &str {
        self.text.as_str()
    }

    pub fn fg(&self) -> Color {
        self.fg
    }

    pub fn bg(&self) -> Color {
        self.bg
    }

    pub fn bold(&self) -> bool {
        self.attrs.has(Attrs::BOLD)
    }

    pub fn inverse(&self) -> bool {
        self.attrs.has(Attrs::INVERSE)
    }

    /// 淡色（SGR 2）。
    pub fn faint(&self) -> bool {
        self.attrs.has(Attrs::FAINT)
    }

    pub fn italic(&self) -> bool {
        self.attrs.has(Attrs::ITALIC)
    }

    pub fn blink(&self) -> bool {
        self.attrs.has(Attrs::BLINK)
    }

    /// 隐藏（SGR 8）：字不画，背景照画。
    pub fn hidden(&self) -> bool {
        self.attrs.has(Attrs::HIDDEN)
    }

    /// 删除线。
    pub fn strike(&self) -> bool {
        self.attrs.has(Attrs::STRIKE)
    }

    pub fn overline(&self) -> bool {
        self.attrs.has(Attrs::OVERLINE)
    }

    pub fn underline(&self) -> Underline {
        self.attrs.underline
    }

    /// 下划线的颜色；`Default` = 跟前景色。
    pub fn underline_color(&self) -> Color {
        self.underline_color
    }

    /// 属于哪个超链接：`TermEngine::link` 用的编号，0 = 没有。
    pub fn link(&self) -> u16 {
        self.link
    }

    pub fn width(&self) -> CellWidth {
        self.width
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RenderGrid {
    pub cols: u16,
    pub rows: u16,
    pub cells: Vec<RenderCell>,
    pub cursor: Option<(u16, u16)>,
}

impl RenderGrid {
    pub fn cell(&self, x: u16, y: u16) -> &RenderCell {
        &self.cells[y as usize * self.cols as usize + x as usize]
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScreenDelta {
    pub dirty_rows: Vec<u16>,
    pub cursor: Option<(u16, u16)>,
}

/// OSC 52 写哪一个：系统剪贴板，还是 X11 的「主选区」（鼠标选中即复制的那个）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardSelection {
    Clipboard,
    Primary,
}

/// OSC 133 的四种标记。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    /// A：提示符开始。
    PromptStart,
    /// B：提示符结束、命令开始（用户输入的部分）。
    CommandStart,
    /// C：命令的输出开始。
    OutputStart,
    /// D：命令结束。
    CommandEnd,
}

/// 光标的形状（DECSCUSR）。闪不闪在 `Modes::cursor_blink`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Bar,
}

/// 鼠标上报级别（`?1000` / `?1002` / `?1003`，互斥）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseTracking {
    #[default]
    Off,
    Normal,
    Button,
    Any,
}

/// 鼠标坐标编码（`?1006` / `?1015`）：后设置的生效；关闭只在与当前一致时才回到默认。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MouseEncoding {
    #[default]
    Default,
    Sgr,
    Urxvt,
}

/// attach 需要恢复的终端模式（S1 规格 5.6）。`Default` 是终端刚启动时的状态。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Modes {
    pub alt_screen: bool,
    pub app_cursor: bool,
    pub cursor_hidden: bool,
    pub bracketed_paste: bool,
    pub mouse: MouseTracking,
    pub mouse_encoding: MouseEncoding,
    pub focus_reporting: bool,
    /// 备用屏里滚轮该变成方向键（`?1007`，默认开）。主屏时恒为假。
    pub alternate_scroll: bool,
    /// DEC 2026 同步输出进行中：程序在批量重画，客户端暂不取屏幕（S1b）。attach 不恢复它。
    pub synchronized_output: bool,
    /// 当前屏 Kitty 键盘标志栈的栈顶（空栈为 0）。
    pub kitty_flags: u32,
    /// modifyOtherKeys 级别（0 = 关）。
    pub modify_other_keys: u8,
    /// 插入模式（IRM）。
    pub insert: bool,
    /// LNM：换行同时回到行首。
    pub newline: bool,
    /// 原点模式（DECOM）。
    pub origin: bool,
    /// 自动换行（DECAWM）被关掉了（默认是开的）。
    pub autowrap_off: bool,
    /// 小键盘的应用模式。
    pub app_keypad: bool,
    /// 退格键发 BS 而不是 DEL（DECBKM，`?67`）。
    pub backarrow_bs: bool,
    /// 整屏反显（DECSCNM）。
    pub reverse_video: bool,
    /// 光标闪烁（`?12`，或 DECSCUSR 选了闪烁的样式）。
    pub cursor_blink: bool,
    /// 光标的形状（DECSCUSR）。
    pub cursor_shape: CursorShape,
    /// 形状是程序用 DECSCUSR 1–6 明说的；false = 默认（没设或 DECSCUSR 0），界面可以照外观设置画。
    pub cursor_explicit: bool,
    /// 制表位不是默认的每 8 列（程序自己设过）。
    pub custom_tabs: bool,
    /// 左右边距模式（`?69`）开着时的左右边距（0 起，闭区间）。
    pub lr_margins: Option<(u16, u16)>,
    /// 反向折行（`?45`）与它的扩展版（`?1045`）。
    pub reverse_wrap: bool,
    pub reverse_wrap_ext: bool,
    /// 模式 2027：按字素簇算宽度。
    pub grapheme_clusters: bool,
}

pub trait TermEngine: Send {
    /// 喂入 PTY 输出，产生的事件追加到 `out`。
    /// 一次调用至多追加一个 `Bell` 和一个 `Title`（取最后一次设置的标题）。
    fn feed(&mut self, bytes: &[u8], out: &mut Vec<TermEvent>);
    /// 需要写回 PTY 的应答（DA、DSR……），按产生顺序。
    /// 未取走的应答最多缓冲 4096 字节，放不下的应答整条丢弃。
    fn take_replies(&mut self) -> Vec<u8>;
    /// 尺寸被夹到 `1..=MAX_COLS` × `1..=MAX_ROWS`；实际生效的值用 `size` 读取。
    fn resize(&mut self, cols: u16, rows: u16);
    /// 宿主告诉内核一个单元格有多少像素（宽, 高）；(0, 0) = 不知道。程序问文字区的像素大小时用。
    fn set_cell_pixels(&mut self, width: u16, height: u16);
    /// 宿主告诉内核主题里的默认前景、背景、光标色：程序查询（OSC 10 / 11 / 12）时答的是用户实际看到的颜色。
    fn set_default_colors(&mut self, fg: (u8, u8, u8), bg: (u8, u8, u8), cursor: (u8, u8, u8));
    /// 程序改过的颜色（OSC 4 / 10–12）：渲染时盖在主题上面。
    fn colors(&self) -> &crate::palette::Palette;
    /// 单元格里的链接编号（`RenderCell::link`）对应的超链接；0 与不存在的编号没有。
    fn link(&self, id: u16) -> Option<crate::links::Link<'_>>;
    /// 滚动历史现在有多少。
    fn scrollback(&self) -> crate::history::ScrollbackStats;
    /// 滚动历史里的第 `index` 行（0 = 最旧的），按现在的屏幕宽度给。
    fn history_row(&self, index: usize) -> Option<crate::history::HistoryRow>;
    /// 当前的 (cols, rows)。
    fn size(&self) -> (u16, u16);
    /// P0a：可见区域全量。
    fn snapshot(&self) -> RenderGrid;
    /// 把第 y 行写进 `out`（先清空）；y 越界时 `out` 为空。
    /// 配合 `take_delta` 的脏行号使用，不必每帧取整屏快照。
    fn snapshot_row(&self, y: u16, out: &mut Vec<RenderCell>);
    /// 自上次调用以来的脏行；没有变化时返回 None。调用即清除脏标记，所以只支持单个消费者。
    fn take_delta(&mut self) -> Option<ScreenDelta>;
    fn encode_key(&self, ev: &KeyEvent) -> Vec<u8>;
    /// 一次鼠标事件按当前的上报级别与编码写成字节。`None`：程序没开鼠标上报（事件归窗口自己：
    /// 选区、滚动），或者这个事件不该报（同一格里的重复移动等）。要记住上一次的位置，所以是 `&mut`。
    fn encode_mouse(&mut self, ev: &crate::mouse::MouseEvent) -> Option<Vec<u8>>;
    /// 窗口得到 / 失去焦点：程序开了焦点上报（`?1004`）才有字节。
    fn encode_focus(&self, focused: bool) -> Option<Vec<u8>>;
    /// 当前的终端模式。
    fn modes(&self) -> Modes;
    fn encode_paste(&self, text: &str) -> Vec<u8>;
}
