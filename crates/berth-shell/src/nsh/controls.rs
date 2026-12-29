//! 自己画的控件（设置窗口重做 spec，照 AgentTerm）：开关、分段胶囊、平铺方块。设置窗口和弹窗共用。

use nsh_core::Checked;
use nsh_core::prelude::*;

use super::appearance::{metrics, motion_on, tok, tok_alpha};

/// 选项不超过这么多就平铺出来（不用下拉菜单，每个选项都看得见）。
const TILES_MAX: usize = 6;

/// 下拉要不要换成平铺方块。
pub(super) fn use_tiles(options: &[(String, String)]) -> bool {
    options.len() <= TILES_MAX
}

/// 几选一用分段胶囊还是平铺方块：选项少、字短才用分段。
pub(super) fn use_segmented(options: &[(String, String)]) -> bool {
    options.len() <= 4
        && options
            .iter()
            .map(|(_, t)| t.chars().count())
            .sum::<usize>()
            <= 24
}

/// 设置页的分组跳转：每组的名字和项数（`Section` 后面跟着的 `Row` 数）。
pub(super) fn anchors(items: &[crate::form::Item]) -> Vec<(String, usize)> {
    use crate::form::Item;
    let mut out: Vec<(String, usize)> = Vec::new();
    for i in items {
        match i {
            Item::Section(t) => out.push((t.clone(), 0)),
            Item::Row { .. } => {
                if let Some(last) = out.last_mut() {
                    last.1 += 1;
                }
            }
            _ => {}
        }
    }
    out
}

/// 开关在读屏里的状态：开 / 关。
pub(super) fn switch_state(on: bool) -> AccessibilityState {
    AccessibilityState {
        checked: Some(if on { Checked::True } else { Checked::False }),
        ..Default::default()
    }
}

/// 分段、方块的一个选项在读屏里的状态：选中没有。
pub(super) fn option_state(on: bool) -> AccessibilityState {
    AccessibilityState {
        selected: on,
        ..Default::default()
    }
}

/// 开关：36×20 的胶囊，开的时候强调色底、圆钮滑到右边。
pub(super) fn switch(on: bool, label: &str, on_flip: impl Fn(bool) + 'static) -> AnyElement {
    let dur = if motion_on() { 150.0 } else { 0.0 };
    view()
        .w(px(36.0))
        .h(px(20.0))
        .flex_none()
        .relative()
        .rounded(px(10.0))
        .bg(if on {
            tok("accent")
        } else {
            tok_alpha("fg.primary", 0.14)
        })
        .transition_colors()
        .duration(dur)
        .focusable(true)
        .label(label.to_string())
        .role(AccessibilityRole::Switch)
        .accessibility_state(switch_state(on))
        .child(
            view()
                .absolute()
                .top(px(2.0))
                .left(px(2.0))
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(8.0))
                .bg(rgba(0xffffffff))
                .shadow_xs()
                .translate_x(px(if on { 16.0 } else { 0.0 }))
                .transition_transform()
                .duration(dur)
                .ease_out(),
        )
        .on_press(move |_: &()| on_flip(!on))
        .into_element()
}

/// 分段胶囊：外框 2pt 内边距，选中的一段是淡强调色胶囊。
pub(super) fn segmented(
    options: &[(String, String)],
    selected: &str,
    on_pick: impl Fn(String) + Clone + 'static,
) -> AnyElement {
    let mut row = view()
        .flex_row()
        .flex_none()
        .p(px(2.0))
        .rounded(px(99.0))
        .bg(tok("hover"))
        .border(px(0.5))
        .border_color(tok("stroke.subtle"));
    for (value, label) in options {
        let on = value == selected;
        let pick = on_pick.clone();
        let value = value.clone();
        let mut seg = view()
            .h(px(22.0))
            .px(px(12.0))
            .flex_row()
            .items_center()
            .rounded(px(99.0))
            .focusable(true)
            .label(label.clone())
            .role(AccessibilityRole::Radio)
            .accessibility_state(option_state(on))
            .child(
                // 选中的字用 fg.primary（压在淡强调色上对比度才够），选中靠底色表现。
                text(label.clone())
                    .text_size(px(11.5))
                    .font_weight(if on {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(tok(if on { "fg.primary" } else { "fg.secondary" })),
            );
        if on {
            seg = seg.bg(tok("accent.soft"));
        }
        row = row.child(seg.on_press(move |_: &()| pick(value.clone())));
    }
    row.into_element()
}

/// 平铺方块：每个选项一块，换行排；选中的是淡强调色底加强调色边。
pub(super) fn tiles(
    options: &[(String, String)],
    selected: &str,
    on_pick: impl Fn(String) + Clone + 'static,
) -> AnyElement {
    let radius = metrics().button_radius.min(10.0);
    let mut grid = view().flex_row().flex_wrap().gap(px(4.0)).max_w(px(520.0));
    for (value, label) in options {
        let on = value == selected;
        let pick = on_pick.clone();
        let value = value.clone();
        let tile = view()
            .min_w(px(96.0))
            .max_w(px(180.0))
            .h(px(30.0))
            .px(px(12.0))
            .flex_row()
            .items_center()
            .justify_center()
            .rounded(px(radius))
            .bg(if on { tok("accent.soft") } else { tok("hover") })
            .border(px(if on { 1.5 } else { 0.5 }))
            .border_color(if on {
                tok("accent")
            } else {
                tok("stroke.subtle")
            })
            .focusable(true)
            .label(label.clone())
            .role(AccessibilityRole::Radio)
            .accessibility_state(option_state(on))
            .child(
                text(label.clone())
                    .text_size(px(11.5))
                    .font_weight(if on {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(tok("fg.primary")),
            );
        grid = grid.child(tile.on_press(move |_: &()| pick(value.clone())));
    }
    grid.into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(n: usize) -> Vec<(String, String)> {
        (0..n).map(|i| (i.to_string(), format!("o{i}"))).collect()
    }

    #[test]
    fn states_reach_screen_readers() {
        assert_eq!(switch_state(true).checked, Some(Checked::True));
        assert_eq!(switch_state(false).checked, Some(Checked::False));
        assert!(option_state(true).selected && !option_state(false).selected);
    }

    #[test]
    fn anchors_count_rows_per_section() {
        use crate::form::Item;
        let row = || Item::Row {
            label: "x".into(),
            help: String::new(),
            tag: String::new(),
            control: Box::new(Item::Text("v".into())),
        };
        let items = vec![
            Item::Section("a".into()),
            row(),
            row(),
            Item::Section("b".into()),
            row(),
        ];
        assert_eq!(
            anchors(&items),
            vec![("a".to_string(), 2), ("b".to_string(), 1)]
        );
    }

    #[test]
    fn tiles_threshold() {
        assert!(use_tiles(&opts(6)));
        assert!(!use_tiles(&opts(7)));
    }

    #[test]
    fn segmented_only_for_few_short_options() {
        assert!(use_segmented(&opts(3)));
        assert!(!use_segmented(&opts(5)));
        let long = vec![
            ("a".into(), "很长很长很长很长很长很长的选项".into()),
            ("b".into(), "另一个很长很长的选项".into()),
        ];
        assert!(!use_segmented(&long));
    }
}
