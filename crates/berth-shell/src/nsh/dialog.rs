//! 通用弹窗框（设计基础 spec §4）：压暗层、卡片（实色或玻璃）、进场与退场动画。
//! 表单弹窗、确认框、新建弹层都用它；退场时调用方把最后一份内容按 `Stage::Leave` 再画一次，
//! 放完动画（`LEAVE_MS`）再拿掉。

use berth_theme::form::{DialogLook, DialogMotion};
use nsh_core::prelude::*;

use super::appearance::{look, metrics, motion_on, tok, tok_alpha};

/// 弹窗走到哪一步。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Stage {
    Enter,
    Shown,
    Leave,
}

/// 退场动画多长（毫秒）。
pub(super) const LEAVE_MS: u64 = 140;

/// 卡片的姿态：往下多少、横纵缩放、透明度。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Pose {
    pub dy: f32,
    pub sx: f32,
    pub sy: f32,
    pub alpha: f32,
}

pub(super) fn pose(stage: Stage, motion: DialogMotion, motion_on: bool) -> Pose {
    let p = match (stage, motion) {
        (Stage::Shown, _) => (0.0, 1.0, 1.0, 1.0),
        (Stage::Enter, DialogMotion::Drop) => (-6.0, 0.94, 0.90, 0.0),
        (Stage::Enter, DialogMotion::Pop) => (-4.0, 0.97, 0.97, 0.0),
        (Stage::Leave, _) => (0.0, 0.97, 0.97, 0.0),
    };
    // 关了动画：不动、不缩，只是出现 / 消失。
    let (dy, sx, sy) = if motion_on {
        (p.0, p.1, p.2)
    } else {
        (0.0, 1.0, 1.0)
    };
    Pose {
        dy,
        sx,
        sy,
        alpha: p.3,
    }
}

/// 这一次画从哪一步开始：同一个弹窗（id 没变、还开着）接着显示；换了一个、或者刚才在退场，重新进场。
pub(super) fn next_stage(prev: Option<(&str, Stage)>, id: &str) -> Stage {
    match prev {
        Some((p, Stage::Enter | Stage::Shown)) if p == id => Stage::Shown,
        _ => Stage::Enter,
    }
}

/// 确认框里按的键：回车 = 确定，Esc = 取消。
pub(super) fn confirm_answer(key: &str) -> Option<bool> {
    match key.to_ascii_lowercase().as_str() {
        "enter" => Some(true),
        "escape" => Some(false),
        _ => None,
    }
}

/// 每个窗口上一次画的弹窗：(身份, 内容, 走到哪一步)。
pub(super) type Cache<T> =
    std::thread::LocalKey<std::cell::RefCell<std::collections::BTreeMap<u32, (String, T, Stage)>>>;

/// 这一次怎么画：开着的（同一个不重放进场）、刚关掉的（按退场再画一次，`LEAVE_MS` 后由 `tick` 叫回来拿掉）、没有。
pub(super) fn staged<T: Clone + 'static>(
    cache: &'static Cache<T>,
    handle: u32,
    now: Option<(String, T)>,
    tick: Signal<u32>,
) -> Option<(T, Stage)> {
    let prev = cache.with(|c| c.borrow().get(&handle).cloned());
    match (now, prev) {
        (Some((id, v)), prev) => {
            let stage = next_stage(prev.as_ref().map(|(p, _, st)| (p.as_str(), *st)), &id);
            cache.with(|c| c.borrow_mut().insert(handle, (id, v.clone(), Stage::Shown)));
            Some((v, stage))
        }
        (None, Some((id, v, st))) if st != Stage::Leave => {
            cache.with(|c| c.borrow_mut().insert(handle, (id, v.clone(), Stage::Leave)));
            set_timeout(std::time::Duration::from_millis(LEAVE_MS), move || {
                tick.update(|n| *n = n.wrapping_add(1))
            });
            Some((v, Stage::Leave))
        }
        (None, _) => {
            cache.with(|c| c.borrow_mut().remove(&handle));
            None
        }
    }
}

/// 纸片叠层的投影（新剪纸）：贴近的一层实一点、远一点的一层虚一点。卡片和选中行共用。
pub(super) fn paper_shadow() -> Vec<BoxShadow> {
    let layer = |y: f32, blur: f32, spread: f32, k: f32| BoxShadow {
        offset_x: px(0.0),
        offset_y: px(y),
        blur: px(blur),
        spread: px(spread),
        color: tok_alpha("shadow", k).into(),
        inset: false,
    };
    vec![layer(1.0, 0.0, 0.0, 0.10), layer(6.0, 16.0, -6.0, 0.25)]
}

/// 玻璃顶边的那道亮线：卡片里面贴着上边一条 1pt 的白光（光打在材质上）。
pub(super) fn glass_highlight() -> BoxShadow {
    BoxShadow {
        offset_x: px(0.0),
        offset_y: px(1.0),
        blur: px(0.0),
        spread: px(0.0),
        color: rgba(0xffffffd9).into(),
        inset: true,
    }
}

