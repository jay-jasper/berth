//! VT 状态机（Paul Williams DEC 解析器的子集，docs/01 第 2.2 节）+ UTF-8 增量解码。
//! UTF-8 下 0x80–0x9F 不解释为 C1；解码出的 U+0080–U+009F 也不交给 `print`。
//! CSI 参数按 `;` 分组，`:` 分隔的子参数留在同一组里（docs/01 第 2.3 节）。

pub const MAX_PARAMS: usize = 32;
pub const MAX_INTERMEDIATES: usize = 2;
pub const MAX_OSC: usize = 4096;
/// OSC 52（剪贴板）单独的上限：100 KiB 的内容写成 base64，再加上前面的 `52;c;`。
pub const MAX_OSC_CLIPBOARD: usize = 137 * 1024;
/// DCS 的数据（不含头与 ST）。S4a 里的 DCS（DECRQSS、XTGETTCAP）都很短。
pub const MAX_DCS: usize = 4096;
/// APC 的数据；终端图片的命令（以 `G` 开头）另有上限。
pub const MAX_APC: usize = 4096;
/// 一条图片命令。规范要客户端按 4096 字节分块，但不分块的脚本很常见。
pub const MAX_APC_GRAPHICS: usize = 1024 * 1024;
/// 字符串的缓冲用完之后最多留这么大：收过一张大图的 pane 不一直占着 1 MiB。
const KEEP_STRING: usize = 64 * 1024;

/// CSI 参数：扁平存储，位掩码标记「与前一个值同组」的子参数。
/// 空参数记为 0；超过 `MAX_PARAMS` 的值丢弃并置 `overflowed`。
#[derive(Clone, Debug, Default)]
pub struct Params {
    values: [u16; MAX_PARAMS],
    sub_mask: u32,
    len: u8,
    overflow: bool,
}

impl Params {
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 序列里的参数个数超过了 `MAX_PARAMS`，多出的已丢弃。
    pub fn overflowed(&self) -> bool {
        self.overflow
    }

    /// 按组遍历：每组是一个非空切片，`[0]` 是主参数，其余是它的冒号子参数。
    pub fn groups(&self) -> Groups<'_> {
        Groups {
            params: self,
            pos: 0,
        }
    }

    /// 第 i 组的主参数。
    pub fn main(&self, i: usize) -> Option<u16> {
        self.groups().nth(i).map(|g| g[0])
    }

    fn clear(&mut self) {
        self.sub_mask = 0;
        self.len = 0;
        self.overflow = false;
    }

    fn push(&mut self, value: u16, sub: bool) {
        let i = self.len as usize;
        if i == MAX_PARAMS {
            self.overflow = true;
            return;
        }
        self.values[i] = value;
        if sub {
            self.sub_mask |= 1 << i;
        }
        self.len += 1;
    }
}

pub struct Groups<'a> {
    params: &'a Params,
    pos: usize,
}

impl<'a> Iterator for Groups<'a> {
    type Item = &'a [u16];

    fn next(&mut self) -> Option<&'a [u16]> {
        let len = self.params.len as usize;
        if self.pos >= len {
            return None;
        }
        let start = self.pos;
        let mut end = start + 1;
        while end < len && self.params.sub_mask & (1 << end) != 0 {
            end += 1;
        }
        self.pos = end;
        Some(&self.params.values[start..end])
    }
}

pub trait Perform {
    fn print(&mut self, c: char);
    /// 一串可打印的 ASCII（0x20–0x7E，不空）。和逐个调 `print` 是一回事，只是可以做得更快。
    fn print_ascii(&mut self, text: &[u8]) {
        for &b in text {
            self.print(char::from(b));
        }
    }
    fn execute(&mut self, byte: u8);
    fn csi_dispatch(
        &mut self,
        params: &Params,
        private: Option<u8>,
        intermediates: &[u8],
        action: u8,
    );
    fn esc_dispatch(&mut self, intermediates: &[u8], byte: u8);
    /// 一条完整的 OSC（不含结束符）。`bell`：它是用 BEL 结束的（否则是 ST）——应答要用同样的结束符。
    fn osc_dispatch(&mut self, data: &[u8], bell: bool);
    /// 一条完整的 DCS：头（参数、私有标记、中间字节、终结字节）和数据（不含 ST）。
    /// 头不合法或数据超过 `MAX_DCS` 的不会到这里。
    fn dcs_dispatch(
        &mut self,
        params: &Params,
        private: Option<u8>,
        intermediates: &[u8],
        action: u8,
        data: &[u8],
    );
    /// 一条完整的 APC 的数据（不含 ST）；超过 `MAX_APC` 的不会到这里。
    fn apc_dispatch(&mut self, data: &[u8]);
    /// 一条图片命令没收全就丢了：`too_big` = 超过了上限，否则是被打断了（CAN、别的转义序列）。
    /// `data` 是收到的开头部分。正在拼的图缺了一块，拼不成了。
    fn graphics_dropped(&mut self, _data: &[u8], _too_big: bool) {}
}

