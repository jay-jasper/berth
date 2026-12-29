//! 全能命令面板（命令面板 spec）：一个搜索框搜操作、pane、工作区、风格、主题、快捷命令。

use berth_i18n::tr;
use nsh_core::prelude::*;

use super::appearance::{look, motion_on, tok, tok_alpha};
use super::icons::{Icon, icon};
use super::{SidebarAction, sidebar_action};

/// 条目属于哪一组（也是显示的顺序）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteGroup {
    Recent,
    Action,
    Jump,
    Look,
    Command,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaletteItem {
    pub id: String,
    pub group: PaletteGroup,
    pub title: String,
    pub subtitle: String,
    /// 键帽（给人看的写法，空 = 没有）。
    pub key: String,
    pub icon: Icon,
}

/// 「最近」最多几条；空查询时其余每组最多几条。
const RECENT_MAX: usize = 8;
const GROUP_MAX: usize = 6;

/// 模糊匹配：`query` 的字按顺序都在 `text` 里（不分大小写）。返回分数和命中的位置（按字算）。
/// 开头、词首、连着命中加分，跳过的字减分。
pub(super) fn fuzzy(query: &str, text: &str) -> Option<(i32, Vec<usize>)> {
    let q: Vec<char> = query.trim().chars().flat_map(char::to_lowercase).collect();
    if q.is_empty() {
        return Some((0, Vec::new()));
    }
    let t: Vec<char> = text.chars().collect();
    let sep = |c: char| matches!(c, ' ' | '-' | '_' | '/' | '·' | '：' | ':' | '.');
    let (mut score, mut hits, mut at) = (0, Vec::new(), 0usize);
    for qc in q {
        let i = (at..t.len()).find(|&i| t[i].to_lowercase().eq(std::iter::once(qc)))?;
        score += 1 - (i - at) as i32;
        if i == 0 {
            score += 8;
        } else if sep(t[i - 1]) {
            score += 6;
        }
        if hits.last().is_some_and(|&l: &usize| l + 1 == i) {
            score += 5;
        }
        hits.push(i);
        at = i + 1;
    }
    Some((score, hits))
}

/// 排好的一行：条目、命中的字、显示在哪一组（「最近」里的条目组是 Recent）。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    pub item: PaletteItem,
    pub hits: Vec<usize>,
    pub group: PaletteGroup,
}

const ORDER: [PaletteGroup; 4] = [
    PaletteGroup::Action,
    PaletteGroup::Jump,
    PaletteGroup::Look,
    PaletteGroup::Command,
];

/// 按查询排出要显示的行：空查询先「最近」再各组（每组有上限、不重复）；有查询时每组按分数排。
pub(super) fn arrange(items: &[PaletteItem], recent: &[String], query: &str) -> Vec<Row> {
    let rank = |id: &str| recent.iter().position(|r| r == id).unwrap_or(usize::MAX);
    let mut out = Vec::new();
    if query.trim().is_empty() {
        let mut seen = std::collections::HashSet::new();
        for id in recent {
            if out.len() == RECENT_MAX {
                break;
            }
            if let Some(i) = items.iter().find(|i| &i.id == id)
                && seen.insert(i.id.clone())
            {
                out.push(Row {
                    item: i.clone(),
                    hits: Vec::new(),
                    group: PaletteGroup::Recent,
                });
            }
        }
        for g in ORDER {
            let rows = items
                .iter()
                .filter(|i| i.group == g && !seen.contains(&i.id))
                .take(GROUP_MAX)
                .map(|i| Row {
                    item: i.clone(),
                    hits: Vec::new(),
                    group: g,
                });
            out.extend(rows);
        }
        return out;
    }
    for g in ORDER {
        let mut rows: Vec<(i32, usize, usize, Row)> = items
            .iter()
            .enumerate()
            .filter(|(_, i)| i.group == g)
            .filter_map(|(n, i)| {
                let (score, hits) = match fuzzy(query, &i.title) {
                    Some(m) => m,
                    None => (fuzzy(query, &i.subtitle)?.0 - 3, Vec::new()),
                };
                let row = Row {
                    item: i.clone(),
                    hits,
                    group: g,
                };
                Some((score, rank(&i.id), n, row))
            })
            .collect();
        rows.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        out.extend(rows.into_iter().map(|r| r.3));
    }
    out
}

/// ⌘1–9：屏幕上从上往下第 `digit` 行（从 1 数）。
pub(super) fn visible_index(rows: &[Row], digit: usize) -> Option<usize> {
    (digit >= 1 && digit <= rows.len()).then(|| digit - 1)
}

