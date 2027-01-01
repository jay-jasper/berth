//! 侧栏（界面改版 spec §6）：收件箱、仓库分组、worktree 行、两行的 pane 行、底部。

use super::SidebarRow;

/// 按显示宽度截断（中文两格），超出的用 `…` 结尾。
pub fn truncate_for_width(s: &str, max_cols: usize) -> String {
    let width = |c: char| match c as u32 {
        0x1100..=0x115f
        | 0x2e80..=0xa4cf
        | 0xac00..=0xd7a3
        | 0xf900..=0xfaff
        | 0xfe30..=0xfe4f
        | 0xff00..=0xff60
        | 0xffe0..=0xffe6
        | 0x1f300..=0x1faff
        | 0x20000..=0x3fffd => 2,
        _ => 1,
    };
    if max_cols == 0 {
        return String::new();
    }
    // 按字（字形簇）走：组合附加符号、变体选择符、肤色、ZWJ 连起来的 emoji 跟着前一个字，不拆开。
    let attaches = |c: char| {
        matches!(c as u32,
            0x0300..=0x036f | 0x1ab0..=0x1aff | 0x20d0..=0x20ff | 0xfe00..=0xfe0f
            | 0x1f3fb..=0x1f3ff | 0xe0020..=0xe007f | 0x200d
            // 希伯来、阿拉伯的点与元音记号。
            | 0x0591..=0x05bd | 0x05bf | 0x05c1..=0x05c2 | 0x05c4..=0x05c5 | 0x05c7
            | 0x0610..=0x061a | 0x064b..=0x065f | 0x0670 | 0x06d6..=0x06dc | 0x06df..=0x06e4
            | 0x06e7..=0x06e8 | 0x06ea..=0x06ed
            // 天城文（印地语等）的元音记号、virama。
            | 0x0900..=0x0903 | 0x093a..=0x093c | 0x093e..=0x094f | 0x0951..=0x0957
            | 0x0962..=0x0963
            // 泰文的元音、声调记号。
            | 0x0e31 | 0x0e34..=0x0e3a | 0x0e47..=0x0e4e)
    };
    // 区域指示符两个一对是一面国旗（两格）；带 FE0F 的按 emoji 画（两格）。
    let regional = |c: char| ('\u{1f1e6}'..='\u{1f1ff}').contains(&c);
    let mut clusters: Vec<(usize, usize)> = Vec::new(); // (起点字节, 宽)
    let (mut joined, mut flag_half) = (false, false);
    for (i, c) in s.char_indices() {
        let pairs = regional(c) && flag_half;
        if clusters.is_empty() || !(attaches(c) || joined || pairs) {
            clusters.push((i, if regional(c) { 2 } else { width(c) }));
            flag_half = regional(c);
        } else {
            flag_half = false;
            if c == '\u{fe0f}'
                && let Some(last) = clusters.last_mut()
            {
                last.1 = 2;
            }
        }
        joined = c == '\u{200d}';
    }
    if clusters.iter().map(|c| c.1).sum::<usize>() <= max_cols {
        return s.to_string();
    }
    let mut used = 0;
    let mut end = 0;
    for (k, &(_, w)) in clusters.iter().enumerate() {
        if used + w + 1 > max_cols {
            break;
        }
        used += w;
        end = clusters.get(k + 1).map_or(s.len(), |c| c.0);
    }
    let mut out = s[..end].to_string();
    out.push('…');
    out
}

/// 浏览器标签页的地址，侧栏里显示的样子：去掉协议头与结尾的斜杠。
pub fn browser_line(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    // 去掉主机前面的用户名、令牌（`user:token@`）：只看路径之前的那一段。
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let rest = match rest[..host_end].rfind('@') {
        Some(at) => &rest[at + 1..],
        None => rest,
    };
    rest.strip_suffix('/').unwrap_or(rest).to_string()
}

/// pane 行的第二行：按 `sidebar_rows` 的顺序拼出 latest（最新一句）、dir（目录）里有内容的几项。
/// port 另画成能点的胶囊；branch 在 worktree 那一行。
/// 任务行标题下面的几行（界面重做 spec §5.1）：照 `rows` 的顺序，最多 `max` 行。
/// agent 状态（在跑 / 等你）、最新一句话、目录末段；端口另画成胶囊，pane 行没有分支（分支在工作区那一行）。
pub fn row_detail_lines(row: &SidebarRow, rows: &[String], max: u8) -> Vec<String> {
    rows.iter()
        .filter_map(|r| match r.as_str() {
            "agent" => match row.ring {
                super::Ring::Working => Some(tr!("⟳ 运行").to_string()),
                super::Ring::Attention => Some(tr!("● 等你").to_string()),
                _ => None,
            },
            "latest" if !row.msg.is_empty() => Some(row.msg.clone()),
            "dir" if !row.hint.is_empty() => Some(
                row.hint
                    .trim_end_matches(['/', '\\'])
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or("")
                    .to_string(),
            ),
            _ => None,
        })
        .filter(|p| !p.is_empty())
        .take(usize::from(max))
        .collect()
}

/// 一行默认的颜色（0–5）：名字的 FNV 散列，同一个名字总是同一个颜色。
pub fn row_color_index(name: &str) -> u8 {
    let mut h: u32 = 0x811c_9dc5;
    for b in name.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    (h % 6) as u8
}

use berth_i18n::tr;
use nsh_core::element::desktop::{MenuItem, popup_menu};
use nsh_core::prelude::*;

use super::appearance::{fs_body, fs_caption, fs_small, look, metrics, motion_on, tok};
use super::icons::{Icon, icon, icon_button};
use super::{List, Ring, Sidebar, SidebarAction, SidebarEntry, WorktreeLine, sidebar_action};

thread_local! {
    /// 根视图的 owner：菜单的处理函数挂在它下面。挂在侧栏的 dynamic 下面的话，菜单开着时侧栏一刷新
    /// （agent 一有输出就会）处理函数就没了，选了也没反应。
    static MENU_OWNER: std::cell::RefCell<Option<Owner>> = const { std::cell::RefCell::new(None) };
}

/// engine 线程上、根视图里调用一次。
pub(super) fn install_menu_owner() {
    MENU_OWNER.with(|o| *o.borrow_mut() = Some(Owner::current()));
}

/// 在根视图的 owner 下运行（菜单、选文件这类比当前视图活得长的事）。
pub(super) fn run_rooted<R>(f: impl FnOnce() -> R) -> R {
    MENU_OWNER.with(|o| match o.borrow().as_ref() {
        Some(owner) => owner.run(f),
        None => f(),
    })
}

/// 弹出菜单（别的模块用）。
pub(super) fn popup(items: Vec<MenuItem>) {
    show_menu(items);
}

/// 弹出菜单。菜单在调用时就弹出来了，返回的 future 只报告它什么时候关，不用等。
#[allow(clippy::let_underscore_future)]
fn show_menu(items: Vec<MenuItem>) {
    MENU_OWNER.with(|o| match o.borrow().as_ref() {
        Some(owner) => {
            let _ = owner.run(|| popup_menu(items));
        }
        None => {
            let _ = popup_menu(items);
        }
    });
}

/// 侧栏一行能放下的字（12.5 pt 字时一格约 7 pt，字大了一格跟着宽；两格一个汉字）。
fn cols_for(width: f32) -> usize {
    ((width - 70.0) / (7.0 * fs_body() / 12.5)).max(8.0) as usize
}

pub(super) fn small(s: impl Into<String>, color: &'static str) -> AnyElement {
    text(s.into())
        .text_size(px(fs_small()))
        .text_color(tok(color))
        .into_element()
}

/// 分组标题：小号大写，右边放几个图标按钮。
fn group_header(label: &str, buttons: Vec<AnyElement>) -> AnyElement {
    let row = view()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .px(px(8.0))
        .pt(px(10.0))
        .pb(px(2.0))
        .child({
            // 分组标题用风格的标题字体（圆润：Caprasimo；水墨：宋体）。
            let family =
                berth_theme::form::heading_family(&look().form, berth_theme::Os::current());
            let mut t = text(label.to_uppercase())
                .text_size(px(fs_small()))
                .text_color(tok("fg.tertiary"));
            if !family.is_empty() {
                t = t.font_family(family);
            }
            view().flex_1().child(t)
        });
    // 行尾按钮悬停才出（窗口布局改版 spec §4）。
    let mut acts = view()
        .flex_row()
        .gap(px(2.0))
        .opacity(0.0)
        .pointer_events(nsh_core::PointerEvents::None)
        .group_hover(|s| s.opacity(1.0).pointer_events(nsh_core::PointerEvents::Auto));
    for b in buttons {
        acts = acts.child(b);
    }
    row.group().child(acts).into_element()
}

/// 状态 → 图标与令牌（spec §6：颜色加形状）。
pub(super) fn ring_look(r: Ring) -> Option<(Icon, &'static str)> {
    match r {
        Ring::Plain => None,
        Ring::Idle => Some((Icon::Circle, "status.idle")),
        Ring::Working => Some((Icon::Spinner, "status.working")),
        Ring::Attention => Some((Icon::Circle, "status.waiting")),
        Ring::Done => Some((Icon::Check, "status.done")),
        Ring::Error => Some((Icon::X, "status.error")),
    }
}

/// 已知 agent 的颜色与首字母（不用官方标志：品牌规范没查清之前用带色的首字母方块）。
fn agent_tile(agent: &str) -> (u32, String) {
    match agent {
        "claude" => (0xd97757, "C".into()),
        "codex" => (0x10a37f, "X".into()),
        "gemini" => (0x4285f4, "G".into()),
        "" => (0, String::new()),
        other => {
            let h = other
                .bytes()
                .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
            const HUES: [u32; 6] = [0x7b61ff, 0xe0306f, 0x2ec4b6, 0xf59f00, 0x3a86ff, 0x8f5bd8];
            (
                HUES[(h % 6) as usize],
                other.chars().next().unwrap_or('?').to_uppercase().collect(),
            )
        }
    }
}

/// pane 行左边 20 pt 的方块：agent 首字母或终端图标，右下角状态点。
/// agent 在等你确认：顶栏上出批准按钮（终端区 spec §3）。返回 agent 名；不是 agent、没在等 = None。
pub(super) fn approval_text(agent: &str, permission: bool) -> Option<String> {
    (!agent.is_empty() && permission).then(|| agent.to_string())
}

