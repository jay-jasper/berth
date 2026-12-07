//! VT 状态机（Paul Williams DEC 解析器的子集，docs/01 第 2.2 节）+ UTF-8 增量解码。
//! UTF-8 下 0x80–0x9F 不解释为 C1；解码出的 U+0080–U+009F 也不交给 `print`。
//! CSI 参数按 `;` 分组，`:` 分隔的子参数留在同一组里（docs/01 第 2.3 节）。

pub const MAX_PARAMS: usize = 32;
pub const MAX_INTERMEDIATES: usize = 2;
pub const MAX_OSC: usize = 4096;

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
    fn execute(&mut self, byte: u8);
    fn csi_dispatch(
        &mut self,
        params: &Params,
        private: Option<u8>,
        intermediates: &[u8],
        action: u8,
    );
    fn esc_dispatch(&mut self, intermediates: &[u8], byte: u8);
    fn osc_dispatch(&mut self, data: &[u8]);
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
    OscString,
    StringIgnore,
}

#[derive(Default)]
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

pub struct Parser {
    state: State,
    params: Params,
    cur_param: Option<u32>,
    cur_is_sub: bool,
    has_params: bool,
    private: Option<u8>,
    intermediates: Vec<u8>,
    intermediates_overflow: bool,
    osc: Vec<u8>,
    osc_overflow: bool,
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
            osc: Vec::new(),
            osc_overflow: false,
            esc_in_string: false,
            utf8: Utf8Decoder::default(),
            in_flight: Vec::new(),
            in_flight_overflow: false,
        }
    }

    pub fn feed<P: Perform>(&mut self, p: &mut P, bytes: &[u8]) {
        for &b in bytes {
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

    /// 还没走完的序列的字节；超过上限时为空。
    pub fn in_flight(&self) -> &[u8] {
        if self.in_flight_overflow {
            &[]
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
            self.esc_in_string = false;
            self.state = State::Ground;
            return;
        }
        let in_string = matches!(self.state, State::OscString | State::StringIgnore);
        if b == 0x1B && !in_string {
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
                b']' => {
                    self.osc.clear();
                    self.osc_overflow = false;
                    self.state = State::OscString;
                }
                b'P' | b'X' | b'^' | b'_' => self.state = State::StringIgnore,
                0x30..=0x7E => self.dispatch_esc(p, b),
                0x00..=0x1F => p.execute(b),
                0x7F => {}
                _ => self.state = State::Ground,
            },
            State::EscapeIntermediate => match b {
                0x20..=0x2F => self.push_intermediate(b),
                0x30..=0x7E => self.dispatch_esc(p, b),
                0x00..=0x1F => p.execute(b),
                0x7F => {}
                _ => self.state = State::Ground,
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
                _ => self.state = State::CsiIgnore,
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
                _ => self.state = State::CsiIgnore,
            },
            State::CsiIntermediate => match b {
                0x20..=0x2F => self.push_intermediate(b),
                0x30..=0x3F => self.state = State::CsiIgnore,
                0x40..=0x7E => self.dispatch_csi(p, b),
                0x00..=0x1F => p.execute(b),
                0x7F => {}
                _ => self.state = State::CsiIgnore,
            },
            State::CsiIgnore => match b {
                0x40..=0x7E => self.state = State::Ground,
                0x00..=0x1F => p.execute(b),
                _ => {}
            },
            State::OscString | State::StringIgnore => self.string_byte(p, b),
        }
    }

    fn finish_string<P: Perform>(&mut self, p: &mut P) {
        // 超过 MAX_OSC 的 OSC 整条丢弃，不做截断分派。
        if self.state == State::OscString && !self.osc_overflow {
            p.osc_dispatch(&self.osc);
        }
        self.state = State::Ground;
    }

    fn string_byte<P: Perform>(&mut self, p: &mut P, b: u8) {
        if self.esc_in_string {
            self.esc_in_string = false;
            if b == b'\\' {
                self.finish_string(p);
            } else {
                self.enter_escape();
                self.advance(p, b);
            }
            return;
        }
        match b {
            0x1B => self.esc_in_string = true,
            0x07 => self.finish_string(p),
            _ => {
                if self.state == State::OscString {
                    if self.osc.len() < MAX_OSC {
                        self.osc.push(b);
                    } else {
                        self.osc_overflow = true;
                    }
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
