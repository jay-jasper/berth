//! 查询的应答（S4a 规格 6.4）：设备身份、状态报告、窗口大小。
//!
//! 原则：每一条应答都是程序可以依赖的事实。没实现的能力不声称有；宿主没告诉过的量（像素）不编；
//! 程序之前写进来的文字（标题之类）不原样送回输入——那是经典的注入面。

use crate::screen::Screen;

/// DA1 的应答：VT220 一类（62），属性位只列真的有的——6 = 选择性擦除，22 = ANSI 颜色。
const PRIMARY_ATTRIBUTES: &[u8] = b"\x1b[?62;6;22c";

/// DA2 的应答 `CSI > 类别 ; 版本 ; 0 c`。类别 1 = VT220 一类（与 DA1 的 62 一致；低于 VT400，
/// 所以 DECXCPR 不带页号）。「版本」是相当于 xterm 的哪个补丁级别：程序拿它做判断——vim 在 >= 277 时
/// 才自动用 SGR 鼠标、>= 141 时才发 XTGETTCAP。277 是这两件事都成立的最低的数，别的终端（wezterm）也这么报。
const SECONDARY_ATTRIBUTES: &[u8] = b"\x1b[>1;277;0c";

/// DA3 的应答：单元号（出厂编号一类的东西），固定全零。
const TERTIARY_ATTRIBUTES: &[u8] = b"\x1bP!|00000000\x1b\\";

impl Screen {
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
                let reply = format!("\x1b[{};{}R", self.reported_row(), self.x + 1);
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
                let reply = format!("\x1b[?{};{}R", self.reported_row(), self.x + 1);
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
    pub(crate) fn report_window(&mut self, what: u16) {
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
            _ => return,
        };
        self.reply(reply.as_bytes());
    }
}