/// 顶栏右边的批准条：呼吸的点、「{agent} 等你确认」、↑ ↓ ↩ 允许（往 pane 里写对应的按键）。
fn approval_bar(handle: u32, pane: &str, agent: &str) -> AnyElement {
    use crate::form::ButtonKind;
    let mut dot = view()
        .w(px(7.0))
        .h(px(7.0))
        .rounded(px(4.0))
        .bg(tok("status.waiting"));
    if motion_on() {
        dot = dot.animate_pulse();
    }
    let send = |key: &'static str| {
        let pane = pane.to_string();
        move || {
            sidebar_action(
                handle,
                SidebarAction::SendKeys(pane.clone(), key.to_string()),
            )
        }
    };
    view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(px(8.0))
        .h(px(26.0))
        .rounded(px(13.0))
        .bg(tok("hover"))
        .child(dot)
        .child(small(tr!("{agent} 等你确认", agent = agent), "fg.primary"))
        .child(super::dialog::button(
            "↑",
            ButtonKind::Secondary,
            true,
            None,
            send("up"),
        ))
        .child(super::dialog::button(
            "↓",
            ButtonKind::Secondary,
            true,
            None,
            send("down"),
        ))
        .child(super::dialog::button(
            tr!("↩ 允许"),
            ButtonKind::Primary,
            true,
            None,
            send("enter"),
        ))
        .into_element()
}

/// 顶栏标题前的小记号：shell 是终端图标，agent 是它颜色的首字母；都不垫底色块（照 Rex）。
fn header_mark(agent: &str) -> AnyElement {
    let (color, letter) = agent_tile(agent);
    let mark = view()
        .w(px(16.0))
        .h(px(16.0))
        .flex_none()
        .items_center()
        .justify_center();
    match letter.is_empty() {
        true => mark.child(icon(Icon::Terminal, 14.0, "fg.secondary")),
        false => mark.child(
            text(letter)
                .text_size(px(fs_small()))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(color)),
        ),
    }
    .into_element()
}

fn agent_badge(agent: &str, ring: Ring) -> AnyElement {
    let (color, letter) = agent_tile(agent);
    let mut tile = view()
        .w(px(20.0))
        .h(px(20.0))
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(6.0));
    tile = if letter.is_empty() {
        tile.bg(tok("bg.raised"))
            .child(icon(Icon::Terminal, 13.0, "fg.secondary"))
    } else {
        tile.bg(rgb(color)).child(
            text(letter)
                .text_size(px(fs_small()))
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(0xffffff)),
        )
    };
    let mut wrap = view().w(px(22.0)).h(px(22.0)).flex_none().child(tile);
    if let Some((_, token)) = ring_look(ring) {
        let mut dot = view()
            .absolute()
            .right(px(0.0))
            .bottom(px(0.0))
            .w(px(9.0))
            .h(px(9.0))
            .rounded(px(5.0))
            .bg(tok(token))
            .border(px(2.0))
            .border_color(tok("bg.sidebar"));
        // 等你的点轻轻呼吸（外观关了动效、或系统要求减少动态效果时 nsh 不动）。
        if ring == Ring::Attention && motion_on() {
            dot = dot.animate_pulse();
        }
        wrap = wrap.child(dot);
    }
    wrap.into_element()
}

/// 侧栏的底色：有系统材质时只盖一部分，透出底下的毛玻璃（spec §5.9）。
pub(super) fn sidebar_bg() -> Rgba {
    match super::appearance::material() {
        true => {
            super::appearance::tok_alpha("bg.sidebar", super::appearance::tint_alpha(look().dark))
        }
        false => tok("bg.sidebar"),
    }
}

/// 「＋」的新建菜单（窗口布局改版 spec §4）。
pub(super) fn show_new_menu(handle: u32) {
    show_menu(vec![
        MenuItem::new(tr!("新建 pane"))
            .on_select(move || sidebar_action(handle, SidebarAction::New)),
        MenuItem::new(tr!("用命令新建…"))
            .on_select(move || sidebar_action(handle, SidebarAction::NewWithCommand)),
        MenuItem::new(tr!("添加仓库…"))
            .on_select(move || sidebar_action(handle, SidebarAction::AddRepo)),
    ]);
}

/// 平时侧栏标题行收在窗口顶上，只露出这么高一条（能拖窗口、鼠标进来就滑下来）。
pub(super) const REST_TOP: f32 = 10.0;

/// 标题行平时往上收多少：整行藏起来，只留 [`REST_TOP`]。
pub(super) fn title_shift(height: f32) -> f32 {
    (height - REST_TOP).max(0.0)
}

/// 侧栏标题行多高：和内容区顶栏一样高。
pub(super) fn title_row_height() -> f32 {
    let title_bar = *super::TITLE_BAR.lock().expect("title bar lock");
    header_height(title_bar, nsh_core::element::desktop::title_bar().top.0)
}

/// 选中行的底色令牌和圆角（设计基础 spec §2）：胶囊 = 选中的一颗 `bg.panel` 白胶囊；
/// 彩条、无 = `selected`；填色用这一行自己的颜色，这里不给（调用方画）。
pub(super) fn row_fill(
    style: berth_theme::form::RowStyle,
    selected: bool,
    row_h: f32,
) -> (Option<&'static str>, f32) {
    row_fill_with(
        style,
        selected,
        row_h,
        look().form.pills,
        metrics().sidebar_radius,
    )
}

/// `row_fill` 的计算：胶囊行只在风格开了胶囊（`pills`）时全圆角；新剪纸、极光这种方一点的风格用
/// 它自己的圆角（`radius`）。
fn row_fill_with(
    style: berth_theme::form::RowStyle,
    selected: bool,
    row_h: f32,
    pills: bool,
    radius: f32,
) -> (Option<&'static str>, f32) {
    use berth_theme::form::RowStyle;
    let pill = if pills { row_h / 2.0 } else { radius };
    match (style, selected) {
        (RowStyle::Pill, true) => (Some("bg.panel"), pill),
        (RowStyle::Pill, false) => (None, pill),
        (RowStyle::Stripe | RowStyle::Plain, true) => (Some("selected"), radius),
        _ => (None, radius),
    }
}

/// 侧栏标题行（窗口布局改版 spec §2）：没有字。平时收在顶上；鼠标到顶上，整列滑下来，
/// 红绿灯和右端「收起侧栏」「新建」淡入；离开再滑回去。整行能拖动窗口。
pub(super) fn sidebar_title(
    handle: u32,
    hover: super::lights::HoverCtl,
    lights_on: bool,
) -> AnyElement {
    use super::hover::HoverIn;
    let edges = nsh_core::element::desktop::title_bar();
    // 系统的窗口按钮在这一行上时让开：侧栏在左让左边的（GNOME 可以放左边），在右让右边的（Windows）。
    let left_side = look().form.sidebar_side == berth_theme::form::SidebarSide::Left;
    let (gap_l, gap_r) = match left_side {
        true => (edges.left.0, 0.0),
        false => (0.0, edges.right.0),
    };
    let h = hover.state;
    let corner = move || h.get().corner;
    let fade = super::lights::fade_ms();
    let (enter, leave) = (hover.clone(), hover);
    let mut left = view().relative().flex_1().h_full();
    if lights_on {
        left = left.child(
            view()
                .absolute()
                .left(px(16.0 + gap_l))
                .top(px(0.0))
                .bottom(px(0.0))
                .flex_row()
                .items_center()
                .child(super::lights::lights(corner)),
        );
    }
    let buttons = view()
        .flex_row()
        .gap(px(2.0))
        .pr(px(10.0 + gap_r))
        .opacity(move || if corner() { 1.0_f32 } else { 0.0 })
        .pointer_events(move || {
            if corner() {
                nsh_core::PointerEvents::Auto
            } else {
                nsh_core::PointerEvents::None
            }
        })
        .transition_opacity()
        .duration(fade)
        .child(icon_button(
            Icon::PanelLeft,
            tr!("收起侧栏"),
            move || sidebar_action(handle, SidebarAction::ToggleSidebar),
        ))
        .child(icon_button(Icon::Plus, tr!("新建"), move || {
            show_new_menu(handle)
        }));

    view()
        .h(px(title_row_height()))
        .flex_none()
        .flex_row()
        .items_center()
        .window_drag(true)
        .on_mouse_enter(move |_: &MouseEvent| enter.feed(HoverIn::EnterCorner))
        .on_mouse_leave(move |_: &MouseEvent| leave.feed(HoverIn::LeaveCorner))
        .child(left)
        .child(buttons)
        .into_element()
}

/// 底部的搜索框露不露：鼠标在底栏上、框里有焦点、或正在过滤。
pub(super) fn search_shown(hover: bool, focused: bool, query: &str) -> bool {
    hover || focused || !query.trim().is_empty()
}