/// 应用层给的一次面板：条目、最近用过的 id、快捷命令是不是还在取。
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteData {
    /// 哪一次打开的（同一次里条目补进来时，查询和选中项不丢）。
    pub session: u64,
    pub items: Vec<PaletteItem>,
    pub recent: Vec<String>,
    pub loading: bool,
    /// 取快捷命令出了错、或者有警告：写在列表下面（None = 没有）。
    pub note: Option<String>,
}

/// 现在该用的数据：同一次打开的新数据；换了一次、或者已经收起（退场中），用画出来时那份。
pub(super) fn live(snap: &PaletteData, now: Option<&PaletteData>) -> PaletteData {
    match now {
        Some(d) if d.session == snap.session => d.clone(),
        _ => snap.clone(),
    }
}

/// 这一次面板里打的字和选中的条目：(session, 查询, 选中的 id)。
type Typed = (u64, String, Option<String>);

thread_local! {
    /// 每个窗口的 `Typed`。
    static QUERY: std::cell::RefCell<std::collections::BTreeMap<u32, Typed>> =
        const { std::cell::RefCell::new(std::collections::BTreeMap::new()) };
}

const ROW_H: f32 = 28.0;
const HEAD_H: f32 = 22.0;

fn group_name(g: PaletteGroup) -> &'static str {
    match g {
        PaletteGroup::Recent => tr!("最近"),
        PaletteGroup::Action => tr!("操作"),
        PaletteGroup::Jump => tr!("跳转"),
        PaletteGroup::Look => tr!("外观"),
        PaletteGroup::Command => tr!("快捷命令"),
    }
}

/// 每一行（含组名）在列表里的 y：(行的下标, y)。组名占 `HEAD_H`。
fn row_tops(rows: &[Row]) -> Vec<f32> {
    let (mut y, mut last, mut out) = (0.0, None, Vec::new());
    for r in rows {
        if last != Some(r.group) {
            y += HEAD_H;
            last = Some(r.group);
        }
        out.push(y);
        y += ROW_H;
    }
    out
}

/// 标题按命中的字分段：命中的用强调色、半粗。
fn title_runs(title: &str, hits: &[usize]) -> AnyElement {
    let mut line = view().flex_row().min_w(px(0.0)).overflow_hidden();
    let mut run = String::new();
    let mut hit = false;
    let flush = |line: nsh_core::element::View, run: &mut String, hit: bool| {
        if run.is_empty() {
            return line;
        }
        let t =
            text(std::mem::take(run)).text_color(tok(if hit { "accent" } else { "fg.primary" }));
        line.child(if hit {
            t.font_weight(FontWeight::SEMIBOLD)
        } else {
            t
        })
    };
    for (i, c) in title.chars().enumerate() {
        let h = hits.contains(&i);
        if h != hit {
            line = flush(line, &mut run, hit);
            hit = h;
        }
        run.push(c);
    }
    flush(line, &mut run, hit).into_element()
}

