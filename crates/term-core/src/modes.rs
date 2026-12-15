//! 模式表（S4a 规格 6.4）：一张静态表驱动 SM / RM / DECSET / DECRST 与 DECRQM 的应答。
//!
//! 表里只有三种条目：真的实现了、可以切换的（`Flag`）；我们的行为固定不变、如实上报的（`Fixed`）；
//! 一次性的动作（`?1048` 保存 / 恢复光标）。表里没有的模式，置位复位都忽略，DECRQM 答「不认识」。
//! 没实现的模式不报成可切换——程序问了就该得到真话。

use crate::engine::{MouseEncoding, MouseTracking};
use crate::screen::Screen;

/// DECRQM 应答里的状态值（`CSI ? Ps ; Pm $ y` 的 Pm）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModeState {
    NotRecognized = 0,
    Set = 1,
    Reset = 2,
    PermanentlySet = 3,
    PermanentlyReset = 4,
}

enum Kind {
    /// 可以切换：读、写。
    Flag(fn(&Screen) -> bool, fn(&mut Screen, bool)),
    /// 固定不变：置位复位都不起作用。
    Fixed(ModeState),
    /// 置位、复位各是一个动作，没有可读的状态（按复位上报）。
    Action(fn(&mut Screen, bool)),
}

struct ModeDef {
    /// DEC 私有模式（`CSI ?`）还是 ANSI 模式。两套编号互不相干。
    dec: bool,
    number: u16,
    kind: Kind,
}

const fn ansi(number: u16, kind: Kind) -> ModeDef {
    ModeDef {
        dec: false,
        number,
        kind,
    }
}

const fn dec(number: u16, kind: Kind) -> ModeDef {
    ModeDef {
        dec: true,
        number,
        kind,
    }
}

const OFF: Kind = Kind::Fixed(ModeState::PermanentlyReset);
const ON: Kind = Kind::Fixed(ModeState::PermanentlySet);

fn mouse(level: MouseTracking) -> impl Fn(&mut Screen, bool) {
    // xterm、Ghostty、kitty：关闭任一级别都关掉鼠标上报。
    move |s, on| {
        s.mouse = if on { level } else { MouseTracking::Off };
        // 上报的级别变了：「上一次在哪一格」作废，下一次移动要报。
        s.mouse_cell = None;
    }
}

fn mouse_encoding(s: &mut Screen, enc: MouseEncoding, on: bool) {
    // 后设置的生效；关闭只在与当前一致时才回到默认。
    if on {
        s.mouse_encoding = enc;
    } else if s.mouse_encoding == enc {
        s.mouse_encoding = MouseEncoding::Default;
    }
}