/// 侧栏底栏：左边搜索（平时只有放大镜，鼠标到底栏上底色从左边展开、框淡入），
/// 右边收件箱（角标是未读数）、文件右栏、设置。不在列表的 dynamic 里：侧栏一刷新输入框不丢焦点。
pub(super) fn sidebar_footer(
    handle: u32,
    inbox: impl Fn() -> (String, usize) + 'static,
    query: Signal<String>,
    escape: Option<super::lights::HoverCtl>,
) -> AnyElement {
    let m = metrics();
    let hovered = signal(false);
    let focused = signal(false);
    let shown = move || search_shown(hovered.get(), focused.get(), &query.get());
    let (slide, fade) = match motion_on() {
        true => (180.0, 120.0),
        false => (0.0, 0.0),
    };
    let radius = m.input_radius.max(6.0);
    // 底色：从放大镜那头横着展开（只动 transform 和透明度，不动布局）。
    let wash = view()
        .absolute()
        .top(px(0.0))
        .bottom(px(0.0))
        .left(px(0.0))
        .right(px(0.0))
        .rounded(px(radius))
        .bg(tok("hover"))
        .pointer_events(nsh_core::PointerEvents::None)
        .origin_left()
        .scale_x(move || if shown() { 1.0_f32 } else { 0.25 })
        .opacity(move || if shown() { 1.0_f32 } else { 0.0 })
        .transition_all()
        .duration(slide)
        .ease_out();
    let glass = view()
        .absolute()
        .left(px(6.0))
        .top(px(0.0))
        .bottom(px(0.0))
        .flex_row()
        .items_center()
        .pointer_events(nsh_core::PointerEvents::None)
        .child(super::icons::icon(Icon::Search, 13.0, "fg.secondary"));
    let field = nsh_core::element::input()
        .flex_1()
        .min_w(px(0.0))
        .h(px(26.0))
        .pl(px(24.0))
        .pr(px(6.0))
        .text_color(tok("fg.primary"))
        .text_size(px(fs_small()))
        // 框会随侧栏重建（⌘B、拖宽、浮出 / 固定两个框）：带上正在过滤的字，免得框空着却在过滤。
        .default_value(query.get_untracked())
        .placeholder(tr!("搜索").to_string())
        .auto_correct(false)
        .opacity(move || if shown() { 1.0_f32 } else { 0.0 })
        .translate_x(move || px(if shown() { 0.0 } else { -4.0 }))
        .transition_all()
        .duration(fade)
        .on_focus(move || focused.set(true))
        .on_blur(move || focused.set(false))
        .on_change(move |t: &str| query.set(t.to_owned()))
        // macOS 上正在编辑的框只报 `key_press`：Esc 收起浮出的侧栏。
        .on_key_press(move |key: &str| {
            if key == "Escape"
                && let Some(h) = &escape
            {
                h.feed(super::hover::HoverIn::Escape);
            }
        });
    let search = view()
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .h(px(26.0))
        .flex_row()
        .items_center()
        .child(wash)
        .child(glass)
        .child(field);
    let icons = dynamic(move || {
        let (title, unread) = inbox();
        let mut inbox = view()
            .relative()
            .child(icon_button(Icon::Inbox, &title, move || {
                sidebar_action(handle, SidebarAction::ToggleInbox)
            }));
        if unread > 0 {
            inbox = inbox.child(
                view()
                    .absolute()
                    .top(px(-2.0))
                    .right(px(-3.0))
                    .px(px(3.0))
                    .rounded(px(6.0))
                    .bg(tok("accent"))
                    .pointer_events(nsh_core::PointerEvents::None)
                    .child(
                        text(if unread > 99 {
                            "99+".to_string()
                        } else {
                            unread.to_string()
                        })
                        .text_size(px(9.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(tok("bg.panel")),
                    ),
            );
        }
        view()
            .flex_none()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .child(inbox)
            .child(icon_button(Icon::Folder, tr!("文件栏"), move || {
                sidebar_action(
                    handle,
                    SidebarAction::RailToggle(berth_theme::form::RailPanel::Files),
                )
            }))
            .child(icon_button(Icon::Settings, tr!("设置"), move || {
                sidebar_action(handle, SidebarAction::Settings)
            }))
            .into_element()
    });
    view()
        .h(px(40.0))
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(px(8.0))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .child(search)
        .child(icons)
        .into_element()
}

/// 按标题过滤侧栏（不分大小写）；分组标题只在组里还有行时留下。空查询原样返回。
pub(super) fn filter_rows(entries: &[SidebarEntry], q: &str) -> Vec<SidebarEntry> {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return entries.to_vec();
    }
    let hit = |s: &str| s.to_lowercase().contains(&q);
    let mut out = Vec::new();
    // 还没输出的分组标题：仓库一层、worktree / 目录一层。
    let mut top: Option<SidebarEntry> = None;
    let mut sub: Option<SidebarEntry> = None;
    for e in entries {
        match e {
            SidebarEntry::Repo { .. }
            | SidebarEntry::Others
            | SidebarEntry::HostsTitle
            | SidebarEntry::LocalTitle => {
                top = Some(e.clone());
                sub = None;
            }
            SidebarEntry::Worktree(_) | SidebarEntry::Folder { .. } => sub = Some(e.clone()),
            SidebarEntry::Pane { row, .. } if hit(&row.label) => {
                out.extend(top.take());
                out.extend(sub.take());
                out.push(e.clone());
            }
            SidebarEntry::Pane { .. } => {}
            SidebarEntry::Host { name, rows, .. } => {
                if hit(name) || rows.iter().any(|r| hit(&r.label)) {
                    out.extend(top.take());
                    out.push(e.clone());
                }
            }
        }
    }
    out
}

pub(super) fn sidebar_view(
    handle: u32,
    width: f32,
    status: String,
    sidebar: Option<Sidebar>,
) -> AnyElement {
    let a = look();
    let cols = cols_for(width);
    let mut col = view()
        .w(px(width))
        .h_full()
        .flex_col()
        .gap(px(1.0))
        .px(px(6.0))
        .pb(px(6.0))
        .text_color(tok("fg.primary"))
        .text_size(px(a.form.ui_font_size));
    if !a.form.ui_font.is_empty() {
        col = col.font_family(a.form.ui_font.clone());
    }
    let Some(sb) = sidebar else {
        return col.child(small(status, "fg.secondary")).into_element();
    };
    let mut list = scroll().flex_1();
    if let Some(items) = sb.inbox {
        if items.is_empty() {
            list = list.child(
                view()
                    .px(px(10.0))
                    .child(small(tr!("（空）"), "fg.tertiary")),
            );
        }
        for item in items {
            let id = item.id;
            let bar = if item.unread {
                "status.waiting"
            } else {
                "stroke.strong"
            };
            let mut card = view()
                .flex_col()
                .gap(px(2.0))
                .mx(px(4.0))
                .my(px(2.0))
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(a.form.radii().1))
                .bg(tok("bg.raised"))
                .border_l(px(3.0))
                .border_color(tok(bar))
                .child(text(truncate_for_width(&item.title, cols)));
            if !item.body.is_empty() {
                card = card.child(small(
                    truncate_for_width(&item.body, cols * 2),
                    "fg.secondary",
                ));
            }
            list = list.child(
                card.on_press(move |_: &()| sidebar_action(handle, SidebarAction::OpenItem(id))),
            );
        }
    }
    for entry in sb.entries {
        list = match entry {
            SidebarEntry::Repo {
                root,
                name,
                warnings,
            } => {
                let (new_root, forget_root) = (root.clone(), root);
                let more = icon_button(Icon::More, tr!("更多"), move || {
                    let forget = forget_root.clone();
                    let issue = forget_root.clone();
                    let (try_new, try_cmp) = (forget_root.clone(), forget_root.clone());
                    show_menu(vec![
                        MenuItem::new(tr!("一题多做…")).on_select(move || {
                            sidebar_action(handle, SidebarAction::TryStart(try_new.clone()))
                        }),
                        MenuItem::new(tr!("比较一题多做…")).on_select(move || {
                            sidebar_action(handle, SidebarAction::TryCompare(try_cmp.clone()))
                        }),
                        MenuItem::new(tr!("从 issue 开工…"))
                            .symbol("exclamationmark.circle")
                            .on_select(move || {
                                sidebar_action(handle, SidebarAction::IssueStart(issue.clone()))
                            }),
                        MenuItem::new(tr!("不再显示这个仓库"))
                            .destructive(true)
                            .on_select(move || {
                                sidebar_action(handle, SidebarAction::ForgetRepo(forget.clone()))
                            }),
                    ]);
                });
                let plus = icon_button(Icon::Plus, tr!("新建 worktree"), move || {
                    sidebar_action(handle, SidebarAction::NewWorktree(new_root.clone()))
                });
                let mut buttons = vec![plus, more];
                if !warnings.is_empty() {
                    buttons.insert(0, icon(Icon::Warning, 13.0, "status.working"));
                }
                let mut l = list.child(group_header(&name, buttons));
                for w in warnings {
                    l = l.child(view().px(px(10.0)).child(small(w, "status.working")));
                }
                l
            }
            SidebarEntry::Worktree(w) => worktree_lines(handle, list, w, cols),
            SidebarEntry::Pane { row, indent } => pane_lines(handle, list, row, indent, cols),
            SidebarEntry::Folder { name, .. } => list.child(group_header(&name, Vec::new())),
            SidebarEntry::Others => list.child(group_header(tr!("其他"), Vec::new())),
            SidebarEntry::HostsTitle => list.child(group_header(tr!("其他机器"), Vec::new())),
            SidebarEntry::LocalTitle => list.child(group_header(tr!("本机"), Vec::new())),
            SidebarEntry::Host {
                name,
                line,
                waiting,
                rows,
                requests,
            } => host_lines(handle, list, name, line, waiting, rows, requests),
        };
    }
    col = col.child(list);
    for n in sb.notices {
        col = col.child(view().px(px(8.0)).child(small(n, "status.error")));
    }
    if let Some(line) = sb.status_line {
        col = col.child(view().px(px(8.0)).child(small(line, "fg.secondary")));
    }
    // 没连上、放大了、有新版本：底部上面一行（连上了什么也不说，窗口布局改版 spec §4）。
    if !sb.footer.is_empty() {
        col = col.child(view().px(px(8.0)).child(small(sb.footer, "status.working")));
    }
    // 水墨风格的「泊」印章：危险色描边的小方框、宋体（界面重做 spec §5.3）。
    if a.form.seal {
        col = col.child(
            view()
                .flex_row()
                .justify_end()
                .px(px(10.0))
                .pb(px(2.0))
                .child(
                    view()
                        .w(px(18.0))
                        .h(px(18.0))
                        .items_center()
                        .justify_center()
                        .rounded(px(2.0))
                        .border(px(1.0))
                        .border_color(tok("status.error"))
                        .child(
                            text("泊")
                                .font_family(berth_theme::form::heading_family(
                                    &berth_theme::Form {
                                        heading_font: "serif-cjk".into(),
                                        ..a.form.clone()
                                    },
                                    berth_theme::Os::current(),
                                ))
                                .text_size(px(12.0))
                                .text_color(tok("status.error")),
                        ),
                ),
        );
    }
    // 配置警告不写进状态文字，收成一个小标，点了看详情（界面重做 spec §5.1）。
    let warnings = super::config_warnings();
    if warnings > 0 {
        col = col.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .mx(px(6.0))
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .hover(|s| s.bg(tok("hover")))
                .child(icon(Icon::Warning, 12.0, "status.waiting"))
                .child(small(
                    tr!("配置 {n}", n = warnings).to_string(),
                    "status.waiting",
                ))
                .label(tr!("配置有 {n} 处问题，点了看详情", n = warnings).to_string())
                .on_press(move |_: &()| sidebar_action(handle, SidebarAction::ShowConfigWarnings)),
        );
    }
    if !status.is_empty() {
        col = col.child(view().px(px(8.0)).child(small(status, "fg.secondary")));
    }
    col.into_element()
}

/// 一个小胶囊（状态、端口）。
fn chip(label: String, fg: &'static str, bg: &'static str) -> AnyElement {
    view()
        .flex_none()
        .px(px(6.0))
        .rounded(px(8.0))
        .bg(tok(bg))
        .child(text(label).text_size(px(fs_caption())).text_color(tok(fg)))
        .into_element()
}

pub(super) fn text_button(label: String, primary: bool, action: impl Fn() + 'static) -> AnyElement {
    let (bg, fg) = if primary {
        ("accent", "fg.on_accent")
    } else {
        ("hover", "fg.primary")
    };
    // 侧栏、卡片里的按钮：平台小一号的按钮（高度比正文按钮矮 4，圆角、左右照平台）。
    let m = metrics();
    view()
        .h(px(m.button_height - 4.0))
        .justify_center()
        .px(px(m.button_pad_x))
        .rounded(px(m.button_radius))
        .bg(tok(bg))
        .hover(|s| s.bg(tok(if primary { "accent2" } else { "pressed" })))
        .child(text(label).text_size(px(fs_small())).text_color(tok(fg)))
        .on_press(move |_: &()| action())
        .into_element()
}