fn printable(b: u8) -> bool {
    (0x20..=0x7E).contains(&b)
}

/// 开头有多少个可打印的 ASCII 字节。
fn printable_run(bytes: &[u8]) -> usize {
    // 十六个一组一起看（不提前退出，编译器能用上向量指令），最后不满的、断在中间的再逐个数。
    let whole = bytes
        .as_chunks::<16>()
        .0
        .iter()
        .take_while(|chunk| chunk.iter().fold(true, |ok, b| ok & printable(*b)))
        .count()
        * 16;
    let tail = bytes[whole..].iter().take_while(|b| printable(**b)).count();
    whole + tail
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    EscapeIntermediate,
    CsiEntry,
    CsiParam,
    CsiIntermediate,
    CsiIgnore,
    /// DCS 的头：和 CSI 一样的参数 / 中间字节，终结字节之后进 `DcsPassthrough`。
    DcsEntry,
    DcsParam,
    DcsIntermediate,
    /// DCS 的数据，到 ST 为止。
    DcsPassthrough,
    /// 头不合法的 DCS：吞到 ST。
    DcsIgnore,
    OscString,
    ApcString,
    /// SOS / PM：吞到 ST，不分派。
    StringIgnore,
}

impl State {
    /// 字符串状态：里面的 ESC 要先看下一个字节是不是 `\`（ST）。
    fn is_string(self) -> bool {
        matches!(
            self,
            State::DcsPassthrough
                | State::DcsIgnore
                | State::OscString
                | State::ApcString
                | State::StringIgnore
        )
    }
}

#[derive(Clone, Default)]
struct Utf8Decoder {
    buf: [u8; 4],
    len: u8,
    need: u8,
}

impl Utf8Decoder {
    fn pending(&self) -> bool {
        self.need > 0
    }

    fn reset(&mut self) {
        self.len = 0;
        self.need = 0;
    }

    /// 喂入一个 >= 0x80 的字节；凑齐一个字符时调用 `out`，非法序列输出 U+FFFD。
    fn push(&mut self, b: u8, out: &mut dyn FnMut(char)) {
        if self.need > 0 {
            if b & 0xC0 == 0x80 {
                self.buf[self.len as usize] = b;
                self.len += 1;
                self.need -= 1;
                if self.need == 0 {
                    let bytes = &self.buf[..self.len as usize];
                    let c = std::str::from_utf8(bytes)
                        .ok()
                        .and_then(|s| s.chars().next())
                        .unwrap_or('\u{FFFD}');
                    self.len = 0;
                    out(c);
                }
                return;
            }
            self.reset();
            out('\u{FFFD}');
        }
        let need = match b {
            0xC2..=0xDF => 1,
            0xE0..=0xEF => 2,
            0xF0..=0xF4 => 3,
            _ => {
                out('\u{FFFD}');
                return;
            }
        };
        self.buf[0] = b;
        self.len = 1;
        self.need = need;
    }
}

#[derive(Clone)]
pub struct Parser {
    state: State,
    params: Params,
    cur_param: Option<u32>,
    cur_is_sub: bool,
    has_params: bool,
    private: Option<u8>,
    intermediates: Vec<u8>,
    intermediates_overflow: bool,
    /// 正在收的字符串（OSC / DCS / APC 的数据）。
    string: Vec<u8>,
    string_overflow: bool,
    /// DCS 的终结字节（头走完时记下，数据收完一起分派）。
    dcs_action: u8,
    esc_in_string: bool,
    utf8: Utf8Decoder,
    /// 上次回到「空闲」（Ground 且没有半个 UTF-8 字符）以来收到的字节。
    in_flight: Vec<u8>,
    in_flight_overflow: bool,
}

/// `in_flight` 的上限：超长的 OSC / DCS 不再记录（attach 时放弃附上它）。
const MAX_IN_FLIGHT: usize = 64 * 1024;