static MODES: &[ModeDef] = &[
    // ---- ANSI ----
    // GATM、KAM（锁键盘）、SRTM、VEM、HEM、PUM、FEAM、FETM、MATM、TTM、SATM、TSM、EBM：从不置位。
    ansi(1, OFF),
    ansi(2, OFF),
    ansi(4, Kind::Flag(|s| s.insert, |s, on| s.insert = on)),
    ansi(5, OFF),
    ansi(7, OFF),
    ansi(10, OFF),
    ansi(11, OFF),
    // SRM：置位 = 终端不做本地回显。我们从不回显。
    ansi(12, ON),
    ansi(13, OFF),
    ansi(14, OFF),
    ansi(15, OFF),
    ansi(16, OFF),
    ansi(17, OFF),
    ansi(18, OFF),
    ansi(19, OFF),
    ansi(20, Kind::Flag(|s| s.newline, |s, on| s.newline = on)),
    // ---- DEC ----
    dec(1, Kind::Flag(|s| s.app_cursor, |s, on| s.app_cursor = on)),
    // DECCOLM（80 / 132 列）：尺寸由窗口定，程序改不了。
    dec(3, OFF),
    // DECSCLM（平滑滚动）：一直是跳滚。
    dec(4, OFF),
    dec(
        5,
        Kind::Flag(
            |s| s.reverse_video,
            |s, on| {
                if s.reverse_video != on {
                    s.reverse_video = on;
                    s.mark_all();
                }
            },
        ),
    ),
    dec(6, Kind::Flag(|s| s.origin, |s, on| s.set_origin(on))),
    dec(7, Kind::Flag(|s| s.autowrap, |s, on| s.set_autowrap(on))),
    // DECARM（按键重复）：系统管，一直开着。
    dec(8, ON),
    dec(
        12,
        Kind::Flag(
            |s| s.cursor_blink,
            |s, on| {
                s.cursor_blink = on;
                s.mark_cursor();
            },
        ),
    ),
    dec(
        25,
        Kind::Flag(
            |s| s.cursor_visible,
            |s, on| {
                s.cursor_visible = on;
                s.mark_cursor();
            },
        ),
    ),
    dec(
        47,
        Kind::Flag(
            |s| s.alt,
            |s, on| {
                if on {
                    s.enter_alt(false, false);
                } else {
                    s.leave_alt(false, false);
                }
            },
        ),
    ),
    dec(66, Kind::Flag(|s| s.app_keypad, |s, on| s.app_keypad = on)),
    // DECBKM：退格键发 BS 还是 DEL。
    dec(
        67,
        Kind::Flag(|s| s.backarrow_bs, |s, on| s.backarrow_bs = on),
    ),
    // 反向折行：退格 / 左移在行首回到上一行的行尾。45 只穿过折行折出来的行（编辑折了行的长命令用），
    // 1045 是老行为——不管上一行是不是折出来的，到了上边距还会绕到下边距。都要开着自动换行才起作用。
    dec(
        45,
        Kind::Flag(|s| s.reverse_wrap, |s, on| s.reverse_wrap = on),
    ),
    // DECLRMM（左右边距）。关掉时边距回到整行。
    dec(69, Kind::Flag(|s| s.lr_mode, |s, on| s.set_lr_mode(on))),
    dec(
        1000,
        Kind::Flag(
            |s| s.mouse == MouseTracking::Normal,
            |s, on| mouse(MouseTracking::Normal)(s, on),
        ),
    ),
    dec(
        1002,
        Kind::Flag(
            |s| s.mouse == MouseTracking::Button,
            |s, on| mouse(MouseTracking::Button)(s, on),
        ),
    ),
    dec(
        1003,
        Kind::Flag(
            |s| s.mouse == MouseTracking::Any,
            |s, on| mouse(MouseTracking::Any)(s, on),
        ),
    ),
    dec(
        1004,
        Kind::Flag(|s| s.focus_reporting, |s, on| s.focus_reporting = on),
    ),
    dec(
        1007,
        Kind::Flag(|s| s.alternate_scroll, |s, on| s.alternate_scroll = on),
    ),
    dec(
        1006,
        Kind::Flag(
            |s| s.mouse_encoding == MouseEncoding::Sgr,
            |s, on| mouse_encoding(s, MouseEncoding::Sgr, on),
        ),
    ),
    dec(
        1015,
        Kind::Flag(
            |s| s.mouse_encoding == MouseEncoding::Urxvt,
            |s, on| mouse_encoding(s, MouseEncoding::Urxvt, on),
        ),
    ),
    dec(
        1047,
        Kind::Flag(
            |s| s.alt,
            |s, on| {
                if on {
                    s.enter_alt(true, false);
                } else {
                    s.leave_alt(true, false);
                }
            },
        ),
    ),
    dec(
        1048,
        Kind::Action(|s, on| {
            if on {
                s.save_cursor();
            } else {
                s.restore_saved_cursor();
            }
        }),
    ),
    dec(
        1049,
        Kind::Flag(
            |s| s.alt,
            |s, on| {
                if on {
                    s.enter_alt(true, true);
                } else {
                    s.leave_alt(false, true);
                }
            },
        ),
    ),
    dec(
        1045,
        Kind::Flag(|s| s.reverse_wrap_ext, |s, on| s.reverse_wrap_ext = on),
    ),
    dec(
        2004,
        Kind::Flag(|s| s.bracketed_paste, |s, on| s.bracketed_paste = on),
    ),
    dec(
        2026,
        Kind::Flag(
            |s| s.synchronized_output,
            |s, on| {
                if s.synchronized_output && !on {
                    s.sync_ends += 1;
                }
                s.synchronized_output = on;
            },
        ),
    ),
    // 按字素簇算宽度（terminal-unicode-core）。开关动的时候正在拼的簇作废（分派入口统一做）。
    dec(2027, Kind::Flag(|s| s.graphemes, |s, on| s.graphemes = on)),
    // win32-input-mode：ConPTY 会请求；我们不用这种编码。
    dec(9001, OFF),
];