/// 别的机器（ADE F5）：标题行（点它打开那台机器的窗口），下面按工作区列出它的 pane（点一个在本机的分屏里打开），
/// 再下面是在等回答的请求（这里直接答；表单要到那台机器的窗口）。
fn host_lines(
    handle: u32,
    mut list: List,
    name: String,
    line: String,
    waiting: bool,
    rows: Vec<super::HostRow>,
    requests: Vec<super::HostRequest>,
) -> List {
    let open = name.clone();
    let more = icon_button(Icon::More, tr!("更多"), move || {
        show_menu(vec![
            MenuItem::new(tr!("重新连"))
                .symbol("arrow.clockwise")
                .on_select(move || sidebar_action(handle, SidebarAction::ReconnectHosts)),
        ]);
    });
    list = list.child(
        view()
            .flex_row()
            .items_center()
            .child(
                view().flex_1().child(
                    view()
                        .flex_col()
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .hover(|s| s.bg(tok("hover")))
                        .focusable(true)
                        .label(tr!("打开 {name} 的窗口", name = name).to_string())
                        .on_press(move |_: &()| {
                            sidebar_action(handle, SidebarAction::OpenHost(open.clone()))
                        })
                        .child(
                            text(name.clone())
                                .text_size(px(fs_body()))
                                .text_color(tok("fg.primary")),
                        )
                        .child(small(
                            line,
                            if waiting {
                                "status.waiting"
                            } else {
                                "fg.tertiary"
                            },
                        )),
                ),
            )
            .child(more),
    );
    let mut group = String::new();
    for r in rows {
        if r.group != group {
            group = r.group.clone();
            if !group.is_empty() {
                list = list.child(
                    view()
                        .pl(px(20.0))
                        .pt(px(2.0))
                        .child(small(group.clone(), "fg.tertiary")),
                );
            }
        }
        let (host, id) = (name.clone(), r.id.clone());
        let tone = match r.look {
            super::HostLook::Working => "status.working",
            super::HostLook::Waiting => "status.waiting",
            super::HostLook::Idle => "fg.tertiary",
        };
        list = list.child(
            view()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .pl(px(20.0))
                .pr(px(8.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .hover(|s| s.bg(tok("hover")))
                .focusable(true)
                .label(tr!("在这里打开：{pane}", pane = r.label).to_string())
                .on_press(move |_: &()| {
                    sidebar_action(
                        handle,
                        SidebarAction::OpenHostPane(host.clone(), id.clone()),
                    )
                })
                .child(view().w(px(6.0)).h(px(6.0)).rounded(px(3.0)).bg(tok(tone)))
                .child(
                    text(r.label)
                        .text_size(px(fs_body()))
                        .text_color(tok("fg.secondary")),
                ),
        );
    }
    for q in requests {
        let mut buttons = view().flex_row().gap(px(6.0)).pt(px(4.0));
        if q.form {
            let host = name.clone();
            buttons = buttons.child(text_button(
                tr!("到那台机器的窗口里答").to_string(),
                false,
                move || sidebar_action(handle, SidebarAction::OpenHost(host.clone())),
            ));
        } else {
            let answer = |allow: bool| {
                let (host, id, pane, full) = (name.clone(), q.id, q.pane.clone(), q.full.clone());
                move || {
                    sidebar_action(
                        handle,
                        SidebarAction::AnswerHostFeed {
                            host: host.clone(),
                            id,
                            pane: pane.clone(),
                            full: full.clone(),
                            allow,
                        },
                    )
                }
            };
            buttons = buttons
                .child(text_button(
                    tr!("允许这一次").to_string(),
                    true,
                    answer(true),
                ))
                .child(text_button(tr!("拒绝").to_string(), false, answer(false)));
        }
        list = list.child(
            view()
                .ml(px(20.0))
                .mr(px(8.0))
                .my(px(2.0))
                .p(px(8.0))
                .rounded(px(8.0))
                .bg(tok("hover"))
                .child(small(q.pane_label, "fg.tertiary"))
                .child(small(q.summary, "status.waiting"))
                .child(buttons),
        );
    }
    list
}

fn worktree_lines(handle: u32, mut list: List, w: WorktreeLine, cols: usize) -> List {
    let a = look();
    let id = w.id.clone();
    let (pane_id, status_id, remove_id) = (id.clone(), id.clone(), id.clone());
    let main = w.main;
    let level = w.level;
    let more = icon_button(Icon::More, tr!("更多"), move || {
        let (s, r) = (status_id.clone(), remove_id.clone());
        let ws = format!("wt:{s}");
        let mut items = vec![
            MenuItem::new(tr!("设状态与备注…"))
                .symbol("tag")
                .on_select(move || {
                    sidebar_action(handle, SidebarAction::WorktreeStatus(s.clone()))
                }),
        ];
        // 放手程度：这个 worktree 的工作区里，Berth 自己拦下来问的那几处问不问。
        items.push(MenuItem::separator());
        for (n, label) in [
            (0, tr!("谨慎：开终端、写文件、仓库命令都先问")),
            (1, tr!("常规：Chat 写文件不再问")),
            (2, tr!("放手：开终端也不问，仓库命令不等批准")),
        ] {
            let ws = ws.clone();
            items.push(
                MenuItem::new(label).checked(level == n).on_select(move || {
                    sidebar_action(handle, SidebarAction::SetLevel(ws.clone(), n))
                }),
            );
        }
        if !main {
            items.push(MenuItem::separator());
            items.push(
                MenuItem::new(tr!("删除 worktree…"))
                    .symbol("trash")
                    .destructive(true)
                    .on_select(move || {
                        sidebar_action(handle, SidebarAction::WorktreeRemove(r.clone()))
                    }),
            );
        }
        show_menu(items);
    });
    let branch = if w.branch.is_empty() {
        w.title.clone()
    } else {
        w.branch.clone()
    };
    let mut head = view()
        .group()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(px(8.0))
        .py(px(3.0))
        .rounded(px(a.form.radii().0.max(4.0)))
        .hover(|s| s.bg(tok("hover")))
        .child(icon(Icon::Branch, 13.0, "fg.tertiary"))
        .child(
            view().flex_1().child(
                text(truncate_for_width(&branch, cols.saturating_sub(10)))
                    .text_color(tok("fg.secondary")),
            ),
        );
    if !w.status.is_empty() {
        head = head.child(chip(w.status.clone(), "accent", "accent.soft"));
    }
    head = head
        .child(
            view()
                // 没悬停时看不见也点不到（触摸屏上不会点中看不见的按钮）。
                .opacity(0.0)
                .pointer_events(nsh_core::PointerEvents::None)
                .group_hover(|s| s.opacity(1.0).pointer_events(nsh_core::PointerEvents::Auto))
                .child(icon_button(
                    Icon::Plus,
                    tr!("在这个 worktree 新建 pane"),
                    move || sidebar_action(handle, SidebarAction::WorktreePane(pane_id.clone())),
                )),
        )
        .child(more);
    if !w.comment.is_empty() {
        head = head.tooltip(super::icons::tip(w.comment.clone()));
    }
    list = list.child(head);
    if let Some((label, url, failed)) = w.pr {
        let mut row = view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .pl(px(26.0))
            .pr(px(8.0))
            .child(
                view()
                    .flex_1()
                    .child(small(label, if failed { "status.error" } else { "accent" }))
                    .on_press(move |_: &()| {
                        sidebar_action(handle, SidebarAction::OpenPr(url.clone()))
                    }),
            );
        if failed {
            let fid = id.clone();
            row = row.child(text_button(tr!("交给 agent").into(), false, move || {
                sidebar_action(handle, SidebarAction::FixChecks(fid.clone()))
            }));
        }
        list = list.child(row);
    }
    if let Some((line, is_error)) = w.progress {
        let mut row = view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .pl(px(26.0))
            .pr(px(8.0))
            .child(view().flex_1().child(small(
                line,
                if is_error {
                    "status.error"
                } else {
                    "fg.secondary"
                },
            )));
        if w.can_retry {
            let rid = id.clone();
            row = row.child(icon_button(Icon::Retry, tr!("重试"), move || {
                sidebar_action(handle, SidebarAction::WorktreeRetry(rid.clone()))
            }));
        }
        list = list.child(row);
    }
    for n in w.notes {
        list = list.child(
            view()
                .pl(px(26.0))
                .child(small(format!("! {n}"), "fg.secondary")),
        );
    }
    if !w.pending.is_empty() {
        let hashes: Vec<String> = w.pending.iter().map(|(_, h)| h.clone()).collect();
        let mut card = view()
            .flex_col()
            .gap(px(4.0))
            .mx(px(6.0))
            .my(px(4.0))
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(a.form.radii().1))
            .bg(tok("bg.raised"))
            .border_l(px(3.0))
            .border_color(tok("status.working"))
            .child(text(tr!("仓库要运行这些命令")).font_weight(FontWeight::SEMIBOLD));
        for (c, _) in w.pending {
            card = card.child(
                text(c)
                    .font_family("monospace")
                    .text_size(px(fs_small()))
                    .text_color(tok("fg.secondary")),
            );
        }
        let (aid, sid) = (id.clone(), id.clone());
        card = card.child(
            view()
                .flex_row()
                .gap(px(6.0))
                .child(text_button(
                    tr!("批准并运行").into(),
                    true,
                    move || {
                        sidebar_action(
                            handle,
                            SidebarAction::Approve {
                                id: aid.clone(),
                                hashes: hashes.clone(),
                            },
                        )
                    },
                ))
                .child(text_button(tr!("不运行").into(), false, move || {
                    sidebar_action(handle, SidebarAction::Skip(sid.clone()))
                })),
        );
        list = list.child(card);
    }
    list
}

fn pane_lines(handle: u32, mut list: List, row: SidebarRow, indent: bool, cols: usize) -> List {
    let a = look();
    let id = row.id.clone();
    let details = row_detail_lines(
        &row,
        &a.form.sidebar_rows,
        a.form.row_lines.saturating_sub(1),
    );
    let row_color = super::appearance::ROW_COLORS[usize::from(row.color % 6)];
    let name_cols = cols.saturating_sub(if indent { 8 } else { 6 });
    let mut name = text(truncate_for_width(&row.label, name_cols));
    if row.selected {
        name = name.font_weight(FontWeight::SEMIBOLD);
    }
    let mut first = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(view().flex_1().child(name));
    if row.unread {
        first = first.child(
            view()
                .w(px(6.0))
                .h(px(6.0))
                .rounded(px(3.0))
                .bg(tok("status.waiting")),
        );
    }
    if row.ring == Ring::Working {
        let mut spin = view()
            .flex_none()
            .child(icon(Icon::Spinner, 12.0, "status.working"));
        if motion_on() {
            spin = spin.animate_spin();
        }
        first = first.child(spin);
    }
    // 右侧：状态的字（出错的退出码、休眠）或悬停时的操作。
    if !matches!(row.ring, Ring::Plain)
        || row.status.starts_with('✕')
        || row.status.starts_with('☾')
    {
        let tone = ring_look(row.ring).map_or("fg.tertiary", |(_, t)| t);
        if row.status.starts_with('✕') || row.status.starts_with('☾') {
            first = first.child(small(row.status.clone(), tone));
        }
    }
    let mut acts = view()
        .flex_row()
        .gap(px(1.0))
        .opacity(0.0)
        .pointer_events(nsh_core::PointerEvents::None)
        .group_hover(|s| s.opacity(1.0).pointer_events(nsh_core::PointerEvents::Auto));
    // 悬停只出一个「⋯」（照 Rex）：放到右边、休眠、关闭都在它的菜单里，按钮不盖住名字。
    let beside = !row.selected && !row.beside;
    let can_rest = row.can_rest;
    let (bid, rid) = (id.clone(), id.clone());
    let (rv, cl, rn, pk, co) = (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
    let browser = !row.browser.is_empty();
    let next_color = (row.color + 1) % 6;
    acts = acts.child(icon_button(Icon::More, tr!("更多"), move || {
        let (rv, cl, rn, pk, co) = (rv.clone(), cl.clone(), rn.clone(), pk.clone(), co.clone());
        let mut items = Vec::new();
        if beside {
            let bid = bid.clone();
            items.push(
                MenuItem::new(tr!("放到当前栏的右边"))
                    .on_select(move || sidebar_action(handle, SidebarAction::Beside(bid.clone()))),
            );
        }
        if can_rest {
            let rid = rid.clone();
            items.push(
                MenuItem::new(tr!("休眠：停掉进程省内存，点它时接回会话"))
                    .on_select(move || sidebar_action(handle, SidebarAction::Rest(rid.clone()))),
            );
        }
        let ci = rv.clone();
        items.extend([
            MenuItem::new(tr!("看改动"))
                .on_select(move || sidebar_action(handle, SidebarAction::Review(rv.clone()))),
            MenuItem::new(tr!("把失败的 CI 交给 agent"))
                .on_select(move || sidebar_action(handle, SidebarAction::CiFix(ci.clone()))),
            MenuItem::new(tr!("改名…"))
                .symbol("pencil")
                .on_select(move || sidebar_action(handle, SidebarAction::Rename(rn.clone()))),
            MenuItem::new(tr!("换个颜色")).on_select(move || {
                sidebar_action(
                    handle,
                    SidebarAction::SetRowColor {
                        id: co.clone(),
                        color: next_color,
                    },
                )
            }),
        ]);
        if browser {
            items.push(
                MenuItem::new(tr!("拾取网页元素"))
                    .symbol("cursorarrow.click")
                    .on_select(move || {
                        sidebar_action(handle, SidebarAction::PickElement(pk.clone()))
                    }),
            );
        }
        items.push(MenuItem::separator());
        items.push(
            MenuItem::new(tr!("关闭"))
                .symbol("xmark")
                .destructive(true)
                .on_select(move || sidebar_action(handle, SidebarAction::Close(cl.clone()))),
        );
        show_menu(items);
    }));
    // 快捷键提示：平时在行尾，悬停时让位给操作按钮（窗口布局改版 spec §4）。
    // 操作按钮悬停时浮在提示上面（不占行宽，名字不被挤短）。
    if row.shortcut.is_empty() {
        first = first.child(acts);
    } else {
        first = first.child(
            view()
                .relative()
                .flex_none()
                .flex_row()
                .items_center()
                .child(
                    view()
                        .group_hover(|s| s.opacity(0.0))
                        .child(small(row.shortcut.clone(), "fg.tertiary")),
                )
                .child(acts.absolute().right(px(0.0)).top(px(-3.0))),
        );
    }
    let mut body = view()
        .flex_1()
        .flex_col()
        .gap(px(1.0))
        .min_w(px(0.0))
        .child(first);
    for d in &details {
        body = body.child(small(truncate_for_width(d, name_cols + 4), "fg.tertiary"));
    }
    if !row.tasks.is_empty() {
        body = body.child(small(
            truncate_for_width(&row.tasks, name_cols + 4),
            "accent2",
        ));
    }
    if browser {
        body = body.child(small(
            truncate_for_width(&browser_line(&row.browser), name_cols + 4),
            "fg.tertiary",
        ));
    }
    let h = a.form.density.row_height(berth_theme::Os::current());
    let mut line = view()
        .group()
        .flex_row()
        .items_start()
        .gap(px(8.0))
        .ml(px(if indent { 10.0 } else { 0.0 }))
        .px(px(8.0))
        .py(px((h - 22.0).max(2.0) / 2.0))
        .rounded(px(metrics().sidebar_radius))
        .hover(|s| s.bg(tok("hover")))
        .child(agent_badge(&row.agent, row.ring))
        .child(body);
    // 行的样子（界面重做 spec §5.1）：彩条 = 左边 3pt 这一行的颜色（选中不透明、其余 0.35）；
    // 填色 = 选中整行淡淡一层这一行的颜色；无 = 原来的选中底色。
    use berth_theme::form::RowStyle;
    match a.form.row_style {
        RowStyle::Stripe => {
            let alpha = if row.selected { 1.0 } else { 0.35 };
            line = line.relative().child(
                view()
                    .absolute()
                    .left(px(2.0))
                    .top(px(5.0))
                    .bottom(px(5.0))
                    .w(px(3.0))
                    .rounded(px(2.0))
                    .bg(super::appearance::tok_alpha(row_color, alpha)),
            );
            if row.selected {
                line = line.bg(tok("selected"));
            } else if row.beside {
                line = line.bg(tok("hover"));
            }
        }
        RowStyle::Pill => {
            let (bg, radius) = row_fill(RowStyle::Pill, row.selected, metrics().sidebar_row);
            // 不是胶囊形的风格（新剪纸）：选中的是一张圆角纸片。
            let radius = if a.form.pills {
                radius
            } else {
                metrics().sidebar_radius
            };
            line = line.rounded(px(radius));
            if let Some(bg) = bg {
                line = match a.form.depth {
                    berth_theme::form::Depth::Paper => {
                        line.bg(tok(bg)).shadow(super::dialog::paper_shadow())
                    }
                    berth_theme::form::Depth::Flat => line
                        .bg(tok(bg))
                        .shadow_xs()
                        .border(px(0.5))
                        .border_color(tok("stroke.subtle")),
                };
            } else if row.beside {
                line = line.bg(tok("hover"));
            }
        }
        RowStyle::Filled => {
            if row.selected {
                line = line.bg(super::appearance::tok_alpha(row_color, 0.15));
            } else if row.beside {
                line = line.bg(tok("hover"));
            }
        }
        RowStyle::Plain => {
            if row.selected {
                line = line.bg(tok("selected"));
                // Windows 11 的列表：选中的左边一道强调色。
                if metrics().sidebar_select == berth_theme::metrics::SelectLook::Bar {
                    line = line.border_l(px(3.0)).border_color(tok("accent"));
                }
            } else if row.beside {
                line = line.bg(tok("hover"));
            }
        }
    }
    if !row.hint.is_empty() {
        line = line.tooltip(super::icons::tip(row.hint.clone()));
    }
    let sid = id.clone();
    list = list.child(
        line.on_press(move |_: &()| sidebar_action(handle, SidebarAction::Select(sid.clone()))),
    );
    if !row.ports.is_empty() && a.form.sidebar_rows.iter().any(|r| r == "port") {
        let mut ports = view()
            .flex_row()
            .gap(px(4.0))
            .pl(px(if indent { 46.0 } else { 36.0 }));
        for (port, hint) in row.ports {
            ports = ports.child(
                view()
                    .child(chip(format!(":{port}"), "accent", "accent.soft"))
                    .tooltip(super::icons::tip(hint))
                    .on_press(move |_: &()| sidebar_action(handle, SidebarAction::OpenPort(port))),
            );
        }
        list = list.child(ports);
    }
    for card in row.cards {
        let cid = card.id;
        let mut c = view()
            .flex_col()
            .gap(px(4.0))
            .ml(px(if indent { 40.0 } else { 30.0 }))
            .mr(px(6.0))
            .my(px(3.0))
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(a.form.radii().1))
            .bg(tok("bg.raised"))
            .border_l(px(3.0))
            .border_color(tok("status.waiting"))
            .child(text(card.title).font_weight(FontWeight::SEMIBOLD))
            .child(small(card.summary, "fg.secondary"));
        let mut buttons = view().flex_row().gap(px(6.0)).flex_wrap();
        for (i, (label, choice)) in card.buttons.into_iter().enumerate() {
            buttons = buttons.child(text_button(label, i == 0, move || {
                sidebar_action(handle, SidebarAction::AnswerFeed(cid, choice.clone()))
            }));
        }
        c = c.child(buttons);
        list = list.child(c);
    }
    list
}

/// 顶栏的高度：隐藏了系统标题栏时和它一样高（系统的窗口按钮在这一条里，画布不能盖住它们）。
pub(super) fn header_height(title_bar: berth_theme::form::TitleBar, reported_top: f32) -> f32 {
    use berth_theme::form::TitleBar;
    match title_bar {
        TitleBar::System => 34.0,
        TitleBar::Unified => reported_top.max(metrics().title_area),
        TitleBar::Compact => reported_top.max(28.0),
    }
}

/// 侧栏收起时左上角胶囊占的宽度（红绿灯 + 两个按钮）。
pub(super) const PILL_WIDTH: f32 = 140.0;

/// 内容区顶栏左边留多少：侧栏收起时让出胶囊，标题不被它盖住（窗口布局改版 spec §5）。
pub(super) fn header_left_pad(sidebar_shown: bool) -> f32 {
    if sidebar_shown {
        16.0
    } else {
        PILL_WIDTH + 8.0
    }
}

/// 标题栏右边的按钮有几个（分屏左右、分屏上下、看改动、写长消息）。
const HEADER_BUTTONS: usize = 4;

/// 标题栏里还能直接放几个按钮，其余收进「…」（界面重做 Review Focus 3）：
/// 两头各留 120pt（侧栏开关、右栏图标），每个标签约 140pt（24 个字、图标、关闭），「+」与「…」30pt，
/// `extra` 是别的占地方的（红绿灯让出的、分支名、不在标题栏时 pane 的名字），按钮 26pt 一个。
pub fn fold_buttons(width: f32, tabs: usize, extra: f32) -> usize {
    let room = width - 240.0 - extra - tabs as f32 * 140.0 - 30.0;
    ((room / 26.0).floor().max(0.0) as usize).min(HEADER_BUTTONS)
}

/// 标签画在哪：(标题栏里, 独立一条, 侧栏顶部)；都不是 = 不显示。
pub fn tab_placement(form: &berth_theme::Form, tabs: usize) -> (bool, bool, bool) {
    use berth_theme::form::{TabShow, TabsPlace};
    let shown = tabs > 0 && (form.tab_bar_show == TabShow::Always || tabs >= 2);
    (
        shown && form.tabs_place == TabsPlace::Title,
        shown && form.tabs_place == TabsPlace::Bar,
        shown && form.tabs_place == TabsPlace::Sidebar,
    )
}

/// 标签栏（工作区与标签页规格 5.5）：每个标签一个，当前的高亮；右边新开。中键关掉，悬停出关闭按钮。
/// 正在拖的标签（拖放带着的值）。
struct DraggedTab(String);

/// 标签怎么摆：标题栏里一串、独立一条平分宽度、侧栏里竖排。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TabsLayout {
    Title,
    Bar,
    Column,
}