impl Default for Parser {
    fn default() -> Self {
        Parser::new()
    }
}

impl Parser {
    pub fn new() -> Parser {
        Parser {
            state: State::Ground,
            params: Params::default(),
            cur_param: None,
            cur_is_sub: false,
            has_params: false,
            private: None,
            intermediates: Vec::with_capacity(MAX_INTERMEDIATES),
            intermediates_overflow: false,
            string: Vec::new(),
            string_overflow: false,
            dcs_action: 0,
            esc_in_string: false,
            utf8: Utf8Decoder::default(),
            in_flight: Vec::new(),
            in_flight_overflow: false,
        }
    }

    pub fn feed<P: Perform>(&mut self, p: &mut P, bytes: &[u8]) {
        let mut rest = bytes;
        while let Some((&b, tail)) = rest.split_first() {
            // 最常见的一段：一串普通的字。这时没有走到一半的序列，`in_flight` 是空的。
            if self.state == State::Ground && printable(b) && !self.utf8.pending() {
                let (text, after) = rest.split_at(printable_run(rest));
                p.print_ascii(text);
                rest = after;
                continue;
            }
            rest = tail;
            self.advance(p, b);
            if matches!(self.state, State::Ground) && !self.utf8.pending() {
                self.in_flight.clear();
                self.in_flight_overflow = false;
            } else if self.in_flight.len() < MAX_IN_FLIGHT {
                self.in_flight.push(b);
            } else {
                self.in_flight_overflow = true;
            }
        }
    }

    /// 还没走完的序列的字节。太长、没全记下来的：只给开头的两个字节，让接着来的数据在外层终端里
    /// 仍然被当成一个字符串吞掉（不给的话整张图的 base64 会当文字打出来）。图片命令（APC）换成 SOS，
    /// 免得外层把半截数据当成一条命令。
    pub fn in_flight(&self) -> &[u8] {
        if self.in_flight_overflow {
            // 停在字符串里的 ESC 上时也带上它：接下来的 `\` 才能结束这个字符串。
            match (self.in_flight.get(..2), self.esc_in_string) {
                (Some(b"\x1b_"), false) => b"\x1bX",
                (Some(b"\x1b_"), true) => b"\x1bX\x1b",
                (Some(b"\x1b]"), true) => b"\x1b]\x1b",
                (Some(b"\x1bP"), true) => b"\x1bP\x1b",
                (Some(intro), _) => intro,
                (None, _) => &[],
            }
        } else {
            &self.in_flight
        }
    }

    fn clear(&mut self) {
        self.params.clear();
        self.cur_param = None;
        self.cur_is_sub = false;
        self.has_params = false;
        self.private = None;
        self.intermediates.clear();
        self.intermediates_overflow = false;
    }

    fn enter_escape(&mut self) {
        self.clear();
        self.esc_in_string = false;
        self.state = State::Escape;
    }

    fn flush_utf8<P: Perform>(&mut self, p: &mut P) {
        if self.utf8.pending() {
            self.utf8.reset();
            p.print('\u{FFFD}');
        }
    }

    /// 中间字节最多保留 `MAX_INTERMEDIATES` 个；超出后整条序列在分派时丢弃。
    fn push_intermediate(&mut self, b: u8) {
        if self.intermediates.len() < MAX_INTERMEDIATES {
            self.intermediates.push(b);
        } else {
            self.intermediates_overflow = true;
        }
    }

    fn push_param(&mut self) {
        let v = self.cur_param.take().unwrap_or(0);
        self.params.push(v as u16, self.cur_is_sub);
    }

    fn param_byte(&mut self, b: u8) {
        self.has_params = true;
        if b.is_ascii_digit() {
            let v = self.cur_param.unwrap_or(0) * 10 + (b - b'0') as u32;
            self.cur_param = Some(v.min(u16::MAX as u32));
        } else {
            self.push_param();
            self.cur_is_sub = b == b':';
        }
    }

    fn dispatch_csi<P: Perform>(&mut self, p: &mut P, action: u8) {
        if self.has_params {
            self.push_param();
        }
        if !self.intermediates_overflow {
            p.csi_dispatch(&self.params, self.private, &self.intermediates, action);
        }
        self.state = State::Ground;
    }

    fn dispatch_esc<P: Perform>(&mut self, p: &mut P, byte: u8) {
        if !self.intermediates_overflow {
            p.esc_dispatch(&self.intermediates, byte);
        }
        self.state = State::Ground;
    }