fn find(dec: bool, number: u16) -> Option<&'static ModeDef> {
    MODES.iter().find(|m| m.dec == dec && m.number == number)
}

impl Screen {
    /// SM / RM / DECSET / DECRST 里的一个模式。
    pub(crate) fn set_mode(&mut self, dec: bool, number: u16, on: bool) {
        match find(dec, number).map(|m| &m.kind) {
            Some(Kind::Flag(_, set)) | Some(Kind::Action(set)) => set(self, on),
            Some(Kind::Fixed(_)) | None => {}
        }
    }

    /// XTSAVE（`CSI ? Pm s`）：记下一个 DEC 模式现在的值。只有可以切换的模式有值可记。
    pub(crate) fn save_mode(&mut self, number: u16) {
        // 三个鼠标级别是一个值的三种取值：存、取都按整个级别来，不然恢复的结果跟顺序有关。
        if matches!(number, 1000 | 1002 | 1003) {
            self.saved_mouse = Some(self.mouse);
            return;
        }
        let Some(Kind::Flag(get, _)) = find(true, number).map(|m| &m.kind) else {
            return;
        };
        let value = get(self);
        // 每个模式至多一条（表是有限的，这里不会无限长）。
        match self.saved_modes.iter_mut().find(|(n, _)| *n == number) {
            Some(entry) => entry.1 = value,
            None => self.saved_modes.push((number, value)),
        }
    }

    /// XTRESTORE（`CSI ? Pm r`）：恢复成上次记下的值；没记过就不动。
    pub(crate) fn restore_mode(&mut self, number: u16) {
        if matches!(number, 1000 | 1002 | 1003) {
            if let Some(level) = self.saved_mouse {
                self.mouse = level;
                self.mouse_cell = None;
            }
            return;
        }
        if let Some(&(_, value)) = self.saved_modes.iter().find(|(n, _)| *n == number) {
            self.set_mode(true, number, value);
        }
    }

    /// DECRQM 问到的状态。
    pub(crate) fn mode_state(&self, dec: bool, number: u16) -> ModeState {
        match find(dec, number).map(|m| &m.kind) {
            Some(Kind::Flag(get, _)) if get(self) => ModeState::Set,
            Some(Kind::Flag(..)) | Some(Kind::Action(_)) => ModeState::Reset,
            Some(Kind::Fixed(state)) => *state,
            None => ModeState::NotRecognized,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mode_is_listed_once() {
        for (i, a) in MODES.iter().enumerate() {
            for b in &MODES[i + 1..] {
                assert!(
                    (a.dec, a.number) != (b.dec, b.number),
                    "mode {} listed twice",
                    a.number
                );
            }
        }
    }

    #[test]
    fn flags_read_back_what_was_written() {
        for m in MODES {
            let Kind::Flag(get, set) = &m.kind else {
                continue;
            };
            let mut s = Screen::new(10, 4);
            set(&mut s, true);
            assert!(get(&s), "mode {} after set", m.number);
            set(&mut s, false);
            assert!(!get(&s), "mode {} after reset", m.number);
        }
    }
}