/// `full`：铺满一排（各个标签平分宽度、字居中、悬停才出关闭）；不是就是挤在标题行里的一串。
pub(super) fn tab_strip(
    handle: u32,
    tabs: &[super::TabChip],
    active: &str,
    layout: TabsLayout,
) -> AnyElement {
    use super::TabIcon;
    use berth_theme::form::{Edge, TabsShape};
    let full = layout == TabsLayout::Bar;
    let column = layout == TabsLayout::Column;
    let form = look().form.clone();
    let mut strip = match column {
        true => view().flex_col().gap(px(1.0)).px(px(6.0)).py(px(4.0)),
        false => view()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .min_w(px(0.0))
            .overflow_hidden(),
    };
    if full {
        strip = strip.flex_1().px(px(6.0));
    }
    let count = tabs.len();
    for (i, t) in tabs.iter().enumerate() {
        let current = t.id == active;
        let (select, close, menu_tab) = (t.id.clone(), t.id.clone(), t.id.clone());
        let (drag_tab, drop_onto) = (t.id.clone(), t.id.clone());
        let is_file = t.icon == TabIcon::File;
        let lead = match &t.icon {
            TabIcon::Terminal { agent, ring } => agent_badge(agent, *ring),
            TabIcon::Review => icon(Icon::Diff, 12.0, "fg.secondary"),
            TabIcon::File => icon(Icon::Open, 12.0, "fg.secondary"),
        };
        let mut chip_view = view()
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .px(px(8.0))
            .py(px(3.0))
            .rounded(px(metrics().button_radius))
            .label(match t.status.is_empty() {
                true => t.title.clone(),
                false => format!("{} · {}", t.title, t.status),
            })
            .on_press(move |_: &()| {
                sidebar_action(handle, SidebarAction::TabSelect(select.clone()))
            })
            // 拖动换顺序：拖着一个标签，落在另一个的左半边放到它前面、右半边放到后面。
            .drag_value(nsh_core::drag::DragValue::new(DraggedTab(drag_tab)))
            .on_drop(move |e: &nsh_core::drag::DragEvent| {
                if let Some(DraggedTab(tab)) = e.value.downcast_ref::<DraggedTab>() {
                    sidebar_action(
                        handle,
                        SidebarAction::TabDrop {
                            tab: tab.clone(),
                            onto: drop_onto.clone(),
                            after: e.position.x.0 > e.size.width.0 / 2.0,
                        },
                    );
                }
            })
            // 右键：挪位置（拖动也行）、改名、关闭、关闭其他、复制路径（文件标签）。
            .on_context_menu(move |_: &nsh_core::element::ContextMenuEvent| {
                use super::TabWhat as W;
                let item = |label: &str, what: W| {
                    let tab = menu_tab.clone();
                    MenuItem::new(label.to_string()).on_select(move || {
                        sidebar_action(
                            handle,
                            SidebarAction::TabMenu {
                                tab: tab.clone(),
                                what,
                            },
                        )
                    })
                };
                let mut items = vec![
                    item(tr!("左移"), W::Left),
                    item(tr!("右移"), W::Right),
                    MenuItem::separator(),
                    item(tr!("改名…"), W::Rename),
                ];
                if is_file {
                    items.push(item(tr!("复制路径"), W::CopyPath));
                }
                items.extend([
                    MenuItem::separator(),
                    item(tr!("关闭"), W::Close),
                    item(tr!("关闭其他"), W::CloseOthers),
                ]);
                show_menu(items);
            })
            .child(lead)
            .child(
                text(truncate_for_width(&t.title, if column { 28 } else { 24 })).text_color(tok(
                    match (current, form.tabs_shape) {
                        (true, TabsShape::Pill) => "fg.on_accent",
                        (true, _) => "fg.primary",
                        (false, _) => "fg.secondary",
                    },
                )),
            );
        // 选中的样子（界面重做 spec §5.1）：平贴 = 淡底 + 2pt 强调条；胶囊 = 填强调色；下划线 = 只有 2pt 线。
        let bar_edge = form.tabs_accent;
        chip_view = match (current, form.tabs_shape) {
            (true, TabsShape::Flush) => {
                let v = chip_view.bg(tok("bg.raised"));
                match (column, bar_edge) {
                    (true, _) => v.border_l(px(2.0)).border_color(tok("accent")),
                    (false, Edge::Top) => v.border_t(px(2.0)).border_color(tok("accent")),
                    (false, Edge::Bottom) => v.border_b(px(2.0)).border_color(tok("accent")),
                }
            }
            (true, TabsShape::Pill) => chip_view.rounded(px(999.0)).bg(tok("accent")),
            (true, TabsShape::Underline) => match column {
                true => chip_view.border_l(px(2.0)).border_color(tok("accent")),
                false => chip_view
                    .rounded(px(0.0))
                    .border_b(px(2.0))
                    .border_color(tok("accent")),
            },
            (false, TabsShape::Pill) => chip_view.rounded(px(999.0)).hover(|s| s.bg(tok("hover"))),
            (false, _) => chip_view.hover(|s| s.bg(tok("hover"))),
        };
        if column {
            chip_view = chip_view.w_full();
        } else if !full {
            // 标题栏里：挤不下时每个标签缩到 60pt（字截断），不把后面的挤出去。
            chip_view = chip_view.flex_shrink(1.0).min_w(px(60.0)).overflow_hidden();
        }
        if !t.status.is_empty() {
            chip_view = chip_view.child(small(t.status.clone(), "fg.tertiary"));
        }
        let close_button = icon_button(Icon::X, tr!("关闭标签"), move || {
            sidebar_action(handle, SidebarAction::TabClose(close.clone()))
        });
        chip_view = match full || column {
            // 平分宽度；关闭按钮悬停才出来（照 Safari、终端.app）。
            true => chip_view
                .group()
                .flex_1()
                .min_w(px(90.0))
                .when(!column, |v| v.justify_center())
                .child(
                    view()
                        .opacity(0.0)
                        .group_hover(|s| s.opacity(1.0))
                        .child(close_button),
                ),
            false => chip_view.child(close_button),
        };
        // 未选中的两个之间一条细线；选中的两边不画（平贴的标题栏、独立一条）。
        if !column && form.tabs_shape == TabsShape::Flush {
            let next_current = tabs.get(i + 1).is_some_and(|n| n.id == active);
            if i + 1 < count && !current && !next_current {
                strip = strip.child(chip_view).child(
                    view()
                        .w(px(1.0))
                        .h(px(14.0))
                        .flex_none()
                        .bg(tok("stroke.subtle")),
                );
                continue;
            }
        }
        strip = strip.child(chip_view);
    }
    // 「+」不在会被裁掉的那一段里：标签再多也点得到。
    let plus = icon_button(Icon::Plus, tr!("新标签"), move || {
        sidebar_action(handle, SidebarAction::TabNew)
    });
    match column {
        true => strip.child(plus).into_element(),
        false => view()
            .flex_row()
            .items_center()
            .gap(px(2.0))
            .min_w(px(0.0))
            .when(full, |v| v.flex_1())
            .when(!full, |v| v.flex_shrink(1.0))
            // 标签多了横着滚（不再裁掉后面的）；「+」在滚动区外面，总点得到。
            .child(
                scroll()
                    .horizontal()
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .child(strip.flex_none()),
            )
            .child(view().flex_none().child(plus))
            .into_element(),
    }
}