/// 面板：搜索框、分组的结果、滑动的选中底、底部提示。放进 `dialog::frame`。
/// `snap`：这次打开时的数据；`now`：最新的（同一次里条目补进来、改名时只更新列表，搜索框不重建，
/// 输入法正在拼的字不被打断）。
pub(super) fn panel(
    handle: u32,
    snap: PaletteData,
    now: Memo<Option<PaletteData>>,
    stage: super::dialog::Stage,
) -> AnyElement {
    let d = snap;
    let (q0, sel0) = QUERY.with(|m| match m.borrow().get(&handle) {
        Some((s, q, sel)) if *s == d.session => (q.clone(), sel.clone()),
        _ => (String::new(), None),
    });
    let session = d.session;
    let query = signal(q0.clone());
    let sel = signal(sel0);
    let snap = std::rc::Rc::new(d.clone());
    let data = {
        let snap = snap.clone();
        computed(move || live(&snap, now.get().as_ref()))
    };
    let rows = computed(move || {
        let d = data.get();
        arrange(&d.items, &d.recent, &query.get())
    });
    // 选中的那一行：记 id，条目补进来、重排时跟着它走；找不到就第一行。
    let at = move || {
        let rs = rows.get();
        sel.get()
            .and_then(|id| rs.iter().position(|r| r.item.id == id))
            .unwrap_or(0)
    };
    let save = move || {
        QUERY.with(|m| {
            m.borrow_mut().insert(
                handle,
                (session, query.get_untracked(), sel.get_untracked()),
            )
        })
    };
    let step = move |by: i32| {
        let rs = rows.get_untracked();
        if rs.is_empty() {
            return;
        }
        let cur = sel
            .get_untracked()
            .and_then(|id| rs.iter().position(|r| r.item.id == id))
            .unwrap_or(0) as i32;
        let next = (cur + by).clamp(0, rs.len() as i32 - 1) as usize;
        sel.set(Some(rs[next].item.id.clone()));
        save();
    };
    let run = move |i: usize| {
        if let Some(r) = rows.get_untracked().get(i) {
            sidebar_action(handle, SidebarAction::PaletteRun(r.item.id.clone()));
        }
    };
    if stage != super::dialog::Stage::Leave {
        let options = nsh_core::element::KeyOptions {
            when: nsh_core::keymap::When::Always,
            over_focused: nsh_core::keymap::OverFocused::Always,
            ..Default::default()
        };
        // 上下键：Linux、Windows 的输入框不报方向键（只有 macOS 报），所以按快捷键接；输入法拼字时 nsh 交给输入法。
        let repeat = nsh_core::element::KeyOptions {
            repeat: true,
            ..options
        };
        nsh_core::element::on_key_with("down", repeat, move |_| step(1));
        nsh_core::element::on_key_with("up", repeat, move |_| step(-1));
        for n in 1..=9usize {
            nsh_core::element::on_key_with(&format!("mod+{n}"), options, move |_| {
                if let Some(i) = visible_index(&rows.get_untracked(), n) {
                    run(i);
                }
            });
        }
    }
    let field = nsh_core::element::input()
        .flex_1()
        .h(px(40.0))
        .text_size(px(14.0))
        .text_color(tok("fg.primary"))
        .placeholder(tr!("搜索操作、pane、风格、命令…").to_string())
        .default_value(q0)
        .auto_focus(true)
        .auto_correct(false)
        .on_change(move |t: &str| {
            query.set(t.to_owned());
            sel.set(None);
            save();
        })
        .on_submit(move |_: &str| run(at()))
        .on_key_press(move |key: &str| {
            if key == "Escape" {
                sidebar_action(handle, SidebarAction::PaletteClose)
            }
        });
    let search = view()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .px(px(10.0))
        .child(icon(Icon::Search, 15.0, "fg.tertiary"))
        .child(field);
    let row_fill = super::sidebar_view::row_fill(look().form.row_style, true, ROW_H);
    let radius = row_fill.1;
    let fill = match row_fill.0 {
        Some(t) if look().form.row_style == berth_theme::form::RowStyle::Pill => tok(t),
        _ => tok("selected"),
    };
    let list = dynamic(move || {
        let rs = rows.get();
        if rs.is_empty() {
            return view()
                .h(px(56.0))
                .flex_row()
                .items_center()
                .justify_center()
                .child(text(tr!("没有找到").to_string()).text_color(tok("fg.tertiary")))
                .into_element();
        }
        let tops = row_tops(&rs);
        let slide = if motion_on() { 150.0 } else { 0.0 };
        let mut col = view().relative().flex_col().child(
            view()
                .absolute()
                .left_0()
                .right_0()
                .top_0()
                .h(px(ROW_H))
                .rounded(px(radius))
                .bg(fill)
                .shadow_xs()
                .pointer_events(nsh_core::PointerEvents::None)
                .translate_y({
                    let tops = tops.clone();
                    move || px(tops.get(at()).copied().unwrap_or(0.0))
                })
                .transition_transform()
                .duration(slide)
                .ease_out(),
        );
        let mut last = None;
        for (i, r) in rs.iter().enumerate() {
            if last != Some(r.group) {
                last = Some(r.group);
                col = col.child(
                    view()
                        .h(px(HEAD_H))
                        .flex_row()
                        .items_end()
                        .px(px(10.0))
                        .pb(px(3.0))
                        .child(
                            text(group_name(r.group).to_string())
                                .text_size(px(10.5))
                                .text_color(tok("fg.tertiary")),
                        ),
                );
            }
            let id = r.item.id.clone();
            let mut row = view()
                .h(px(ROW_H))
                .flex_row()
                .items_center()
                .gap(px(9.0))
                .px(px(10.0))
                .label(r.item.title.clone())
                .child(icon(r.item.icon, 14.0, "fg.secondary"))
                .child(title_runs(&r.item.title, &r.hits));
            if !r.item.subtitle.is_empty() {
                row = row.child(
                    text(r.item.subtitle.clone())
                        .text_size(px(11.5))
                        .text_color(tok("fg.tertiary")),
                );
            }
            row = row.child(view().flex_1());
            if !r.item.key.is_empty() {
                row = row.child(super::landing::keycap(&r.item.key));
            }
            let hover_id = id.clone();
            col = col.child(
                row.on_mouse_enter(move |_: &MouseEvent| {
                    sel.set(Some(hover_id.clone()));
                    save();
                })
                .on_press(move |_: &()| run(i)),
            );
        }
        scroll().max_h(px(360.0)).child(col).into_element()
    });
    let hint = [tr!("↑↓ 选择"), tr!("↩ 执行"), tr!("esc 关闭")]
        .iter()
        .fold(
            view().flex_row().gap(px(14.0)).px(px(10.0)).pt(px(6.0)),
            |v, t| {
                v.child(
                    text(t.to_string())
                        .text_size(px(10.5))
                        .text_color(tok("fg.tertiary")),
                )
            },
        );
    let mut card = super::dialog::card()
        .w(px(520.0))
        .p(px(6.0))
        .gap(px(4.0))
        .child(search)
        .child(view().h(px(1.0)).bg(tok_alpha("fg.primary", 0.06)))
        .child(list);
    // 还在取快捷命令、或者取的时候出了错：列表下面一行字（跟着数据变，不重建面板）。
    card = card.child(dynamic(move || {
        let d = data.get();
        let line = match (d.loading, d.note) {
            (true, _) => tr!("正在取快捷命令…").to_string(),
            (false, Some(n)) => n,
            (false, None) => return view().into_element(),
        };
        view()
            .px(px(10.0))
            .child(
                text(line)
                    .text_size(px(11.5))
                    .text_color(tok("fg.tertiary")),
            )
            .into_element()
    }));
    let card = card
        .child(view().h(px(1.0)).bg(tok_alpha("fg.primary", 0.06)))
        .child(hint);
    super::dialog::frame(card, stage)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn it(id: &str, g: PaletteGroup, title: &str) -> PaletteItem {
        PaletteItem {
            id: id.into(),
            group: g,
            title: title.into(),
            subtitle: String::new(),
            key: String::new(),
            icon: Icon::Plus,
        }
    }

    #[test]
    fn fuzzy_prefers_word_starts() {
        let a = fuzzy("sr", "Split Right").unwrap();
        assert_eq!(a.1, vec![0, 6]);
        let b = fuzzy("sr", "Search results").unwrap();
        assert!(a.0 >= b.0 || b.1 != vec![0, 7]);
        assert!(fuzzy("xyz", "Split Right").is_none());
    }

    #[test]
    fn fuzzy_matches_cjk() {
        assert_eq!(fuzzy("分屏", "分屏到右边").unwrap().1, vec![0, 1]);
        assert_eq!(fuzzy("右", "分屏到右边").unwrap().1, vec![3]);
    }

    #[test]
    fn empty_query_groups_and_caps() {
        let mut items: Vec<_> = (0..10)
            .map(|i| {
                it(
                    &format!("action:{i}"),
                    PaletteGroup::Action,
                    &format!("A{i}"),
                )
            })
            .collect();
        items.push(it("pane:p", PaletteGroup::Jump, "api"));
        let rows = arrange(&items, &["pane:p".into(), "gone".into()], "");
        assert_eq!(rows[0].group, PaletteGroup::Recent);
        assert_eq!(rows[0].item.id, "pane:p");
        assert_eq!(
            rows.iter()
                .filter(|r| r.group == PaletteGroup::Action)
                .count(),
            6
        );
        assert_eq!(rows.iter().filter(|r| r.item.id == "pane:p").count(), 1);
    }

    #[test]
    fn cmd_digit_picks_visible_row() {
        let items = vec![
            it("a", PaletteGroup::Action, "A"),
            it("b", PaletteGroup::Action, "B"),
        ];
        let rows = arrange(&items, &[], "");
        assert_eq!(visible_index(&rows, 2), Some(1));
        assert_eq!(visible_index(&rows, 3), None);
        assert_eq!(visible_index(&rows, 0), None);
    }

    /// 同一次打开里条目变了（快捷命令取回来、pane 改名）：用新的数据，不重建面板；换了一次打开不用。
    #[test]
    fn live_data_follows_same_session() {
        let d = |session, n: usize| PaletteData {
            session,
            items: (0..n)
                .map(|i| it(&format!("a{i}"), PaletteGroup::Action, "A"))
                .collect(),
            recent: vec![],
            loading: false,
            note: None,
        };
        let snap = d(1, 1);
        assert_eq!(live(&snap, Some(&d(1, 3))).items.len(), 3);
        assert_eq!(live(&snap, Some(&d(2, 5))).items.len(), 1);
        assert_eq!(live(&snap, None).items.len(), 1);
    }

    #[test]
    fn query_ranks_inside_groups() {
        let items = vec![
            it("a", PaletteGroup::Action, "Search results"),
            it("b", PaletteGroup::Action, "Split Right"),
        ];
        let rows = arrange(&items, &[], "sr");
        assert_eq!(rows[0].item.id, "b");
    }
}