/// 弹窗宽度按内容（照 AgentTerm 的 420 / 480 / 520）：有多行输入框 520，三个以上输入框 480，其余 420。
pub(super) fn width_for(items: &[crate::form::Item]) -> f32 {
    use crate::form::Item;
    if items.iter().any(|i| matches!(i, Item::Area { .. })) {
        return 520.0;
    }
    match items
        .iter()
        .filter(|i| matches!(i, Item::Input { .. }))
        .count()
    {
        n if n >= 3 => 480.0,
        _ => 420.0,
    }
}

/// 弹窗卡片：宽、圆角、内边距、材质照风格。
pub(super) fn card() -> nsh_core::element::View {
    let a = look();
    let m = metrics();
    let base = view()
        .w(px(berth_theme::metrics::DIALOG_WIDTH))
        .max_w(relative(0.92))
        .flex_col()
        .gap(px(10.0))
        .p(px(16.0))
        .rounded(px(m.card_radius))
        .shadow_lg()
        .border(px(0.5))
        .border_color(tok("stroke.subtle"))
        .text_color(tok("fg.primary"))
        .text_size(px(a.form.ui_font_size));
    let base = match a.form.depth {
        berth_theme::form::Depth::Paper => base.shadow(paper_shadow()),
        berth_theme::form::Depth::Flat => base,
    };
    match a.form.dialog_look {
        DialogLook::Solid => base.bg(tok("bg.overlay")),
        // 玻璃：半透明加背景模糊（模糊不了底下原生画的终端时，62% 的白仍然看得清字）。
        DialogLook::Glass => base
            // 模糊不了底下原生画的终端：半透明叠出来发灰。用窗口同一个底色、几乎不透明，
            // 靠顶边亮线和软阴影分层（区块无缝）。
            .bg(tok_alpha("bg.window", 0.94))
            .backdrop_blur(px(30.0))
            .shadow([
                glass_highlight(),
                BoxShadow {
                    offset_x: px(0.0),
                    offset_y: px(18.0),
                    blur: px(40.0),
                    spread: px(-10.0),
                    color: tok_alpha("shadow", 0.28).into(),
                    inset: false,
                },
            ]),
    }
}

/// 覆盖层接不接点击：平时只有卡片接，退场中的都不接。
pub(super) fn root_events(stage: Stage) -> nsh_core::PointerEvents {
    match stage {
        Stage::Leave => nsh_core::PointerEvents::None,
        _ => nsh_core::PointerEvents::BoxNone,
    }
}

/// 把卡片放进覆盖层：上面一层压暗，卡片从标题栏下方出来，按 `stage` 进场 / 退场。
pub(super) fn frame(card: nsh_core::element::View, stage: Stage) -> AnyElement {
    let motion = look().form.dialog_motion;
    let on = motion_on();
    let (start, end) = match stage {
        Stage::Enter => (Stage::Enter, Stage::Shown),
        Stage::Shown => (Stage::Shown, Stage::Shown),
        Stage::Leave => (Stage::Shown, Stage::Leave),
    };
    let now = signal(start);
    if start != end {
        // 先按起点画出来，下一轮换成终点：中间的变化由 transition 补出来。
        set_timeout(std::time::Duration::ZERO, move || now.set(end));
    }
    let p = move || pose(now.get(), motion, on);
    let card = card
        .translate_y(move || px(p().dy))
        .scale_x(move || p().sx)
        .scale_y(move || p().sy)
        .opacity(move || p().alpha)
        .origin_top()
        .transition_all();
    let card = match (end, motion, on) {
        (_, _, false) => card.duration(if end == Stage::Leave { 100.0 } else { 120.0 }),
        (Stage::Leave, _, _) => card.duration(LEAVE_MS as f32).ease_in(),
        (_, DialogMotion::Drop, _) => {
            card.ease_spring(nsh_core::element::Spring::new(320.0).damping_ratio(0.8))
        }
        (_, DialogMotion::Pop, _) => card.duration(180.0).ease_out(),
    };
    let scrim = view()
        .absolute()
        .left_0()
        .right_0()
        .top_0()
        .bottom_0()
        .bg(tok_alpha("bg.window", 0.35))
        .pointer_events(nsh_core::PointerEvents::None)
        .opacity(move || {
            if now.get() == Stage::Shown {
                1.0_f32
            } else {
                0.0
            }
        })
        .transition_opacity()
        .duration(if end == Stage::Leave {
            LEAVE_MS as f32
        } else {
            150.0
        });
    let top = if cfg!(target_os = "macos") {
        metrics().title_area + 6.0
    } else {
        56.0
    };
    overlay()
        .left_0()
        .right_0()
        .top_0()
        .bottom_0()
        // 覆盖层本身不接点击（照旧能点终端、侧栏）；退场中的整个不接。
        .pointer_events(root_events(stage))
        .child(scrim)
        .child(
            view()
                .absolute()
                .left_0()
                .right_0()
                .top(px(top))
                .flex_row()
                .justify_center()
                // 退场中的卡片不接点击（新弹窗可以直接顶上）。
                .pointer_events(root_events(stage))
                .child(card),
        )
        .into_element()
}