/// 内容区顶栏（界面重做 spec §5.1）：标题栏就是标签栏——侧栏开关、标签（或 pane 的名字与状态）、分支；
/// 右边分屏、看改动、写长消息（窄了收进「…」），再右边是右栏图标（`rail` 给的）。
/// `width`：这一条现在多宽（`on_layout` 写进来，决定收几个按钮）。
pub(super) fn pane_header(
    handle: u32,
    h: Option<super::PaneHeader>,
    width: Signal<f32>,
    rail: AnyElement,
    sidebar_shown: bool,
) -> AnyElement {
    let title_bar = *super::TITLE_BAR.lock().expect("title bar lock");
    let hidden = title_bar != berth_theme::form::TitleBar::System;
    let edges = nsh_core::element::desktop::title_bar();
    let height = header_height(title_bar, edges.top.0);
    let track = move |b: &nsh_core::geometry::Bounds<Points>| {
        let w = b.size.width.0;
        if (w - width.get_untracked()).abs() > 4.0 {
            width.set(w);
        }
    };
    let Some(h) = h else {
        // 还没有 pane（落地页）：隐藏了标题栏时仍留一条能拖动窗口的，但它浮在内容上面、不占高度、
        // 没有底色——落地页一直铺到顶，看不出一条空的标签栏。
        return match hidden {
            true => view()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(height))
                .flex_row()
                .items_center()
                .justify_end()
                .px(px(10.0 + edges.right.0))
                .window_drag(true)
                .child(main_menu_button())
                .into_element(),
            // GNOME（系统标题栏）：没有 pane 时也留着「☰」。
            false if cfg!(target_os = "linux") => view()
                .flex_none()
                .flex_row()
                .justify_end()
                .px(px(10.0))
                .py(px(4.0))
                .child(main_menu_button())
                .into_element(),
            false => view().into_element(),
        };
    };
    let rv = h.pane.clone();
    let form = look().form.clone();
    let mut bar = view()
        .h(px(height))
        .flex_none()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(10.0))
        // 顶栏和终端同一个底色：右边是一整块，只和左边的侧栏区分。
        .bg(|| AdaptiveColor::from(super::appearance::term_bg()))
        .on_layout(track);
    bar = match form.separators {
        berth_theme::form::Separators::None => bar,
        berth_theme::form::Separators::Rule => {
            bar.border_b(px(2.0)).border_color(tok("fg.primary"))
        }
        berth_theme::form::Separators::Hairline => {
            bar.border_b(px(1.0)).border_color(tok("stroke.subtle"))
        }
    };
    // 标签放哪、显不显示：照风格（标题栏里 / 独立一条 / 侧栏 / 不显示；总是 / 两个以上）。
    let (in_title, below, _in_sidebar) = tab_placement(&form, h.tabs.len());
    let tab_row = below.then(|| {
        view()
            .h(px(metrics().button_height + 8.0))
            .flex_none()
            .flex_row()
            .items_center()
            .border_b(px(1.0))
            .border_color(tok("stroke.subtle"))
            .child(tab_strip(handle, &h.tabs, &h.active_tab, TabsLayout::Bar))
            .into_element()
    });
    if !in_title {
        // 照 Rex 的顶栏：小图标不垫底色块，标题普通字重。
        bar = bar
            .child(header_mark(&h.agent))
            .child(text(truncate_for_width(&h.label, 40)).text_color(tok("fg.primary")));
        if approval_text(&h.agent, h.permission).is_none() && !h.status.is_empty() {
            let tone = ring_look(h.ring).map_or("fg.secondary", |(_, t)| t);
            bar = bar.child(chip(h.status.clone(), tone, "bg.raised"));
        }
    } else {
        bar = bar.child(tab_strip(handle, &h.tabs, &h.active_tab, TabsLayout::Title));
    }
    // agent 请求权限：批准条（标签在标题栏里时也显示）。
    if let Some(agent) = approval_text(&h.agent, h.permission) {
        bar = bar.child(approval_bar(handle, &h.pane, &agent));
    }
    if !h.branch.is_empty() {
        bar = bar
            .child(icon(Icon::Branch, 12.0, "fg.tertiary"))
            .child(small(truncate_for_width(&h.branch, 30), "fg.tertiary"));
    }
    // 隐藏了系统标题栏：顶栏能拖动窗口，两边让出系统的窗口按钮（侧栏在右时 macOS 的红绿灯在这一条的左边）。
    bar = bar.pl(px(header_left_pad(sidebar_shown) + edges.left.0));
    if hidden {
        bar = bar.window_drag(true).pr(px(10.0 + edges.right.0));
    }
    // 右边的按钮：放得下几个放几个，其余进「…」。分支名、红绿灯、不在标题栏时的 pane 名字也占地方（一个字约 7pt）。
    let tabs_here = if in_title { h.tabs.len() } else { 0 };
    let mut extra = edges.left.0 + edges.right.0 + header_left_pad(sidebar_shown);
    if !h.branch.is_empty() {
        extra += 20.0 + 7.0 * h.branch.chars().count().min(30) as f32;
    }
    if !in_title {
        extra += 30.0 + 7.0 * h.label.chars().count().min(40) as f32;
    }
    let keep = fold_buttons(width.get(), tabs_here, extra);
    let buttons: Vec<(Icon, &'static str, SidebarAction)> = vec![
        (Icon::SplitRight, tr!("向右分屏"), SidebarAction::SplitRight),
        (Icon::SplitDown, tr!("向下分屏"), SidebarAction::SplitDown),
        (Icon::Diff, tr!("看改动"), SidebarAction::Review(rv)),
    ];
    let bar = bar.child(view().flex_1());
    // 右边的图标平时淡一些，鼠标进这一条才清楚（窗口布局改版 spec §5）。
    let mut right = view()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .opacity(0.35)
        .group_hover(|s| s.opacity(1.0))
        .transition_opacity()
        .duration(super::lights::fade_ms());
    let mut folded = Vec::new();
    for (i, (ic, label, action)) in buttons.into_iter().enumerate() {
        if i < keep && ic == Icon::Diff {
            right = right.child(review_button(handle, &h.pane, &h.changes));
        } else if i < keep {
            right = right.child(icon_button(ic, label, move || {
                sidebar_action(handle, action.clone())
            }));
        } else {
            folded.push((label, action));
        }
    }
    if !folded.is_empty() {
        right = right.child(icon_button(Icon::More, tr!("更多"), move || {
            show_menu(
                folded
                    .iter()
                    .map(|(label, action)| {
                        let action = action.clone();
                        MenuItem::new(label.to_string())
                            .on_select(move || sidebar_action(handle, action.clone()))
                    })
                    .collect(),
            )
        }));
    }
    let bar = bar
        .group()
        .child(right.child(rail))
        .child(main_menu_button());
    match tab_row {
        Some(row) => view()
            .flex_col()
            .flex_none()
            .child(bar)
            .child(row)
            .into_element(),
        None => bar.into_element(),
    }
}