    fn advance<P: Perform>(&mut self, p: &mut P, b: u8) {
        // CAN / SUB：任何状态下回到 Ground，未完成的序列或字符串整条丢弃。
        if matches!(b, 0x18 | 0x1A) && self.state != State::Ground {
            self.drop_graphics(p, false);
            self.esc_in_string = false;
            self.state = State::Ground;
            return;
        }
        if b == 0x1B && !self.state.is_string() {
            self.flush_utf8(p);
            self.enter_escape();
            return;
        }
        match self.state {
            State::Ground => self.ground(p, b),
            State::Escape => match b {
                0x20..=0x2F => {
                    self.push_intermediate(b);
                    self.state = State::EscapeIntermediate;
                }
                b'[' => {
                    self.clear();
                    self.state = State::CsiEntry;
                }
                b']' => self.enter_string(State::OscString),
                b'P' => {
                    self.clear();
                    self.state = State::DcsEntry;
                }
                b'_' => self.enter_string(State::ApcString),
                b'X' | b'^' => self.enter_string(State::StringIgnore),
                0x30..=0x7E => self.dispatch_esc(p, b),
                0x00..=0x1F => p.execute(b),
                0x7F => {}
                _ => self.abort_to_ground(p, b),
            },
            State::EscapeIntermediate => match b {
                0x20..=0x2F => self.push_intermediate(b),
                0x30..=0x7E => self.dispatch_esc(p, b),
                0x00..=0x1F => p.execute(b),
                0x7F => {}
                _ => self.abort_to_ground(p, b),
            },
            State::CsiEntry => match b {
                0x3C..=0x3F => {
                    self.private = Some(b);
                    self.state = State::CsiParam;
                }
                b'0'..=b'9' | b';' | b':' => {
                    self.param_byte(b);
                    self.state = State::CsiParam;
                }
                0x20..=0x2F => {
                    self.push_intermediate(b);
                    self.state = State::CsiIntermediate;
                }
                0x40..=0x7E => self.dispatch_csi(p, b),
                0x00..=0x1F => p.execute(b),
                0x7F => {}
                _ => self.abort_to_ground(p, b),
            },
            State::CsiParam => match b {
                b'0'..=b'9' | b';' | b':' => self.param_byte(b),
                0x3C..=0x3F => self.state = State::CsiIgnore,
                0x20..=0x2F => {
                    self.push_intermediate(b);
                    self.state = State::CsiIntermediate;
                }
                0x40..=0x7E => self.dispatch_csi(p, b),
                0x00..=0x1F => p.execute(b),
                0x7F => {}
                _ => self.abort_to_ground(p, b),
            },
            State::CsiIntermediate => match b {
                0x20..=0x2F => self.push_intermediate(b),
                0x30..=0x3F => self.state = State::CsiIgnore,
                0x40..=0x7E => self.dispatch_csi(p, b),
                0x00..=0x1F => p.execute(b),
                0x7F => {}
                _ => self.abort_to_ground(p, b),
            },
            State::CsiIgnore => match b {
                0x40..=0x7E => self.state = State::Ground,
                0x00..=0x1F => p.execute(b),
                0x20..=0x3F | 0x7F => {}
                _ => self.abort_to_ground(p, b),
            },
            // DCS 的头：C0 不执行（vt100.net 的状态图里 dcs_entry / dcs_param / dcs_intermediate 都忽略它）。
            State::DcsEntry => match b {
                0x3C..=0x3F => {
                    self.private = Some(b);
                    self.state = State::DcsParam;
                }
                b'0'..=b'9' | b';' | b':' => {
                    self.param_byte(b);
                    self.state = State::DcsParam;
                }
                0x20..=0x2F => {
                    self.push_intermediate(b);
                    self.state = State::DcsIntermediate;
                }
                0x40..=0x7E => self.enter_dcs_data(b),
                0x00..=0x1F | 0x7F => {}
                _ => self.abort_to_ground(p, b),
            },
            State::DcsParam => match b {
                b'0'..=b'9' | b';' | b':' => self.param_byte(b),
                0x3C..=0x3F => self.enter_string(State::DcsIgnore),
                0x20..=0x2F => {
                    self.push_intermediate(b);
                    self.state = State::DcsIntermediate;
                }
                0x40..=0x7E => self.enter_dcs_data(b),
                0x00..=0x1F | 0x7F => {}
                _ => self.abort_to_ground(p, b),
            },
            State::DcsIntermediate => match b {
                0x20..=0x2F => self.push_intermediate(b),
                0x30..=0x3F => self.enter_string(State::DcsIgnore),
                0x40..=0x7E => self.enter_dcs_data(b),
                0x00..=0x1F | 0x7F => {}
                _ => self.abort_to_ground(p, b),
            },
            State::DcsPassthrough
            | State::DcsIgnore
            | State::OscString
            | State::ApcString
            | State::StringIgnore => self.string_byte(p, b),
        }
    }

