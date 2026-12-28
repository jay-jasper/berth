//! 窗口的悬停（窗口布局改版 spec §2、§3）：左上角热区出红绿灯与按钮，侧栏收起时贴左边缘浮出侧栏。
//! 纯状态机：视图把鼠标进出、计时到期、按键喂进来，按 `state()` 画；要排的计时器由 `feed` 返回。

/// 离开左上角后多久收起（ms）：从热区挪到按钮上不断。
pub(crate) const HIDE_MS: u64 = 250;
/// 贴边停多久浮出侧栏。
pub(crate) const PEEK_MS: u64 = 120;
/// 鼠标离开浮出的侧栏后多久收回。
pub(crate) const UNPEEK_MS: u64 = 200;
/// 淡入淡出的时长。
pub(crate) const FADE_MS: u64 = 150;

/// 画什么：`corner` 显示红绿灯（与标题行按钮、收起时的胶囊）；`peek` 侧栏浮出来盖住终端。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Hover {
    pub corner: bool,
    pub peek: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HoverIn {
    /// 鼠标进 / 出左上角（含标题行、胶囊）。
    EnterCorner,
    LeaveCorner,
    /// 鼠标进左边缘的竖条。
    EnterEdge,
    /// 鼠标进 / 出浮出的侧栏（含竖条）。
    EnterSide,
    LeaveSide,
    /// 计时器到期（`feed` 给的 token）。
    Timer(u64),
    Escape,
    /// 在浮出的侧栏里选了一行。
    Select,
    /// 侧栏固定展开 / 收起（⌘B、◧）。
    Toggle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pending {
    HideCorner,
    Peek,
    Unpeek,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct HoverMachine {
    state: Hover,
    /// 最新的计时器：只认它（旧的到期了不算）。
    token: u64,
    pending: Option<(u64, Pending)>,
    /// 角上与侧栏各自的计时互不打断：分开记。
    corner_token: u64,
}

impl HoverMachine {
    pub(crate) fn state(&self) -> Hover {
        self.state
    }

    fn schedule(&mut self, what: Pending, now: u64, ms: u64) -> Option<(u64, u64)> {
        self.token += 1;
        if what == Pending::HideCorner {
            self.corner_token = self.token;
        } else {
            self.pending = Some((self.token, what));
        }
        Some((self.token, now + ms))
    }

    /// 喂一个事件；返回要排的计时器 (token, 到期时刻 ms)，到期时喂 `Timer(token)`。
    pub(crate) fn feed(&mut self, ev: HoverIn, now_ms: u64) -> Option<(u64, u64)> {
        match ev {
            HoverIn::EnterCorner => {
                self.corner_token = 0;
                self.state.corner = true;
                None
            }
            HoverIn::LeaveCorner if self.state.corner => {
                self.schedule(Pending::HideCorner, now_ms, HIDE_MS)
            }
            HoverIn::LeaveCorner => None,
            HoverIn::EnterEdge | HoverIn::EnterSide if self.state.peek => {
                self.pending = None;
                None
            }
            HoverIn::EnterEdge => self.schedule(Pending::Peek, now_ms, PEEK_MS),
            HoverIn::EnterSide => None,
            HoverIn::LeaveSide if self.state.peek => {
                self.schedule(Pending::Unpeek, now_ms, UNPEEK_MS)
            }
            HoverIn::LeaveSide => {
                // 还没浮出就离开了竖条：不浮出。
                if matches!(self.pending, Some((_, Pending::Peek))) {
                    self.pending = None;
                }
                None
            }
            HoverIn::Timer(t) => {
                if t != 0 && t == self.corner_token {
                    self.corner_token = 0;
                    self.state.corner = false;
                } else if let Some((tok, what)) = self.pending
                    && tok == t
                {
                    self.pending = None;
                    match what {
                        Pending::Peek => self.state.peek = true,
                        Pending::Unpeek => self.state.peek = false,
                        Pending::HideCorner => {}
                    }
                }
                None
            }
            HoverIn::Escape | HoverIn::Select => {
                self.state.peek = false;
                self.pending = None;
                None
            }
            HoverIn::Toggle => {
                self.state = Hover::default();
                self.pending = None;
                self.corner_token = 0;
                None
            }
        }
    }
}

/// 浮出的侧栏收回去了：键盘焦点可能还在它里面（搜索框），要还给终端。
pub(crate) fn returns_focus(prev: Hover, next: Hover) -> bool {
    prev.peek && !next.peek
}

/// 收起时左上角的胶囊显示不显示：侧栏展开时永远不显示；收起时鼠标在角上、侧栏没浮出才显示。
pub(crate) fn pill_visible(sidebar_shown: bool, h: Hover) -> bool {
    !sidebar_shown && h.corner && !h.peek
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fire(m: &mut HoverMachine, t: Option<(u64, u64)>) {
        let (tok, at) = t.expect("a timer");
        m.feed(HoverIn::Timer(tok), at);
    }

    #[test]
    fn corner_shows_on_enter_and_hides_after_delay() {
        let mut m = HoverMachine::default();
        assert!(!m.state().corner);
        m.feed(HoverIn::EnterCorner, 0);
        assert!(m.state().corner);
        let t = m.feed(HoverIn::LeaveCorner, 10);
        assert_eq!(t.map(|t| t.1), Some(10 + HIDE_MS));
        assert!(m.state().corner, "still shown before the timer fires");
        fire(&mut m, t);
        assert!(!m.state().corner);
    }

    #[test]
    fn reenter_cancels_hide() {
        let mut m = HoverMachine::default();
        m.feed(HoverIn::EnterCorner, 0);
        let t = m.feed(HoverIn::LeaveCorner, 10);
        m.feed(HoverIn::EnterCorner, 50);
        fire(&mut m, t);
        assert!(m.state().corner);
    }

    #[test]
    fn edge_peeks_after_dwell() {
        let mut m = HoverMachine::default();
        let t = m.feed(HoverIn::EnterEdge, 0);
        assert_eq!(t.map(|t| t.1), Some(PEEK_MS));
        assert!(!m.state().peek);
        fire(&mut m, t);
        assert!(m.state().peek);
        // 离开后等一会儿才收；中途回来不收。
        let t = m.feed(HoverIn::LeaveSide, 500);
        m.feed(HoverIn::EnterSide, 550);
        fire(&mut m, t);
        assert!(m.state().peek);
        let t = m.feed(HoverIn::LeaveSide, 600);
        fire(&mut m, t);
        assert!(!m.state().peek);
        // 擦边而过：没停够就离开，不浮出。
        let t = m.feed(HoverIn::EnterEdge, 1000);
        m.feed(HoverIn::LeaveSide, 1050);
        fire(&mut m, t);
        assert!(!m.state().peek);
    }

    #[test]
    fn escape_and_select_end_peek() {
        for end in [HoverIn::Escape, HoverIn::Select] {
            let mut m = HoverMachine::default();
            let t = m.feed(HoverIn::EnterEdge, 0);
            fire(&mut m, t);
            assert!(m.state().peek);
            m.feed(end, 300);
            assert!(!m.state().peek, "{end:?}");
        }
    }

    #[test]
    fn toggle_clears_both() {
        let mut m = HoverMachine::default();
        m.feed(HoverIn::EnterCorner, 0);
        let t = m.feed(HoverIn::EnterEdge, 0);
        fire(&mut m, t);
        m.feed(HoverIn::Toggle, 200);
        assert_eq!(m.state(), Hover::default());
    }

    #[test]
    fn corner_and_peek_timers_do_not_cancel_each_other() {
        let mut m = HoverMachine::default();
        m.feed(HoverIn::EnterCorner, 0);
        let hide = m.feed(HoverIn::LeaveCorner, 0);
        let peek = m.feed(HoverIn::EnterEdge, 0);
        fire(&mut m, peek);
        fire(&mut m, hide);
        assert_eq!(
            m.state(),
            Hover {
                corner: false,
                peek: true
            }
        );
    }

    #[test]
    fn focus_goes_back_when_peek_ends() {
        let on = Hover {
            corner: false,
            peek: true,
        };
        assert!(returns_focus(on, Hover::default()));
        assert!(!returns_focus(Hover::default(), on));
        assert!(!returns_focus(on, on));
        assert!(!returns_focus(
            Hover::default(),
            Hover {
                corner: true,
                peek: false
            }
        ));
    }

    #[test]
    fn pill_is_hidden_when_sidebar_shown() {
        let on = Hover {
            corner: true,
            peek: false,
        };
        assert!(!pill_visible(true, on));
        assert!(pill_visible(false, on));
        assert!(!pill_visible(false, Hover { peek: true, ..on }));
        assert!(!pill_visible(false, Hover::default()));
    }
}
