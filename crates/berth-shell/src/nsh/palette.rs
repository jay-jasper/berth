//! 全能命令面板（命令面板 spec）：一个搜索框搜操作、pane、工作区、风格、主题、快捷命令。

use super::icons::Icon;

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
    fn query_ranks_inside_groups() {
        let items = vec![
            it("a", PaletteGroup::Action, "Search results"),
            it("b", PaletteGroup::Action, "Split Right"),
        ];
        let rows = arrange(&items, &[], "sr");
        assert_eq!(rows[0].item.id, "b");
    }
}
