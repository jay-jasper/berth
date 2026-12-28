//! 右栏（界面重做 spec §5.6）：标题栏右边的图标切换四个面板（改动、文件、端口、会话），再点一次收起。
//! 数据由 app 算好（`berth-app/src/rail.rs`），这里只画。

use berth_i18n::tr;
use berth_theme::form::RailPanel;
use nsh_core::prelude::*;

use super::appearance::{fs_small, look, tok};
use super::icons::{Icon, icon, icon_button};
use super::{SidebarAction, sidebar_action};

/// 一个改动的文件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangeRow {
    pub path: String,
    pub added: u32,
    pub removed: u32,
}

/// 目录里的一项（只列一层；点目录进去）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub dir: bool,
}

/// 一个面板的内容。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RailRows {
    /// `note`：空的时候的说明（不是 git 仓库、没有改动……）。
    Changes {
        rows: Vec<ChangeRow>,
        note: Option<String>,
    },
    /// `dir`：现在列的目录（绝对路径）；`truncated`：只列了前一部分。
    Files {
        dir: String,
        entries: Vec<FileEntry>,
        truncated: bool,
        note: Option<String>,
        /// 列不列 .gitignore 忽略的。
        show_ignored: bool,
    },
    /// (端口, 说明)。
    Ports(Vec<(u16, String)>),
    /// (pane, 名字, 状态的字, 在等你)。
    Sessions(Vec<(String, String, String, bool)>),
    Loading,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RailData {
    pub panel: RailPanel,
    pub rows: RailRows,
}

fn panel_icon(p: RailPanel) -> Icon {
    match p {
        RailPanel::Changes => Icon::GitCompare,
        RailPanel::Files => Icon::Folder,
        RailPanel::Ports => Icon::Server,
        RailPanel::Sessions => Icon::Inbox,
    }
}

fn panel_title(p: RailPanel) -> &'static str {
    match p {
        RailPanel::Changes => tr!("改动"),
        RailPanel::Files => tr!("文件"),
        RailPanel::Ports => tr!("端口"),
        RailPanel::Sessions => tr!("会话"),
    }
}

/// 标题栏右边的图标（`rail.icons = title` 时）：开着的那个下面一道强调色。
pub(super) fn rail_icons(handle: u32, open: Option<RailPanel>) -> AnyElement {
    let form = look().form.clone();
    if !form.rail_enabled || form.rail_icons != berth_theme::form::RailIcons::Title {
        return view().into_element();
    }
    let mut row = view().flex_row().items_center().gap(px(2.0));
    for p in form.rail_panels.iter().copied() {
        let mut b = view()
            .border_b(px(2.0))
            .border_color(super::appearance::tok_alpha("accent", 0.0))
            .child(icon_button(panel_icon(p), panel_title(p), move || {
                sidebar_action(handle, SidebarAction::RailToggle(p))
            }));
        if open == Some(p) {
            b = b.border_color(tok("accent"));
        }
        row = row.child(b);
    }
    row.into_element()
}

fn note(s: String) -> AnyElement {
    view()
        .px(px(12.0))
        .py(px(10.0))
        .child(
            text(s)
                .text_size(px(fs_small()))
                .text_color(tok("fg.tertiary")),
        )
        .into_element()
}

fn row(label: AnyElement, right: Option<AnyElement>, on: impl Fn() + 'static) -> AnyElement {
    let mut r = view()
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(look().form.radii().0.max(3.0)))
        .hover(|s| s.bg(tok("hover")))
        .child(view().flex_1().min_w(px(0.0)).child(label));
    if let Some(right) = right {
        r = r.child(right);
    }
    r.on_press(move |_: &()| on()).into_element()
}

