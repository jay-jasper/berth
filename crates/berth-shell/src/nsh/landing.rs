//! 落地页（设计基础 spec §3）：没有 pane 时内容区中间一列——泊位图形、slogan、三条常用操作、快捷键提示；
//! 连接中、断开、停止重试时同一个版面，图形慢慢呼吸、不画操作。

use berth_i18n::tr;
use nsh_core::prelude::*;

use super::appearance::{fs_small, look, metrics, motion_on, tok};
use super::icons::{Icon, icon};
use super::{SidebarAction, sidebar_action};

/// 落地页显示什么。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LandingState {
    Ready,
    Connecting,
    Disconnected,
    /// 停止重试：原因。
    Stopped(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Landing {
    pub state: LandingState,
    /// 实际绑定的键（给人看的写法，空 = 没绑）。
    pub new_key: String,
    pub palette_key: String,
    pub settings_key: String,
    /// 原来写在空画布上的提示。
    pub notes: Vec<String>,
}

/// 状态的标题与说明（Ready 时是 slogan）。
pub(super) fn heading(state: &LandingState) -> (String, Option<String>) {
    match state {
        LandingState::Ready => (tr!("泊于此，行于远。").to_string(), None),
        LandingState::Connecting => (tr!("正在连接 daemon…").to_string(), None),
        LandingState::Disconnected => (tr!("daemon 已断开，正在重连…").to_string(), None),
        LandingState::Stopped(why) => (tr!("连不上，已停止重试").to_string(), Some(why.clone())),
    }
}

/// 进场：每块从下面 6pt 浮上来、淡入，一块比一块晚 50ms。
fn rise(el: nsh_core::element::View, at: usize, up: Signal<bool>) -> nsh_core::element::View {
    let on = motion_on();
    el.translate_y(move || px(if up.get() || !on { 0.0 } else { 6.0 }))
        .opacity(move || if up.get() { 1.0_f32 } else { 0.0 })
        .transition_all()
        .duration(if on { 500.0 } else { 120.0 })
        .delay(if on { 50.0 * at as f32 } else { 0.0 })
        .ease_out()
}

pub(super) fn keycap(k: &str) -> AnyElement {
    view()
        .h(px(16.0))
        .px(px(5.0))
        .flex_row()
        .items_center()
        .rounded(px(4.0))
        .border(px(0.5))
        .border_color(tok("stroke.strong"))
        .child(
            text(k.to_string())
                .font_family("monospace")
                .text_size(px(10.5))
                .text_color(tok("fg.tertiary")),
        )
        .into_element()
}

fn action_row(
    handle: u32,
    i: Icon,
    label: &str,
    key: &str,
    act: SidebarAction,
) -> nsh_core::element::View {
    let m = metrics();
    let mut row = view()
        .h(px(m.sidebar_row))
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(8.0))
        .rounded(px(m.sidebar_radius))
        .hover(|s| s.bg(tok("hover")))
        .label(label.to_string())
        .child(icon(i, 13.0, "fg.secondary"))
        .child(text(label.to_string()).text_color(tok("fg.primary")))
        .child(view().flex_1());
    if !key.is_empty() {
        row = row.child(keycap(key));
    }
    row.on_press(move |_: &()| sidebar_action(handle, act.clone()))
}

