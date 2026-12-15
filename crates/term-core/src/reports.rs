//! 查询的应答（S4a 规格 6.4）：设备身份、状态报告、窗口大小。
//!
//! 原则：每一条应答都是程序可以依赖的事实。没实现的能力不声称有；宿主没告诉过的量（像素）不编；
//! 程序之前写进来的文字（标题之类）不原样送回输入——那是经典的注入面。

use crate::engine::CursorShape;
use crate::grid::Attrs;
use crate::parser::Params;
use crate::screen::Screen;
use crate::sgr::{self, Dialect};

/// DA1 的应答：VT220 一类（62），属性位只列真的有的——6 = 选择性擦除，21 = 水平滚动（左右边距、
/// SL / SR、DECIC / DECDC），22 = ANSI 颜色，28 = 矩形编辑。tmux 靠 21 与 28 决定用不用左右边距与矩形填充。
const PRIMARY_ATTRIBUTES: &[u8] = b"\x1b[?62;6;21;22;28c";

/// DA2 的应答 `CSI > 类别 ; 版本 ; 0 c`。类别 1 = VT220 一类（与 DA1 的 62 一致；低于 VT400，
/// 所以 DECXCPR 不带页号）。「版本」是相当于 xterm 的哪个补丁级别：程序拿它做判断——vim 在 >= 277 时
/// 才自动用 SGR 鼠标、>= 141 时才发 XTGETTCAP。277 是这两件事都成立的最低的数，别的终端（wezterm）也这么报。
const SECONDARY_ATTRIBUTES: &[u8] = b"\x1b[>1;277;0c";

/// DA3 的应答：单元号（出厂编号一类的东西），固定全零。
const TERTIARY_ATTRIBUTES: &[u8] = b"\x1bP!|00000000\x1b\\";

/// 我们给程序设的 `TERM`（`berth-session` / `berthd` 里设的就是它）。
const TERM_NAME: &str = "xterm-256color";

/// XTGETTCAP 一条请求里最多看这么多个名字（vim 一次问几十个；再多的不理）。
const MAX_CAPABILITIES: usize = 64;

/// XTGETTCAP 认得的名字（terminfo 的与 termcap 的写法都列）和它的值。只列确定为真的。
fn capability(name: &[u8]) -> Option<&'static str> {
    match name {
        b"TN" | b"name" => Some(TERM_NAME),
        b"Co" | b"colors" => Some("256"),
        // 真彩：每个通道 8 位。
        b"RGB" => Some("8/8/8"),
        _ => None,
    }
}

fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// 十六进制写的一个名字；不是合法的十六进制（或是空的）就没有。
fn unhex(text: &[u8]) -> Option<Vec<u8>> {
    if text.is_empty() || !text.len().is_multiple_of(2) {
        return None;
    }
    text.chunks(2)
        .map(|pair| Some(hex_digit(pair[0])? << 4 | hex_digit(pair[1])?))
        .collect()
}

fn hex(text: &[u8]) -> String {
    text.iter().map(|b| format!("{b:02X}")).collect()
}

impl Screen {
    /// 一条 DCS 请求：DECRQSS（`DCS $ q … ST`）或 XTGETTCAP（`DCS + q … ST`）。别的不应答。
    pub(crate) fn dcs_request(
        &mut self,
        params: &Params,
        private: Option<u8>,
        intermediates: &[u8],
        action: u8,
        data: &[u8],
    ) {
        if private.is_some() || !params.is_empty() || action != b'q' {
            return;
        }
        match intermediates {
            b"$" => self.report_setting(data),
            b"+" => self.report_capabilities(data),
            _ => {}
        }
    }

    /// DECRQSS：报某个设置现在的值，`DCS 1 $ r <值><请求> ST`（xterm 的写法：1 = 有效）。
    /// 不认识的请求答 `DCS 0 $ r ST`——**不带请求的原文**：应答是要进程序的输入的，把程序给的任意文字
    /// 送回去就是让它往输入里注入东西（CVE-2008-2383 出在这里）。应答里的「请求」是我们自己的常量。
    fn report_setting(&mut self, request: &[u8]) {
        let value = match request {
            // SGR：当前画笔。
            b"m" => Some((sgr::params_of(&self.pen(), Dialect::Report), "m")),
            // DECSTBM：上下边距。
            b"r" => {
                let (top, bottom) = self.scroll_region();
                Some((format!("{};{}", top + 1, bottom + 1), "r"))
            }
            // DECSCUSR：光标样式。
            b" q" => {
                let base = match self.cursor_shape {
                    CursorShape::Block => 1,
                    CursorShape::Underline => 3,
                    CursorShape::Bar => 5,
                };
                Some(((base + u8::from(!self.cursor_blink)).to_string(), " q"))
            }
            // DECSCA：画笔带不带保护属性。
            b"\"q" => {
                let on = self.pen().attrs.has(Attrs::PROTECTED);
                Some((u8::from(on).to_string(), "\"q"))
            }
            // DECSLRM：左右边距（没开左右边距模式时是整行）。
            b"s" => {
                let (left, right) = self.lr_margins().unwrap_or((0, self.grid.cols() - 1));
                Some((format!("{};{}", left + 1, right + 1), "s"))
            }
            // DECSACE：属性修改的范围（0 / 1 = 流，2 = 矩形），报程序设的那个数。
            b"*x" => Some((self.rect_extent.to_string(), "*x")),
            // DECSCL：一致性级别。我们不模拟级别，报的和 DA1 一致（62），7 位控制。
            b"\"p" => Some(("62;1".to_string(), "\"p")),
            _ => None,
        };
        match value {
            Some((value, request)) => {
                self.reply(format!("\x1bP1$r{value}{request}\x1b\\").as_bytes())
            }
            None => self.reply(b"\x1bP0$r\x1b\\"),
        }
    }

