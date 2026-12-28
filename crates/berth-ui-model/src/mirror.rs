//! 屏幕镜像：把 `ScreenSnapshot` / `ScreenDelta` 还原成 `RenderGrid`（S1b 规格 5.1）。
//!
//! 接受规则（计划 2 Global Constraints）：快照总是接受；增量只在已有快照、`seq` 正好是上一帧
//! 加 1、尺寸一致、没有不认识的操作时应用，否则返回 `NeedSnapshot`，调用方重新订阅。
//! 越界的行、格与光标直接忽略（daemon 出错或尺寸竞态时不 panic）。
//!
//! 接不上的一帧只要一次快照：要过之后、快照到达之前的失败返回 `Ignored`（积压里的一串增量
//! 不会变成一串订阅）。断线时 `reset` 只作废流、保留上一幅画面（`is_stale`），窗口可以继续
//! 显示它直到新快照到来。

use std::collections::HashMap;
use std::ops::Range;

use crate::history::HistoryCache;
use term_core::{CellStyle, CellWidth, Color, CursorShape, RenderCell, RenderGrid, Underline};
use term_proto::msg::{
    self, CommandMark, GridSize, HistoryRange, HistoryRows, ImagePlacement, LinkDef, RowPatch,
    ScreenColor, ScreenColors, ScreenCursor, ScreenDelta, ScreenSnapshot, ScreenStyle, delta_op,
    screen_color,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied {
    Ok,
    /// 这一帧接不上：重新订阅以取得快照。
    NeedSnapshot,
    /// 接不上，但快照已经要过了：等它到来。
    Ignored,
}

#[derive(Default)]
pub struct ScreenMirror {
    grid: Option<RenderGrid>,
    seq: u64,
    /// 当前流的快照已经应用过：增量可以接上。
    synced: bool,
    /// 已经要过快照、还没到。
    requested: bool,
    /// 光标的形状与闪不闪（不在 `RenderGrid` 里）。
    cursor_shape: CursorShape,
    cursor_blink: bool,
    reverse_video: bool,
    mouse: u32,
    key_release: bool,
    /// 屏幕上的图片，按画的顺序。
    images: Vec<ImagePlacement>,
    /// 有书签的行（绝对行号，升序）。
    bookmarks: Vec<u64>,
    /// 程序改过的颜色（盖在主题上面）。
    colors: ScreenColors,
    /// 画面里用到的超链接：单元格的 `link()` → (地址, 程序给的名字)。
    links: HashMap<u16, (String, String)>,
    /// 屏幕各行是不是折到下一行。
    wrapped: Vec<bool>,
    /// 屏幕各行是哪条命令的提示符。
    commands: Vec<Option<CommandMark>>,
    /// 最近结束的命令：缓存着的历史行里还是旧样子，按编号盖上。
    finished: HashMap<u32, CommandMark>,
    /// 滚动历史的范围；None = 对方不支持翻看。
    history: Option<HistoryRange>,
    alternate_scroll: bool,
    bracketed_paste: bool,
    /// 程序在备用屏上（全屏程序）。
    alt_screen: bool,
    /// 光标形状是程序明说的。
    cursor_explicit: bool,
    /// 翻看时用的历史行。没人翻看时是空的。
    pub(crate) cache: HistoryCache,
    /// 各个翻看的窗口附近、值得留着的行。没人翻看时是空的。
    pub(crate) keep: Vec<Range<u64>>,
}

impl ScreenMirror {
    pub fn new() -> ScreenMirror {
        ScreenMirror::default()
    }

    /// 最近一幅画面；从来没有收到过快照时为 None。
    pub fn grid(&self) -> Option<&RenderGrid> {
        self.grid.as_ref()
    }

    /// 光标的形状，以及闪不闪。
    pub fn cursor_style(&self) -> (CursorShape, bool) {
        (self.cursor_shape, self.cursor_blink)
    }

    /// 形状是程序用 DECSCUSR 1–6 明说的（false = 默认，照外观设置画；旧 daemon 总是 false）。
    pub fn cursor_explicit(&self) -> bool {
        self.cursor_explicit
    }

    /// 整屏反显（`?5`）：默认的前景与背景对调着画。
    pub fn reverse_video(&self) -> bool {
        self.reverse_video
    }

    /// 程序要哪些鼠标事件：0 不要、1 按下与松开、2 再加按着键的移动、3 所有移动。
    pub fn mouse(&self) -> u32 {
        self.mouse
    }

    /// 程序要不要按键的松开事件。旧的 daemon 不会设它：对它们不发松开（会被当成又按了一次）。
    pub fn key_release(&self) -> bool {
        self.key_release
    }

    /// 屏幕上的图片，按画的顺序（先画的在下面）。
    pub fn images(&self) -> &[ImagePlacement] {
        &self.images
    }

    /// 有书签的行（绝对行号，升序）。
    pub fn bookmarks(&self) -> &[u64] {
        &self.bookmarks
    }

    /// 程序改过的颜色；都没改过时各项是空的。
    pub fn colors(&self) -> &ScreenColors {
        &self.colors
    }

    /// 手上留着几行历史（测试用）。
    pub fn cached_rows(&self) -> usize {
        self.cache.len()
    }

    /// 滚动历史的范围：屏幕第一行的绝对行号是 `end`。
    pub fn history(&self) -> Option<HistoryRange> {
        self.history
    }

    /// 滚轮该变成方向键（备用屏、程序没要鼠标、没关 `?1007`）。
    pub fn alternate_scroll(&self) -> bool {
        self.alternate_scroll
    }

    /// 程序开了括号粘贴。
    pub fn bracketed_paste(&self) -> bool {
        self.bracketed_paste
    }

    pub fn alt_screen(&self) -> bool {
        self.alt_screen
    }

    /// 从绝对行号 `top` 起的一屏：历史里的行加屏幕上的行。还没取到的行是空的。没有光标。
    pub fn view(&self, top: u64) -> Option<RenderGrid> {
        let (grid, end) = (self.grid.as_ref()?, self.history?.end);
        let cols = usize::from(grid.cols);
        let mut out = RenderGrid {
            cols: grid.cols,
            rows: grid.rows,
            cells: vec![blank(); grid.cells.len()],
            cursor: None,
        };
        for (at, line) in (top..).zip(out.cells.chunks_mut(cols)) {
            let from = match at.checked_sub(end) {
                Some(y) => grid.cells.get(y as usize * cols..(y as usize + 1) * cols),
                None => self.cache.row(at).map(|(cells, _)| cells),
            };
            if let Some(from) = from.filter(|f| f.len() == cols) {
                line.clone_from_slice(from);
            }
        }
        Some(out)
    }

    /// 绝对行号 `at` 那一行：格子，以及是不是折到下一行。手上没有的是 None。
    pub(crate) fn line(&self, at: u64) -> Option<(&[RenderCell], bool)> {
        let (grid, end) = (self.grid.as_ref()?, self.history?.end);
        let Some(y) = at.checked_sub(end) else {
            return self.cache.row(at);
        };
        let (y, cols) = (usize::try_from(y).ok()?, usize::from(grid.cols));
        let from = y.checked_mul(cols)?;
        let cells = grid.cells.get(from..from + cols)?;
        Some((cells, self.wrapped.get(y).copied().unwrap_or(false)))
    }

    /// 绝对行号 `at` 那一行是哪条命令的提示符。
    pub fn command(&self, at: u64) -> Option<CommandMark> {
        let mark = match at.checked_sub(self.history?.end) {
            Some(y) => *self.commands.get(usize::try_from(y).ok()?)?,
            None => self.cache.command(at),
        }?;
        Some(self.finished.get(&mark.id).copied().unwrap_or(mark))
    }

    /// 编号是 `id` 的命令结束了（订阅以来看到的）。
    pub fn has_finished(&self, id: u32) -> bool {
        self.finished.contains_key(&id)
    }

    /// 那一屏上的图片。
    pub fn view_images(&self, top: u64) -> Vec<ImagePlacement> {
        let Some(range) = self.history else {
            return Vec::new();
        };
        let place = |at: i64, p: &ImagePlacement| {
            let row = i32::try_from(at - top as i64).ok()?;
            Some(ImagePlacement { row, ..*p })
        };
        let old = self.cache.images().iter().map(|(at, p)| place(*at, p));
        let now = self
            .images
            .iter()
            .map(|p| place(range.end as i64 + i64::from(p.row), p));
        old.chain(now).flatten().collect()
    }

    /// 历史行到了。返回画面可能变了没有。
    pub(crate) fn apply_history(&mut self, h: &HistoryRows) -> bool {
        self.cache.answered(h.rows.is_empty(), self.history);
        let (Some(range), Some(grid)) = (self.history, &self.grid) else {
            return false;
        };
        if h.epoch != range.epoch || h.rows.is_empty() {
            return false;
        }
        let mut line = RenderGrid {
            cols: grid.cols,
            rows: 1,
            cells: vec![blank(); usize::from(grid.cols)],
            cursor: None,
        };
        let rows = h
            .rows
            .iter()
            .map(|row| {
                write_row(
                    &mut line,
                    &RowPatch {
                        y: 0,
                        ..row.clone()
                    },
                );
                let at = h.from + u64::from(row.y);
                (at, (line.cells.clone(), row.wrapped, row.command))
            })
            .collect::<Vec<_>>();
        self.learn_links(&h.links);
        self.cache.insert(h.from, rows, h.images.iter().copied());
        self.cache.prune(&self.keep);
        true
    }

    /// 每一帧都带的那些。`epoch` 变了：缓存的历史行作废。
    fn note_history(&mut self, history: Option<HistoryRange>, scroll: bool, paste: bool) {
        if self.history.map(|h| h.epoch) != history.map(|h| h.epoch) {
            self.cache.clear();
        }
        self.history = history;
        self.alternate_scroll = scroll;
        self.bracketed_paste = paste;
    }

    /// 这一帧把屏幕顶上的几行滚进了历史：有人在翻看的话，先拿旧画面上的顶着。
    fn keep_scrolled(&mut self, next: Option<HistoryRange>) {
        let (Some(old), Some(new), Some(grid)) = (self.history, next, &self.grid) else {
            return;
        };
        if self.keep.is_empty() || old.epoch != new.epoch {
            return;
        }
        let gone = new.end.saturating_sub(old.end).min(u64::from(grid.rows)) as usize;
        let lines = grid.cells.chunks(usize::from(grid.cols)).take(gone);
        for (y, line) in lines.enumerate() {
            let at = old.end + y as u64;
            // 停在很上面时，底下滚走的行用不着：都记的话窗口的内存会一直涨。
            if self.keep.iter().any(|r| r.contains(&at)) {
                let wrapped = self.wrapped.get(y).copied().unwrap_or(false);
                let command = self.commands.get(y).copied().flatten();
                self.cache.guess(at, line.to_vec(), wrapped, command);
            }
        }
    }

    /// 单元格的链接编号（`RenderCell::link`）对应的地址；0 与不认识的编号没有。
    pub fn link(&self, id: u16) -> Option<&str> {
        self.links.get(&id).map(|(uri, _)| uri.as_str())
    }

    /// 有画面，但它属于已经作废的流（断线后、新快照到来之前）。
    pub fn is_stale(&self) -> bool {
        self.grid.is_some() && !self.synced
    }

    /// 作废当前流（断线重连：旧流的 seq 不再可信）；画面保留。
    pub fn reset(&mut self) {
        self.synced = false;
        self.requested = false;
        self.cache.disconnected();
    }

    /// 调用方已经发出订阅（要快照）：之后接不上的增量安静地忽略。
    pub fn mark_requested(&mut self) {
        self.requested = true;
    }

    pub fn apply_snapshot(&mut self, s: &ScreenSnapshot) -> Applied {
        let (cols, rows) = dims(s.size.as_ref());
        let mut grid = RenderGrid {
            cols,
            rows,
            cells: vec![blank(); usize::from(cols) * usize::from(rows)],
            cursor: None,
        };
        self.wrapped = vec![false; usize::from(rows)];
        self.commands = vec![None; usize::from(rows)];
        self.finished.clear();
        for row in &s.rows {
            write_row(&mut grid, row);
            note_row(&mut self.wrapped, &mut self.commands, row);
        }
        grid.cursor = cursor(&grid, s.cursor.as_ref());
        // 快照是完整的：链接表整个换掉。
        self.links.clear();
        self.learn_links(&s.links);
        // 缓存的历史行用的是旧链接表里的编号、旧的宽度。
        self.cache.clear();
        self.note_history(s.history, s.alternate_scroll, s.bracketed_paste);
        self.alt_screen = s.alt_screen;
        self.note_cursor(s.cursor.as_ref());
        self.reverse_video = s.reverse_video;
        self.mouse = s.mouse;
        self.key_release = s.key_release;
        self.images = s.images.clone().unwrap_or_default().placements;
        self.bookmarks.clone_from(&s.bookmarks);
        // 快照里的是完整的一份：从空的开始并（顺便把坏掉的对端给的越界项、乱序项理好）。
        self.colors = ScreenColors::default();
        if let Some(full) = &s.colors {
            apply_colors(&mut self.colors, full);
        }
        self.grid = Some(grid);
        self.seq = s.seq;
        self.synced = true;
        self.requested = false;
        Applied::Ok
    }

    pub fn apply_delta(&mut self, d: &ScreenDelta) -> Applied {
        let fits = self.synced
            && d.seq == self.seq.wrapping_add(1)
            && self
                .grid
                .as_ref()
                .is_some_and(|g| dims(d.size.as_ref()) == (g.cols, g.rows))
            && d.ops.iter().all(|op| op.op.is_some());
        if !fits || self.grid.is_none() {
            if self.requested {
                return Applied::Ignored;
            }
            self.requested = true;
            return Applied::NeedSnapshot;
        }
        self.keep_scrolled(d.history);
        for c in &d.finished {
            // 只为手上的历史行记着；长久开着的窗口也别一直攒。
            if self.finished.len() >= 10_000 {
                self.finished.clear();
                self.cache.clear();
            }
            self.finished.insert(c.id, *c);
        }
        self.note_history(d.history, d.alternate_scroll, d.bracketed_paste);
        self.alt_screen = d.alt_screen;
        self.learn_links(&d.links);
        self.reverse_video = d.reverse_video;
        self.mouse = d.mouse;
        self.key_release = d.key_release;
        if let Some(b) = &d.bookmarks {
            self.bookmarks.clone_from(&b.rows);
        }
        if let Some(images) = &d.images {
            self.images.clone_from(&images.placements);
        }
        if let Some(diff) = &d.colors {
            apply_colors(&mut self.colors, diff);
        }
        for op in &d.ops {
            if let Some(delta_op::Op::Cursor(c)) = &op.op {
                self.note_cursor(Some(c));
            }
        }
        let grid = self.grid.as_mut().expect("checked above");
        for op in &d.ops {
            match &op.op {
                Some(delta_op::Op::Rows(r)) => {
                    for row in &r.rows {
                        write_row(grid, row);
                        note_row(&mut self.wrapped, &mut self.commands, row);
                    }
                }
                Some(delta_op::Op::Cursor(c)) => grid.cursor = cursor(grid, Some(c)),
                None => unreachable!("checked above"),
            }
        }
        self.seq = d.seq;
        Applied::Ok
    }
}

impl ScreenMirror {
    fn learn_links(&mut self, links: &[LinkDef]) {
        for link in links {
            if let Ok(id) = u16::try_from(link.id) {
                self.links.insert(id, (link.uri.clone(), link.name.clone()));
            }
        }
    }

    fn note_cursor(&mut self, cursor: Option<&ScreenCursor>) {
        let Some(c) = cursor else { return };
        self.cursor_shape = match msg::CursorShape::try_from(c.shape) {
            Ok(msg::CursorShape::Underline) => CursorShape::Underline,
            Ok(msg::CursorShape::Bar) => CursorShape::Bar,
            _ => CursorShape::Block,
        };
        self.cursor_blink = c.blink;
        self.cursor_explicit = c.explicit;
    }
}

/// 把增量里变了的颜色并进现有的那一份（保持调色板按编号升序）。
fn apply_colors(colors: &mut ScreenColors, diff: &ScreenColors) {
    for code in &diff.cleared {
        match code {
            256 => colors.fg = None,
            257 => colors.bg = None,
            258 => colors.cursor = None,
            index => colors.palette.retain(|p| p.index != *index),
        }
    }
    colors.fg = diff.fg.or(colors.fg);
    colors.bg = diff.bg.or(colors.bg);
    colors.cursor = diff.cursor.or(colors.cursor);
    for entry in &diff.palette {
        // 越界的编号不收（调色板只有 256 项）：不让一个坏掉的对端把表撑大。
        if entry.index > 255 {
            continue;
        }
        match colors
            .palette
            .binary_search_by_key(&entry.index, |p| p.index)
        {
            Ok(i) => colors.palette[i] = *entry,
            Err(i) => colors.palette.insert(i, *entry),
        }
    }
}

/// 协议里的样式 → 单元格的样式。缺省的字段就是「没有这个属性」。
fn style_of(style: Option<&ScreenStyle>, link: u32) -> CellStyle {
    let link = u16::try_from(link).unwrap_or(0);
    let Some(s) = style else {
        return CellStyle {
            link,
            ..CellStyle::default()
        };
    };
    CellStyle {
        fg: color(s.fg.as_ref()),
        bg: color(s.bg.as_ref()),
        underline_color: color(s.underline_color.as_ref()),
        bold: s.bold,
        faint: s.faint,
        italic: s.italic,
        blink: s.blink,
        inverse: s.inverse,
        hidden: s.hidden,
        strike: s.strike,
        overline: s.overline,
        underline: match s.underline {
            1 => Underline::Single,
            2 => Underline::Double,
            3 => Underline::Curly,
            4 => Underline::Dotted,
            5 => Underline::Dashed,
            _ => Underline::None,
        },
        link,
    }
}

fn dims(size: Option<&GridSize>) -> (u16, u16) {
    let clamp = |v: u32| u16::try_from(v).unwrap_or(u16::MAX).max(1);
    size.map_or((1, 1), |s| (clamp(s.cols), clamp(s.rows)))
}

fn blank() -> RenderCell {
    RenderCell::new(
        " ",
        Color::Default,
        Color::Default,
        false,
        false,
        CellWidth::Narrow,
    )
}

fn color(c: Option<&ScreenColor>) -> Color {
    match c.and_then(|c| c.v.as_ref()) {
        None => Color::Default,
        Some(screen_color::V::Indexed(i)) => Color::Indexed(u8::try_from(*i).unwrap_or(u8::MAX)),
        Some(screen_color::V::Rgb(v)) => Color::Rgb((v >> 16) as u8, (v >> 8) as u8, *v as u8),
    }
}

fn cursor(grid: &RenderGrid, c: Option<&ScreenCursor>) -> Option<(u16, u16)> {
    let c = c.filter(|c| c.visible)?;
    let (x, y) = (u16::try_from(c.x).ok()?, u16::try_from(c.y).ok()?);
    (x < grid.cols && y < grid.rows).then_some((x, y))
}

fn note_row(wrapped: &mut [bool], commands: &mut [Option<CommandMark>], row: &RowPatch) {
    let y = row.y as usize;
    if let (Some(w), Some(c)) = (wrapped.get_mut(y), commands.get_mut(y)) {
        *w = row.wrapped;
        *c = row.command;
    }
}

/// 整行替换：先清成默认空白，再按 run 写；越界的格与放不下的宽字符不写。
fn write_row(grid: &mut RenderGrid, row: &RowPatch) {
    let Ok(y) = u16::try_from(row.y) else { return };
    if y >= grid.rows {
        return;
    }
    let cols = usize::from(grid.cols);
    let base = usize::from(y) * cols;
    grid.cells[base..base + cols].fill(blank());
    for run in &row.runs {
        let style = style_of(run.style.as_ref(), run.link);
        let cell = |text: &str, width| RenderCell::styled(text, &style, width);
        let mut x = run.x as usize;
        if run.clusters.is_empty() {
            let mut buf = [0u8; 4];
            for ch in run.text.chars() {
                if x >= cols {
                    break;
                }
                grid.cells[base + x] = cell(ch.encode_utf8(&mut buf), CellWidth::Narrow);
                x += 1;
            }
            continue;
        }
        let mut at = 0usize;
        for c in &run.clusters {
            let end = at + c.bytes as usize;
            let Some(text) = run.text.get(at..end) else {
                break; // 字节数与文本对不上：丢掉这个 run 剩下的部分
            };
            at = end;
            let wide = c.cells == 2;
            if x >= cols || (wide && x + 1 >= cols) {
                break;
            }
            if wide {
                grid.cells[base + x] = cell(text, CellWidth::WideHead);
                grid.cells[base + x + 1] = cell("", CellWidth::WideTail);
                x += 2;
            } else {
                grid.cells[base + x] = cell(text, CellWidth::Narrow);
                x += 1;
            }
        }
    }
}