/// 内容区上面那一层：`left` / `right` 让开侧栏。
pub(super) fn layer(handle: u32, l: Landing, left: f32, right: f32) -> AnyElement {
    let up = signal(false);
    set_timeout(std::time::Duration::ZERO, move || up.set(true));
    let ready = l.state == LandingState::Ready;
    let (title, why) = heading(&l.state);
    let mut mark = view().child(icon(Icon::Berth, 52.0, "accent")).mb(px(6.0));
    if !ready && motion_on() {
        mark = mark.animate_pulse();
    }
    let mut col = view()
        .w(px(240.0))
        .flex_col()
        .items_center()
        // 只有操作行接点击：图形、标题、说明都让给底下的画布（右键菜单、拖文件）。
        .pointer_events(nsh_core::PointerEvents::BoxNone)
        .child(deco(rise(mark, 0, up)))
        .child(deco(rise(
            view().child(
                text(title)
                    .text_center()
                    .text_size(px(17.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .letter_spacing(px(-0.2))
                    .text_color(tok("fg.primary")),
            ),
            1,
            up,
        )));
    // 中文界面多一行英文 slogan（装饰）；英文界面标题已经是它。
    let sub = match (ready, berth_i18n::lang() == berth_i18n::Lang::En) {
        (true, false) => Some("Moor here. Sail far.".to_string()),
        (false, _) => why,
        _ => None,
    };
    if let Some(sub) = sub {
        col = col.child(deco(rise(
            view().mt(px(3.0)).child(
                text(sub)
                    .text_center()
                    .text_size(px(11.5))
                    .text_color(tok("fg.tertiary")),
            ),
            2,
            up,
        )));
    }
    if ready {
        let acts = view()
            .mt(px(16.0))
            .w_full()
            .flex_col()
            .gap(px(1.0))
            .child(action_row(
                handle,
                Icon::Plus,
                tr!("新建 pane"),
                &l.new_key,
                SidebarAction::New,
            ))
            .child(action_row(
                handle,
                Icon::Terminal,
                tr!("用命令新建…"),
                "",
                SidebarAction::NewWithCommand,
            ))
            .child(action_row(
                handle,
                Icon::Folder,
                tr!("添加仓库…"),
                "",
                SidebarAction::AddRepo,
            ));
        col = col.child(rise(acts, 3, up));
    }
    for n in l.notes {
        col = col.child(
            view()
                .mt(px(10.0))
                .pointer_events(nsh_core::PointerEvents::None)
                .child(
                    text(n)
                        .text_size(px(fs_small()))
                        .text_color(tok("fg.secondary")),
                ),
        );
    }
    let font = look().form.ui_font.clone();
    let mut root = overlay()
        .left(px(left))
        .right(px(right))
        .top_0()
        .bottom_0()
        .flex_col()
        .items_center()
        .justify_center()
        // 只有操作行接点击，空白处让给底下的画布（拖文件、右键菜单）。
        .pointer_events(nsh_core::PointerEvents::BoxNone)
        .text_size(px(look().form.ui_font_size))
        .child(col);
    if !font.is_empty() {
        root = root.font_family(font);
    }
    // 新剪纸：右下角一朵很淡的窗花（装饰，不接点击）。
    if look().form.decor == "chuanghua" {
        root = root.child(
            view()
                .absolute()
                .right(px(28.0))
                .bottom(px(28.0))
                .opacity(0.12)
                .pointer_events(nsh_core::PointerEvents::None)
                .child(icon(Icon::Chuanghua, 96.0, "accent")),
        );
    }
    if ready {
        let hint = [
            (l.palette_key, tr!("命令面板")),
            (l.settings_key, tr!("设置")),
        ]
        .into_iter()
        .filter(|(k, _)| !k.is_empty())
        .map(|(k, t)| format!("{k} {t}"))
        .collect::<Vec<_>>()
        .join(" · ");
        root = root.child(
            view()
                .absolute()
                .bottom(px(16.0))
                .left_0()
                .right_0()
                .flex_row()
                .justify_center()
                .pointer_events(nsh_core::PointerEvents::None)
                .child(rise(
                    view().child(
                        text(hint)
                            .text_size(px(11.5))
                            .text_color(tok("fg.tertiary")),
                    ),
                    4,
                    up,
                )),
        );
    }
    root.into_element()
}

/// 装饰（不接点击）：点、右键、拖文件都落到底下的画布上。
fn deco(e: impl IntoElement) -> nsh_core::element::View {
    view()
        .pointer_events(nsh_core::PointerEvents::None)
        .child(e)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopped_says_why() {
        let (_, why) = heading(&LandingState::Stopped("配置写错了".into()));
        assert_eq!(why.as_deref(), Some("配置写错了"));
        assert_eq!(heading(&LandingState::Ready).1, None);
    }
}