/// 右栏本身（开着时）。`edge`：图标放在右栏自己的竖条上（`rail.icons = edge`）。
pub(super) fn rail_panel(handle: u32, data: &RailData) -> AnyElement {
    let form = look().form.clone();
    let mut col = view()
        .w_full()
        .flex_col()
        .h_full()
        .bg(tok("bg.sidebar"))
        .text_size(px(form.ui_font_size));
    // 顶上：面板名 + 刷新 + 关闭。
    let panel = data.panel;
    col = col.child(
        view()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .px(px(10.0))
            .py(px(6.0))
            .child(icon(panel_icon(panel), 13.0, "fg.secondary"))
            .child(
                view()
                    .flex_1()
                    .child(text(panel_title(panel)).font_weight(FontWeight::SEMIBOLD)),
            )
            .child(icon_button(Icon::Retry, tr!("刷新"), move || {
                sidebar_action(handle, SidebarAction::RailRefresh)
            }))
            .child(icon_button(Icon::X, tr!("收起右栏"), move || {
                sidebar_action(handle, SidebarAction::RailToggle(panel))
            })),
    );
    if form.rail_icons == berth_theme::form::RailIcons::Edge {
        let mut strip = view().flex_row().gap(px(2.0)).px(px(8.0)).pb(px(4.0));
        for p in form.rail_panels.iter().copied() {
            strip = strip.child(icon_button(panel_icon(p), panel_title(p), move || {
                sidebar_action(handle, SidebarAction::RailToggle(p))
            }));
        }
        col = col.child(strip);
    }
    let mut list = scroll().flex_1().flex_col().gap(px(1.0)).px(px(4.0));
    match &data.rows {
        RailRows::Loading => list = list.child(note(tr!("读取中…").to_string())),
        RailRows::Changes { rows, note: n } => {
            if let Some(n) = n {
                list = list.child(note(n.clone()));
            }
            for r in rows {
                let path = r.path.clone();
                let stat = view()
                    .flex_row()
                    .gap(px(4.0))
                    .child(
                        text(format!("+{}", r.added))
                            .text_size(px(fs_small()))
                            .text_color(tok("status.done")),
                    )
                    .child(
                        text(format!("−{}", r.removed))
                            .text_size(px(fs_small()))
                            .text_color(tok("status.error")),
                    )
                    .into_element();
                list = list.child(row(
                    text(super::sidebar_view::truncate_for_width(&r.path, 34)).into_element(),
                    Some(stat),
                    move || sidebar_action(handle, SidebarAction::RailOpenReview(path.clone())),
                ));
            }
        }
        RailRows::Files {
            dir,
            entries,
            truncated,
            note: n,
            show_ignored,
        } => {
            list = list.child(
                view().px(px(10.0)).py(px(2.0)).child(
                    text(super::sidebar_view::truncate_for_width(dir, 36))
                        .text_size(px(fs_small()))
                        .text_color(tok("fg.tertiary")),
                ),
            );
            if let Some(n) = n {
                list = list.child(note(n.clone()));
            }
            list = list.child(row(
                text(match show_ignored {
                    true => tr!("隐藏 .gitignore 忽略的"),
                    false => tr!("显示 .gitignore 忽略的"),
                })
                .text_size(px(fs_small()))
                .text_color(tok("fg.tertiary"))
                .into_element(),
                None,
                move || sidebar_action(handle, SidebarAction::RailToggleIgnored),
            ));
            // 上一层。
            let parent = std::path::Path::new(dir)
                .parent()
                .map(|p| p.display().to_string());
            if let Some(up) = parent {
                list = list.child(row(text("..").into_element(), None, move || {
                    sidebar_action(handle, SidebarAction::RailOpenFile(up.clone()))
                }));
            }
            for e in entries {
                let path = std::path::Path::new(dir)
                    .join(&e.name)
                    .display()
                    .to_string();
                let label = view()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(icon(
                        if e.dir { Icon::Folder } else { Icon::Open },
                        12.0,
                        "fg.secondary",
                    ))
                    .child(text(super::sidebar_view::truncate_for_width(&e.name, 32)))
                    .into_element();
                list = list.child(row(label, None, move || {
                    sidebar_action(handle, SidebarAction::RailOpenFile(path.clone()))
                }));
            }
            if *truncated {
                list = list.child(note(tr!("只列了前 500 项").to_string()));
            }
        }
        RailRows::Ports(ports) => {
            if ports.is_empty() {
                list = list.child(note(tr!("这个窗口的 pane 没有在听的端口").to_string()));
            }
            for (port, hint) in ports {
                let p = *port;
                list = list.child(row(
                    text(format!(":{port}")).into_element(),
                    Some(
                        text(super::sidebar_view::truncate_for_width(hint, 24))
                            .text_size(px(fs_small()))
                            .text_color(tok("fg.tertiary"))
                            .into_element(),
                    ),
                    move || sidebar_action(handle, SidebarAction::OpenPort(p)),
                ));
            }
        }
        RailRows::Sessions(rows) => {
            if rows.is_empty() {
                list = list.child(note(tr!("这个窗口没有 agent 会话").to_string()));
            }
            for (pane, label, status, waiting) in rows {
                let id = pane.clone();
                list = list.child(row(
                    text(super::sidebar_view::truncate_for_width(label, 28)).into_element(),
                    Some(
                        text(status.clone())
                            .text_size(px(fs_small()))
                            .text_color(tok(if *waiting {
                                "status.waiting"
                            } else {
                                "fg.tertiary"
                            }))
                            .into_element(),
                    ),
                    move || sidebar_action(handle, SidebarAction::Select(id.clone())),
                ));
            }
        }
    }
    col.child(list).into_element()
}