    /// XTGETTCAP：程序按名字问 terminfo / termcap 的值，名字与值都用十六进制写，名字之间用 `;` 隔开。
    /// 每个名字答一条：知道的 `DCS 1 + r <名字>=<值> ST`，不知道的 `DCS 0 + r ST`（同样不回显）。
    fn report_capabilities(&mut self, data: &[u8]) {
        for name in data.split(|&b| b == b';').take(MAX_CAPABILITIES) {
            let known = unhex(name).and_then(|n| capability(&n).map(|value| (n, value)));
            match known {
                Some((name, value)) => {
                    let reply = format!("\x1bP1+r{}={}\x1b\\", hex(&name), hex(value.as_bytes()));
                    self.reply(reply.as_bytes());
                }
                None => self.reply(b"\x1bP0+r\x1b\\"),
            }
        }
    }

    /// DA1（`CSI c`、DECID `ESC Z`）。
    pub(crate) fn report_primary_attributes(&mut self) {
        self.reply(PRIMARY_ATTRIBUTES);
    }

    /// DA2（`CSI > c`）。
    pub(crate) fn report_secondary_attributes(&mut self) {
        self.reply(SECONDARY_ATTRIBUTES);
    }

    /// DA3（`CSI = c`）。
    pub(crate) fn report_tertiary_attributes(&mut self) {
        self.reply(TERTIARY_ATTRIBUTES);
    }

    /// XTVERSION（`CSI > q`）：`DCS > | 名字 版本 ST`。
    pub(crate) fn report_version(&mut self) {
        let reply = format!("\x1bP>|Berth {}\x1b\\", env!("CARGO_PKG_VERSION"));
        self.reply(reply.as_bytes());
    }

    /// DSR（`CSI Ps n`）：5 = 状态（一切正常），6 = 光标位置。
    pub(crate) fn report_status(&mut self, what: u16) {
        match what {
            5 => self.reply(b"\x1b[0n"),
            6 => {
                let reply = format!("\x1b[{};{}R", self.reported_row(), self.reported_col());
                self.reply(reply.as_bytes());
            }
            _ => {}
        }
    }

    /// DEC 的 DSR（`CSI ? Ps n`）。除了光标位置，其余都是如实报「没有这个设备 / 就绪」。
    /// `id` 是第二个参数（只有内存校验和用它）。
    pub(crate) fn report_dec_status(&mut self, what: u16, id: u16) {
        match what {
            // DECXCPR。VT400 起应答的末尾多一个页号；我们报的类别低于它（见 SECONDARY_ATTRIBUTES）。
            6 => {
                let reply = format!("\x1b[?{};{}R", self.reported_row(), self.reported_col());
                self.reply(reply.as_bytes());
            }
            // 打印机：没有。
            15 => self.reply(b"\x1b[?13n"),
            // 用户自定义键（UDK）：没锁。
            25 => self.reply(b"\x1b[?20n"),
            // 键盘：布局不明（0）。VT300 起后面还有状态、VT400 起还有类型——我们报的类别是 VT220 一类，
            // 应答的形状跟着它（和 DECXCPR 不带页号是一回事）。
            26 => self.reply(b"\x1b[?27;0n"),
            // 定位器（DEC locator）：没有。
            53 | 55 => self.reply(b"\x1b[?53n"),
            // 定位器的类型：没有。
            56 => self.reply(b"\x1b[?57;0n"),
            // 宏空间（DECMSR）：0。
            62 => self.reply(b"\x1b[0*{"),
            // 内存校验和（DECCKSR）：`DCS Pid ! ~ 0000 ST`。
            63 => self.reply(format!("\x1bP{id}!~0000\x1b\\").as_bytes()),
            // 数据完整性：就绪，没有出过错。
            75 => self.reply(b"\x1b[?70n"),
            // 多会话：没有配置。
            85 => self.reply(b"\x1b[?83n"),
            _ => {}
        }
    }

    /// 窗口操作（XTWINOPS，`CSI Ps t`）里的报告：只答大小。
    /// 会动窗口的（移动、缩放、最小化……）不做；标题报告（20 / 21）不答——它会把程序写进来的文字送回输入；
    /// 窗口状态、位置、屏幕像素不答（窗口的事不归程序知道）。
    pub(crate) fn report_window(&mut self, what: u16, which2: u16) {
        let (rows, cols) = (u32::from(self.grid.rows()), u32::from(self.grid.cols()));
        let (cell_w, cell_h) = (u32::from(self.cell_px.0), u32::from(self.cell_px.1));
        let known = cell_w > 0 && cell_h > 0;
        let reply = match what {
            // 文字区的像素：高、宽。
            14 if known => format!("\x1b[4;{};{}t", rows * cell_h, cols * cell_w),
            // 一个单元格的像素：高、宽。
            16 if known => format!("\x1b[6;{cell_h};{cell_w}t"),
            // 文字区有几行几列。
            18 => format!("\x1b[8;{rows};{cols}t"),
            // 屏幕能放几行几列：对我们和文字区是一回事。
            19 => format!("\x1b[9;{rows};{cols}t"),
            // 标题栈：压、弹（不产生应答）。
            22 => return self.push_title(which2),
            23 => return self.pop_title(which2),
            _ => return,
        };
        self.reply(reply.as_bytes());
    }
}