/// GNOME：没有菜单栏，应用的菜单收在右上角的「☰」里（原生风格 spec §5）。别的平台什么也不画。
fn main_menu_button() -> AnyElement {
    if !cfg!(target_os = "linux") {
        return view().into_element();
    }
    icon_button(Icon::Menu, tr!("主菜单"), || {
        show_menu(super::menus::main_menu_items())
    })
}

/// 「看改动」的快捷键写法。
fn review_key() -> &'static str {
    if cfg!(target_os = "macos") {
        "⇧⌘G"
    } else {
        "Ctrl+Shift+G"
    }
}

/// 「看改动」的鼠标提示：有改动时写几个文件、共加减几行。
fn review_tip(files: &[super::ChangedFile], key: &str) -> String {
    if files.is_empty() {
        return format!("{}  {key}", tr!("看改动"));
    }
    let ins: u32 = files.iter().map(|f| f.insertions).sum();
    let del: u32 = files.iter().map(|f| f.deletions).sum();
    format!(
        "{} · {}  +{ins} −{del}  {key}",
        tr!("看改动"),
        tr!("{n} 个文件", n = files.len())
    )
}

/// 文件菜单的一行：路径，后面加减几行。
fn change_line(f: &super::ChangedFile) -> String {
    format!("{}    +{} −{}", f.path, f.insertions, f.deletions)
}