/// 自己画的按钮（macOS 也不用 AppKit 的，好照风格画胶囊）。回车、Esc 照表单原来的规则，不在这里接。
pub(super) fn button(
    label: &str,
    kind: crate::form::ButtonKind,
    enabled: bool,
    focus: Option<nsh_core::element::ElementRef>,
    on_press: impl Fn() + 'static,
) -> AnyElement {
    use crate::form::ButtonKind;
    let m = metrics();
    let (bg, fg, hover) = match kind {
        ButtonKind::Primary => ("accent", "fg.on_accent", "accent2"),
        ButtonKind::Danger => ("status.error", "fg.on_accent", "status.error"),
        ButtonKind::Secondary => ("hover", "fg.primary", "pressed"),
    };
    let mut el = view()
        .h(px(m.button_height))
        .min_w(px(m.button_min_w))
        .flex_row()
        .items_center()
        .justify_center()
        .px(px(m.button_pad_x))
        .rounded(px(m.button_radius))
        .bg(tok(bg))
        .focusable(enabled)
        .label(label.to_string())
        .child(
            text(label.to_string())
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tok(fg)),
        );
    if let Some(r) = focus {
        el = el.element_ref(&r);
    }
    // 渐变主按钮（玻璃拟态）：强调色到第二强调色，从上往下。
    if kind == ButtonKind::Primary && look().form.gradient_buttons {
        el = el
            .bg_linear_to_b()
            .gradient_from(tok("accent"))
            .gradient_to(tok("accent2"));
    }
    if enabled {
        el = el
            .hover(move |s| s.bg(tok(hover)))
            .active(|s| s.scale(0.96))
            .transition_transform()
            .duration(100.0)
            .on_press(move |_: &()| on_press());
    } else {
        el = el.opacity(0.45);
    }
    el.into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_width_follows_content() {
        use crate::form::Item;
        let input = |k: &str| Item::Input {
            key: k.into(),
            label: k.into(),
            initial: String::new(),
        };
        assert_eq!(width_for(&[Item::Text("x".into())]), 420.0);
        assert_eq!(width_for(&[input("a"), input("b"), input("c")]), 480.0);
        let area = Item::Area {
            key: "t".into(),
            initial: String::new(),
            caret: 0,
            paths: false,
        };
        assert_eq!(width_for(&[area]), 520.0);
    }

    #[test]
    fn glass_has_inner_top_highlight() {
        let h = glass_highlight();
        assert!(h.inset);
        assert_eq!(h.offset_y, px(1.0));
    }

    #[test]
    fn paper_shadow_has_two_layers() {
        assert_eq!(paper_shadow().len(), 2);
    }

    #[test]
    fn drop_enters_squashed_and_settles() {
        let p = pose(Stage::Enter, DialogMotion::Drop, true);
        assert_eq!((p.dy, p.sx, p.sy, p.alpha), (-6.0, 0.94, 0.90, 0.0));
        let s = pose(Stage::Shown, DialogMotion::Drop, true);
        assert_eq!((s.dy, s.sx, s.sy, s.alpha), (0.0, 1.0, 1.0, 1.0));
    }

    #[test]
    fn no_motion_only_fades() {
        let p = pose(Stage::Enter, DialogMotion::Drop, false);
        assert_eq!((p.dy, p.sx, p.sy, p.alpha), (0.0, 1.0, 1.0, 0.0));
    }

    /// 覆盖层不挡窗口：只有卡片接点击；退场中的整个不接（新弹窗可以直接顶上）。
    #[test]
    fn overlay_lets_clicks_through() {
        assert_eq!(root_events(Stage::Shown), nsh_core::PointerEvents::BoxNone);
        assert_eq!(root_events(Stage::Enter), nsh_core::PointerEvents::BoxNone);
        assert_eq!(root_events(Stage::Leave), nsh_core::PointerEvents::None);
    }

    #[test]
    fn confirm_keys_answer() {
        assert_eq!(confirm_answer("Enter"), Some(true));
        assert_eq!(confirm_answer("escape"), Some(false));
        assert_eq!(confirm_answer("a"), None);
    }

    #[test]
    fn dialog_pose_restarts_on_new_id() {
        assert_eq!(next_stage(Some(("a", Stage::Leave)), "b"), Stage::Enter);
        assert_eq!(next_stage(Some(("a", Stage::Leave)), "a"), Stage::Enter);
        assert_eq!(next_stage(Some(("a", Stage::Shown)), "a"), Stage::Shown);
        assert_eq!(next_stage(None, "a"), Stage::Enter);
    }
}
