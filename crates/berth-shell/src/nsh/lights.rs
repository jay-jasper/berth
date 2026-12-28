//! macOS 的红绿灯（窗口布局改版 spec §1）：系统不画，这里用 `window_control` 自己画，悬停才显示。

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use nsh_core::desktop::{WindowControl, WindowMode};
use nsh_core::prelude::*;

use super::appearance::{motion_on, tok};
use super::hover::{FADE_MS, Hover, HoverIn, HoverMachine, returns_focus};

/// 这个平台的红绿灯是不是自己画的（macOS、隐藏了系统标题栏、侧栏在左）。和 `chrome::window_attributes` 一致。
pub(super) fn app_lights(hidden_title: bool, sidebar_left: bool) -> bool {
    cfg!(target_os = "macos") && hidden_title && sidebar_left
}

/// 一个窗口的悬停：状态机 + 给视图读的信号 + 计时器。
#[derive(Clone)]
pub(super) struct HoverCtl {
    handle: u32,
    machine: Rc<RefCell<HoverMachine>>,
    pub state: Signal<Hover>,
    start: Instant,
}

impl HoverCtl {
    /// engine 线程上、根视图里建（计时器挂在当前 owner 下面）。
    pub(super) fn new(handle: u32) -> HoverCtl {
        HoverCtl {
            handle,
            machine: Rc::new(RefCell::new(HoverMachine::default())),
            state: signal(Hover::default()),
            start: Instant::now(),
        }
    }

    pub(super) fn feed(&self, ev: HoverIn) {
        let now = self.start.elapsed().as_millis() as u64;
        let timer = self.machine.borrow_mut().feed(ev, now);
        let next = self.machine.borrow().state();
        let prev = self.state.get_untracked();
        if prev != next {
            self.state.set(next);
        }
        if returns_focus(prev, next) {
            super::sidebar_action(self.handle, super::SidebarAction::PopupClosed);
        }
        if let Some((token, at)) = timer {
            let me = self.clone();
            set_timeout(Duration::from_millis(at.saturating_sub(now)), move || {
                me.feed(HoverIn::Timer(token))
            });
        }
    }
}

/// 淡入淡出的时长（ms）：关了动画就是 0。
pub(super) fn fade_ms() -> f32 {
    if motion_on() { FADE_MS as f32 } else { 0.0 }
}

/// 三颗红绿灯：12 pt、间距 8 pt。`shown()` 为假时透明且不接点击；窗口不在前台时变灰；全屏时不画。
pub(super) fn lights(shown: impl Fn() -> bool + Copy + 'static) -> AnyElement {
    let dot = |control: WindowControl, color: &'static str, glyph: &'static str| {
        view()
            .w(px(12.0))
            .h(px(12.0))
            .rounded(px(6.0))
            .items_center()
            .justify_center()
            .bg(move || {
                let focused = nsh_core::element::desktop::window_state().is_none_or(|s| s.focused);
                AdaptiveColor::from(if focused {
                    nsh_core::color::rgba(match color {
                        "close" => 0xff5f57ff,
                        "min" => 0xfebc2eff,
                        _ => 0x28c840ff,
                    })
                } else {
                    tok("stroke.strong")
                })
            })
            .window_control(control)
            .child(
                text(glyph)
                    .text_size(px(9.0))
                    .line_height(px(12.0))
                    .text_color(nsh_core::color::rgba(0x0000_0099))
                    .opacity(0.0)
                    .group_hover(|s| s.opacity(1.0)),
            )
    };
    dynamic(move || {
        let full = nsh_core::element::desktop::window_state()
            .is_some_and(|s| s.mode == WindowMode::FullScreen);
        if full {
            return view().into_element();
        }
        view()
            .group()
            .flex_row()
            .gap(px(8.0))
            .items_center()
            .opacity(move || if shown() { 1.0_f32 } else { 0.0 })
            .pointer_events(move || {
                if shown() {
                    nsh_core::PointerEvents::Auto
                } else {
                    nsh_core::PointerEvents::None
                }
            })
            .transition_opacity()
            .duration(fade_ms())
            .child(dot(WindowControl::Close, "close", "×"))
            .child(dot(WindowControl::Minimize, "min", "−"))
            .child(dot(WindowControl::Maximize, "max", "+"))
            .into_element()
    })
    .into_element()
}