/// 顶栏「看改动」：图标点了打开审查；有没提交的改动时旁边一个数字胶囊，点了弹出改了哪些文件，
/// 选一个直接打开审查并跳到它（原生菜单：盖得住终端画布）。
fn review_button(handle: u32, pane: &str, files: &[super::ChangedFile]) -> AnyElement {
    let tip = review_tip(files, review_key());
    let open = {
        let pane = pane.to_string();
        move || sidebar_action(handle, SidebarAction::Review(pane.clone()))
    };
    let mut wrap = view()
        .flex_row()
        .items_center()
        .gap(px(1.0))
        .child(icon_button(Icon::Diff, &tip, open));
    if !files.is_empty() {
        let list: Vec<(String, String)> = files
            .iter()
            .map(|f| (change_line(f), f.path.clone()))
            .collect();
        let pane = pane.to_string();
        let count = files.len().to_string();
        wrap =
            wrap.child(
                view()
                    .h(px(16.0))
                    .min_w(px(16.0))
                    .px(px(5.0))
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.0))
                    .bg(super::appearance::tok_alpha("accent", 0.14))
                    .hover(|s| s.bg(super::appearance::tok_alpha("accent", 0.24)))
                    .transition_all()
                    .duration(super::lights::fade_ms())
                    .focusable(true)
                    .label(tr!("改了哪些文件").to_string())
                    .tooltip(super::icons::tip(tr!("改了哪些文件").to_string()))
                    .child(text(count).text_size(px(10.0)).text_color(tok("accent")))
                    .on_press(move |_: &()| {
                        let mut items: Vec<MenuItem> = list
                            .iter()
                            .take(30)
                            .map(|(label, path)| {
                                let (pane, path) = (pane.clone(), path.clone());
                                MenuItem::new(label.clone()).on_select(move || {
                                    sidebar_action(
                                        handle,
                                        SidebarAction::ReviewFile {
                                            pane: pane.clone(),
                                            path: path.clone(),
                                        },
                                    )
                                })
                            })
                            .collect();
                        items.push(MenuItem::separator());
                        let pane = pane.clone();
                        items.push(MenuItem::new(tr!("全部改动").to_string()).on_select(
                            move || sidebar_action(handle, SidebarAction::Review(pane.clone())),
                        ));
                        show_menu(items);
                    }),
            );
    }
    wrap.into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 胶囊行：开了胶囊的风格全圆角，没开的用风格自己的圆角。
    #[test]
    fn pill_rows_follow_the_style() {
        use berth_theme::form::RowStyle;
        assert_eq!(
            row_fill_with(RowStyle::Pill, true, 26.0, true, 6.0),
            (Some("bg.panel"), 13.0)
        );
        assert_eq!(
            row_fill_with(RowStyle::Pill, false, 26.0, false, 6.0),
            (None, 6.0)
        );
    }

    /// 「看改动」：鼠标提示写几个文件、加减几行、快捷键；菜单每行写路径和加减行数。
    #[test]
    fn review_button_texts() {
        let f = |p: &str, i, d| super::super::ChangedFile {
            path: p.into(),
            insertions: i,
            deletions: d,
        };
        let files = vec![f("src/a.rs", 40, 5), f("b.md", 2, 2)];
        let tip = review_tip(&files, "⇧⌘G");
        assert!(
            tip.contains('2') && tip.contains("+42") && tip.contains("−7") && tip.contains("⇧⌘G"),
            "{tip}"
        );
        assert_eq!(review_tip(&[], "⇧⌘G"), format!("{}  ⇧⌘G", tr!("看改动")));
        assert_eq!(change_line(&files[0]), "src/a.rs    +40 −5");
    }

    #[test]
    fn only_waiting_agents_get_approval() {
        // 只在请求权限时（不是问问题、要登录）。
        assert_eq!(approval_text("claude", true).as_deref(), Some("claude"));
        assert_eq!(approval_text("claude", false), None);
        assert_eq!(approval_text("", true), None);
    }

    #[test]
    fn pill_row_is_selected_capsule() {
        let (bg, radius) = row_fill(berth_theme::form::RowStyle::Pill, true, 26.0);
        assert_eq!((bg, radius), (Some("bg.panel"), 13.0));
        assert_eq!(
            row_fill(berth_theme::form::RowStyle::Pill, false, 26.0).0,
            None
        );
    }

    #[test]
    fn search_shows_on_hover_focus_or_query() {
        assert!(!search_shown(false, false, ""));
        assert!(!search_shown(false, false, "  "));
        assert!(search_shown(true, false, ""));
        assert!(search_shown(false, true, ""));
        assert!(search_shown(false, false, "api"));
    }

    #[test]
    fn title_row_rests_above_the_top() {
        assert_eq!(title_shift(40.0), 40.0 - REST_TOP);
        assert_eq!(title_shift(4.0), 0.0);
    }

    fn pane(id: &str, label: &str, indent: bool) -> SidebarEntry {
        SidebarEntry::Pane {
            row: super::super::SidebarRow {
                id: id.into(),
                label: label.into(),
                status: String::new(),
                ring: Ring::Plain,
                msg: String::new(),
                hint: String::new(),
                unread: false,
                selected: false,
                beside: false,
                can_rest: false,
                cards: Vec::new(),
                ports: Vec::new(),
                tasks: String::new(),
                browser: String::new(),
                agent: String::new(),
                color: 0,
                shortcut: String::new(),
            },
            indent,
        }
    }

    #[test]
    fn header_left_pad_makes_room_for_the_pill() {
        assert_eq!(header_left_pad(true), 16.0);
        assert_eq!(header_left_pad(false), PILL_WIDTH + 8.0);
    }

    #[test]
    fn filter_rows_keeps_groups_with_matches() {
        let repo = |n: &str| SidebarEntry::Repo {
            root: format!("/r/{n}"),
            name: n.into(),
            warnings: Vec::new(),
        };
        let all = vec![
            repo("berth"),
            pane("p1", "~/berth · zsh", true),
            repo("atlas"),
            pane("p2", "claude · 改 UI", true),
            SidebarEntry::Others,
            pane("p3", "vim notes", true),
        ];
        assert_eq!(filter_rows(&all, ""), all);
        assert_eq!(filter_rows(&all, "  "), all);
        let ids = |v: Vec<SidebarEntry>| -> Vec<String> {
            v.into_iter()
                .map(|e| match e {
                    SidebarEntry::Pane { row, .. } => row.id,
                    SidebarEntry::Repo { name, .. } => name,
                    SidebarEntry::Others => "others".into(),
                    _ => "?".into(),
                })
                .collect()
        };
        assert_eq!(ids(filter_rows(&all, "CLAUDE")), ["atlas", "p2"]);
        assert_eq!(ids(filter_rows(&all, "vim")), ["others", "p3"]);
        assert!(filter_rows(&all, "nothing").is_empty());
    }

    /// 窄窗口：标题栏里的按钮按宽度收进「…」（界面重做 Review Focus 3）。
    #[test]
    fn title_bar_overflow_folds_buttons() {
        assert_eq!(fold_buttons(1200.0, 3, 0.0), 4);
        assert!(fold_buttons(640.0, 3, 0.0) < 4);
        assert_eq!(fold_buttons(400.0, 8, 0.0), 0);
        // 一个标签实际能有 24 个字加图标、关闭（约 140pt）；700pt 放三个标签就没地方放全部按钮了。
        assert!(fold_buttons(700.0, 3, 0.0) < 4);
        // 分支名、红绿灯也占地方。
        assert!(fold_buttons(1000.0, 3, 240.0) < fold_buttons(1000.0, 3, 0.0));
    }

    /// 标签放哪：标题栏里只占一行；独立一条才多一行；侧栏里的不在顶栏画。
    #[test]
    fn tabs_place_decides_where_tabs_draw() {
        use berth_theme::form::{TabShow, TabsPlace};
        let mut f = berth_theme::form::glass();
        assert_eq!(tab_placement(&f, 2), (true, false, false));
        // 内置风格的新布局：侧栏就是标签栏，一个标签不画；文件、改动标签多了在侧栏顶部竖排。
        f.tabs_place = TabsPlace::Sidebar;
        f.tab_bar_show = TabShow::Multiple;
        assert_eq!(tab_placement(&f, 1), (false, false, false));
        assert_eq!(tab_placement(&f, 2), (false, false, true));
        f.tab_bar_show = TabShow::Always;
        f.tabs_place = TabsPlace::Bar;
        assert_eq!(tab_placement(&f, 2), (false, true, false));
        f.tabs_place = TabsPlace::Sidebar;
        assert_eq!(tab_placement(&f, 2), (false, false, true));
        f.tabs_place = TabsPlace::Hidden;
        assert_eq!(tab_placement(&f, 2), (false, false, false));
        f.tabs_place = TabsPlace::Title;
        f.tab_bar_show = TabShow::Multiple;
        assert_eq!(tab_placement(&f, 1), (false, false, false));
    }

    #[test]
    fn header_is_as_tall_as_the_hidden_title_bar() {
        use berth_theme::form::TitleBar;
        assert_eq!(header_height(TitleBar::System, 0.0), 34.0);
        assert_eq!(
            header_height(TitleBar::Unified, 38.0),
            metrics().title_area.max(38.0)
        );
        assert_eq!(header_height(TitleBar::Compact, 28.0), 28.0);
        // 平台没报高度：不比平台的标题区矮。
        assert_eq!(header_height(TitleBar::Unified, 0.0), metrics().title_area);
    }

    #[test]
    fn ring_maps_to_icon_and_token() {
        use super::super::Ring;
        use super::super::icons::Icon;
        assert_eq!(ring_look(Ring::Plain), None);
        assert_eq!(
            ring_look(Ring::Attention),
            Some((Icon::Circle, "status.waiting"))
        );
        assert_eq!(
            ring_look(Ring::Working),
            Some((Icon::Spinner, "status.working"))
        );
        assert_eq!(ring_look(Ring::Done), Some((Icon::Check, "status.done")));
        assert_eq!(ring_look(Ring::Error), Some((Icon::X, "status.error")));
        assert_eq!(ring_look(Ring::Idle), Some((Icon::Circle, "status.idle")));
    }

    #[test]
    fn truncates_by_display_width() {
        assert_eq!(truncate_for_width("很长的中文名字abc", 8), "很长的…");
        assert_eq!(truncate_for_width("short", 8), "short");
        assert_eq!(truncate_for_width("abc", 0), "");
        assert_eq!(truncate_for_width("abcdefghij", 8), "abcdefg…");
    }

    #[test]
    fn detail_follows_sidebar_rows() {
        let row = SidebarRow {
            id: "p".into(),
            label: "x".into(),
            status: String::new(),
            ring: super::super::Ring::Idle,
            msg: "改好了".into(),
            hint: "/repo/app".into(),
            unread: false,
            selected: false,
            beside: false,
            can_rest: false,
            cards: vec![],
            ports: vec![(3000, String::new()), (5173, String::new())],
            tasks: String::new(),
            browser: String::new(),
            agent: String::new(),
            color: 0,
            shortcut: String::new(),
        };
        let rows = |r: &[&str]| r.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // 端口不在这几行：另画成能点的胶囊。
        assert!(row_detail_lines(&row, &rows(&["port"]), 4).is_empty());
        assert_eq!(
            row_detail_lines(&row, &rows(&["latest", "port"]), 4),
            ["改好了"]
        );
        assert_eq!(row_detail_lines(&row, &rows(&["dir"]), 4), ["app"]);
        assert!(row_detail_lines(&row, &[], 4).is_empty());
        // 照顺序、最多几行（界面重做 spec §5.1）。
        let working = SidebarRow {
            ring: super::super::Ring::Working,
            ..row
        };
        let lines = row_detail_lines(&working, &rows(&["agent", "branch", "dir"]), 2);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("运行"), "{lines:?}");
        assert_eq!(lines[1], "app");
        assert_eq!(
            row_detail_lines(&working, &rows(&["agent", "dir"]), 1).len(),
            1
        );
    }

    #[test]
    fn row_color_is_stable() {
        assert_eq!(row_color_index("berth"), row_color_index("berth"));
        let colors: std::collections::HashSet<u8> = ["a", "b", "c", "d", "e", "f"]
            .iter()
            .map(|n| row_color_index(n))
            .collect();
        assert!(colors.len() >= 3, "{colors:?}");
        assert!(colors.iter().all(|c| *c < 6));
    }

    /// 希伯来、阿拉伯、天城文、泰文的附加符号跟着前一个字，不占格、不被截开。
    #[test]
    fn truncate_keeps_combining_marks() {
        // שָׁלוֹם：每个字母带点，按 4 个字宽算。
        let hebrew = "\u{5e9}\u{5c1}\u{5b8}\u{5dc}\u{5d5}\u{5b9}\u{5dd}";
        assert_eq!(truncate_for_width(hebrew, 4), hebrew);
        // นี่：泰文的元音、声调记号不占格。
        let thai = "\u{e19}\u{e35}\u{e48}";
        assert_eq!(truncate_for_width(thai, 1), thai);
        // नमस्ते：天城文的元音记号、virama。
        let devanagari = "\u{928}\u{92e}\u{938}\u{94d}\u{924}\u{947}";
        assert_eq!(truncate_for_width(devanagari, 4), devanagari);
        // 截的时候不把记号和字分开。
        let cut = truncate_for_width(hebrew, 3);
        assert!(!cut.trim_end_matches('…').ends_with('\u{5e9}'), "{cut:?}");
    }

    #[test]
    fn truncate_keeps_zwj_sequences() {
        let family = "👨\u{200d}👩\u{200d}👧";
        let s = format!("{family}{family}{family}");
        let t = truncate_for_width(&s, 5);
        // 只留整个的一家人，后面是省略号。
        assert!(t.ends_with('…'), "{t:?}");
        let kept = t.trim_end_matches('…');
        assert!(
            kept.is_empty() || kept.split(family).all(|x| x.is_empty()),
            "{t:?}"
        );
        // 组合附加符号跟着它的字母。
        let accents = "e\u{301}e\u{301}e\u{301}e\u{301}";
        let t = truncate_for_width(accents, 3);
        assert_eq!(t, "e\u{301}e\u{301}…");
    }

    #[test]
    fn browser_line_shows_the_address() {
        assert_eq!(
            browser_line("https://example.com/a/b?x=1"),
            "example.com/a/b?x=1"
        );
        assert_eq!(browser_line("http://localhost:3000/"), "localhost:3000");
        assert_eq!(browser_line(""), "");
        // 地址里的用户名、令牌不显示（共享屏幕时会被看到）。
        assert_eq!(browser_line("https://bob:tok3n@host.dev/x"), "host.dev/x");
        assert_eq!(browser_line("https://host.dev/a@b"), "host.dev/a@b");
    }

    #[test]
    fn emoji_presentation_and_flags_count_two() {
        // ❤️（带 FE0F）、国旗（两个区域指示符）各占两格，国旗不拆开。
        let heart = "\u{2764}\u{fe0f}";
        assert_eq!(
            truncate_for_width(&format!("{heart}{heart}"), 4),
            format!("{heart}{heart}")
        );
        assert_eq!(
            truncate_for_width(&format!("{heart}{heart}{heart}"), 4),
            format!("{heart}…")
        );
        let flag = "\u{1f1e8}\u{1f1f3}";
        let t = truncate_for_width(&format!("{flag}{flag}{flag}"), 5);
        assert_eq!(t, format!("{flag}{flag}…"));
    }
}