    /// 序列走到一半来了一个非 ASCII 字节：序列作废，这个字节按普通文字处理（不吞字、不留下半个字符）。
    fn abort_to_ground<P: Perform>(&mut self, p: &mut P, b: u8) {
        self.state = State::Ground;
        self.ground(p, b);
    }

    fn enter_string(&mut self, state: State) {
        self.string.clear();
        self.string_overflow = false;
        self.state = state;
    }

    /// DCS 的头走完了：参数收尾，中间字节太多的整条忽略，其余开始收数据。
    fn enter_dcs_data(&mut self, action: u8) {
        if self.has_params {
            self.push_param();
            self.has_params = false;
        }
        self.dcs_action = action;
        let state = if self.intermediates_overflow {
            State::DcsIgnore
        } else {
            State::DcsPassthrough
        };
        self.enter_string(state);
    }

    fn finish_string<P: Perform>(&mut self, p: &mut P, bell: bool) {
        // 超过上限的字符串整条丢弃，不做截断分派。
        if !self.string_overflow {
            match self.state {
                State::OscString => p.osc_dispatch(&self.string, bell),
                State::ApcString => p.apc_dispatch(&self.string),
                State::DcsPassthrough => p.dcs_dispatch(
                    &self.params,
                    self.private,
                    &self.intermediates,
                    self.dcs_action,
                    &self.string,
                ),
                _ => {}
            }
        } else {
            self.drop_graphics(p, true);
        }
        if self.string.capacity() > KEEP_STRING {
            self.string = Vec::new();
        }
        self.state = State::Ground;
    }

    /// 正在收的是图片命令的话，告诉对方它丢了。
    fn drop_graphics<P: Perform>(&self, p: &mut P, too_big: bool) {
        if self.state == State::ApcString
            && let Some(data) = self.string.strip_prefix(b"G")
        {
            p.graphics_dropped(data, too_big);
        }
    }

    fn string_byte<P: Perform>(&mut self, p: &mut P, b: u8) {
        if self.esc_in_string {
            self.esc_in_string = false;
            if b == b'\\' {
                self.finish_string(p, false);
            } else {
                self.drop_graphics(p, false);
                self.enter_escape();
                self.advance(p, b);
            }
            return;
        }
        let limit = match self.state {
            // 剪贴板的内容比别的 OSC 长得多（一屏代码）。看前三个字节就知道是不是它。
            State::OscString if self.string.starts_with(b"52;") => MAX_OSC_CLIPBOARD,
            State::OscString => MAX_OSC,
            State::DcsPassthrough => MAX_DCS,
            State::ApcString if self.string.starts_with(b"G") => MAX_APC_GRAPHICS,
            State::ApcString => MAX_APC,
            // 不收数据的字符串。
            _ => 0,
        };
        match b {
            0x1B => self.esc_in_string = true,
            // BEL 只结束 OSC（xterm 的写法）；在 DCS / APC 里它是数据。
            0x07 if self.state == State::OscString => self.finish_string(p, true),
            _ if limit == 0 => {}
            _ => {
                if self.string.len() < limit {
                    self.string.push(b);
                } else {
                    self.string_overflow = true;
                }
            }
        }
    }

    fn ground<P: Perform>(&mut self, p: &mut P, b: u8) {
        match b {
            0x00..=0x1F | 0x7F => {
                self.flush_utf8(p);
                if b != 0x7F {
                    p.execute(b);
                }
            }
            0x20..=0x7E => {
                self.flush_utf8(p);
                p.print(b as char);
            }
            _ => self.utf8.push(b, &mut |c| {
                // C1 控制码点只接受 ESC + 0x40–0x5F 的 7 位形式，这里直接丢弃。
                if !('\u{80}'..='\u{9F}').contains(&c) {
                    p.print(c);
                }
            }),
        }
    }
}
