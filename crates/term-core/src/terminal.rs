use crate::engine::{Modes, RenderCell, RenderGrid, ScreenDelta, TermEngine, TermEvent};
use crate::keys::{KeyEvent, LegacyModes, encode_kitty, encode_legacy_with, encode_paste};
use crate::parser::Parser;
use crate::screen::Screen;

/// 列数上限（P0a 设计值）。
pub const MAX_COLS: u16 = 1024;
/// 行数上限（P0a 设计值）。
pub const MAX_ROWS: u16 = 512;

fn clamp_size(cols: u16, rows: u16) -> (u16, u16) {
    (cols.clamp(1, MAX_COLS), rows.clamp(1, MAX_ROWS))
}

#[derive(Clone)]
pub struct Terminal {
    parser: Parser,
    pub(crate) screen: Screen,
}

/// 一个 pane 最多多少个书签：每一帧都要看一遍有没有变。
const MAX_BOOKMARKS: usize = 1000;

impl Terminal {
    /// 尺寸被夹到 `1..=MAX_COLS` × `1..=MAX_ROWS`。
    pub fn new(cols: u16, rows: u16) -> Terminal {
        let (cols, rows) = clamp_size(cols, rows);
        Terminal {
            parser: Parser::new(),
            screen: Screen::new(cols, rows),
        }
    }

    /// 同 `new`，滚动历史的上限用 `limit` 字节（默认是 16 MiB；0 = 不留历史）。
    pub fn with_scrollback(cols: u16, rows: u16, limit: usize) -> Terminal {
        let mut t = Terminal::new(cols, rows);
        t.screen.history = crate::history::History::new(limit);
        t
    }

    /// 把滚动历史砍到 `bytes` 字节以下（从最旧的一端整块丢；上限不变）。
    pub fn trim_scrollback(&mut self, bytes: usize) {
        self.screen.history.trim_to(bytes);
    }

    /// 第 y 行的可见文本（裁掉行尾空白）；y 越界时返回空串。
    pub fn row_text(&self, y: u16) -> String {
        if y < self.screen.grid.rows() {
            self.screen.grid.row_text(y)
        } else {
            String::new()
        }
    }

    /// 解析器里还没走完的字节（半个转义序列或半个 UTF-8 字符）。attach 画面要附上它们，
    /// 后续的实时字节才能在用户的终端里接成完整的序列。
    pub fn pending_bytes(&self) -> &[u8] {
        self.parser.in_flight()
    }

    /// DEC 2026 同步输出结束的累计次数（S1b：daemon 用它判断同步是否在一块输出里重新开始）。
    pub fn sync_ends(&self) -> u64 {
        self.screen.sync_ends
    }

    /// 这个终端当前的 OSC 7501 状态：有根记录取根记录，否则取最近更新的。
    pub fn status(&self) -> Option<&crate::status::StatusRecord> {
        self.screen.status.effective()
    }

    /// 程序自己撤回了它的状态（OSC 7501 clear）。
    pub fn status_withdrawn(&self) -> bool {
        self.screen.status.withdrawn()
    }

    /// 程序说它在等用户（OSC 7501；子任务的也算）。
    pub fn status_blocked(&self) -> bool {
        self.screen.status.blocked()
    }

    /// 记录表里的记录数。
    pub fn status_records(&self) -> usize {
        self.screen.status.len()
    }

    /// 进程退出：丢弃 working / blocked 记录（docs/02 第 2.2 节的生命周期）。
    pub fn drop_transient_status(&mut self) -> bool {
        self.screen.status.drop_transient()
    }

    /// 超链接表里现在有多少条。
    pub fn link_count(&self) -> usize {
        self.screen.links.len()
    }

    /// 打开终端图片：`host` 负责存图（见 `graphics::ImageHost`），`quota` 是两个屏合计的字节数。
    /// `None` = 不支持图片（默认）：图片命令忽略、不应答。换宿主时原来的图都清掉。
    pub fn set_image_host(
        &mut self,
        host: Option<Box<dyn crate::graphics::ImageHost>>,
        quota: usize,
    ) {
        self.screen.graphics.set_host(host, quota);
        self.screen.mark_all();
    }

    pub fn images_enabled(&self) -> bool {
        self.screen.graphics.enabled()
    }

    /// 屏幕上看得见的图片，按画的顺序（先画的在下面）。
    pub fn images(&self) -> Vec<crate::graphics::ImagePlacement> {
        let s = &self.screen;
        s.graphics.visible(s.alt, s.grid.rows())
    }

    /// 整个在滚动历史里、与绝对行号 `rows` 重叠的图片。给出的 `row` 相对于 `rows.start`。
    pub fn history_images(
        &self,
        rows: std::ops::Range<u64>,
    ) -> Vec<crate::graphics::ImagePlacement> {
        let s = &self.screen;
        let end = s.history.range().end;
        let back = |at: u64| i32::try_from(end.saturating_sub(at)).unwrap_or(i32::MAX);
        let (top, bottom) = (-back(rows.start), -back(rows.end));
        s.graphics
            .in_history(top, bottom)
            .into_iter()
            .map(|mut p| {
                p.row -= top;
                p
            })
            .collect()
    }

    /// 主屏的滚动历史存着哪些行，不管现在是不是备用屏（`history_row`、`history_images` 用的就是它）。
    pub fn stored_history(&self) -> crate::history::HistoryRange {
        self.screen.history.range()
    }

    /// 现在能翻看的范围。备用屏没有历史可翻：给空的。
    pub fn history_range(&self) -> crate::history::HistoryRange {
        let mut range = self.stored_history();
        if self.screen.alt {
            range.first = range.end;
        }
        range
    }

    /// 屏幕第 `y` 行是哪条命令的提示符。
    pub fn row_command(&self, y: u16) -> Option<crate::commands::CommandMark> {
        let s = &self.screen;
        if s.alt || y >= s.grid.rows() {
            return None;
        }
        s.commands.mark(s.grid.row_meta(y).command)
    }

    /// 编号是 `id` 的命令。
    pub fn command(&self, id: u32) -> Option<&crate::commands::Command> {
        self.screen.commands.get(id)
    }

    /// 有书签的行（绝对行号，升序）。备用屏里没有。
    pub fn bookmarks(&self) -> Vec<u64> {
        let s = &self.screen;
        if s.alt {
            return Vec::new();
        }
        let end = s.history.range().end;
        let here = (0..s.grid.rows()).filter(|y| s.grid.row_meta(*y).marks.bookmarked());
        let here = here.map(|y| end + u64::from(y));
        s.history.bookmarks().chain(here).collect()
    }

    /// 检查点恢复（`attach::checkpoint` 给的）：按「从最后一行往上数第几行」打上书签，备用屏里也行。
    /// 已经不在历史里的跳过。
    pub fn restore_bookmarks(&mut self, from_end: &[u64]) {
        let s = &mut self.screen;
        let history = s.history.len() as u64;
        let total = history + u64::from(s.grid.rows());
        for k in from_end {
            let Some(i) = total.checked_sub(k + 1) else {
                continue;
            };
            match i.checked_sub(history) {
                None => s.history.set_bookmark(i as usize, true),
                Some(y) => s
                    .main_grid_mut()
                    .row_meta_mut(y as u16)
                    .marks
                    .set_bookmark(true),
            }
        }
    }

    /// 给一行打上书签；已经有的去掉。折行的记在那段逻辑行的头一行上（改宽度时跟着它走）。
    /// 返回现在有没有；行不在了、在备用屏里、已经有 `MAX_BOOKMARKS` 个时不做，返回 None。
    pub fn toggle_bookmark(&mut self, row: u64) -> Option<bool> {
        let range = self.history_range();
        let last = range.end + u64::from(self.screen.grid.rows());
        if self.screen.alt || !(range.first..last).contains(&row) {
            return None;
        }
        let s = &mut self.screen;
        let meta = |s: &crate::screen::Screen, at: u64| match at.checked_sub(range.end) {
            Some(y) => s.grid.row_meta(y as u16),
            None => {
                let index = (at - range.first) as usize;
                s.history.meta(index).unwrap_or_default()
            }
        };
        let mut at = row;
        while at > range.first && row - at < crate::find::MAX_JOIN && meta(s, at - 1).wrapped {
            at -= 1;
        }
        let on = !meta(s, at).marks.bookmarked();
        if on && self.bookmarks().len() >= MAX_BOOKMARKS {
            return None;
        }
        let s = &mut self.screen;
        match at.checked_sub(range.end) {
            Some(y) => s.grid.row_meta_mut(y as u16).marks.set_bookmark(on),
            None => s.history.set_bookmark((at - range.first) as usize, on),
        }
        Some(on)
    }

    /// 找一条跑过的命令。只看行上的编号，不碰内容。备用屏里没有命令。
    pub fn find_command(&self, which: crate::commands::Which) -> Option<crate::commands::Found> {
        use crate::commands::{Found, Which};
        let s = &self.screen;
        if s.alt {
            return None;
        }
        let range = s.history.range();
        let last = range.end + u64::from(s.grid.rows());
        let id = |at: u64| match at.checked_sub(range.end) {
            Some(y) => s.grid.row_meta(y as u16).command,
            None => {
                let index = (at - range.first) as usize;
                s.history.meta(index).map_or(0, |m| m.command)
            }
        };
        let ran = |at: &u64| s.commands.get(id(*at)).is_some_and(|c| c.ran());
        let row = match which {
            Which::Above(at) => (range.first..at.min(last)).rev().find(ran),
            Which::Below(at) => (at.wrapping_add(1).max(range.first)..last).find(ran),
            Which::At(at) => Some(at).filter(|at| (range.first..last).contains(at) && ran(at)),
            Which::Last => (range.first..last)
                .rev()
                .find(|at| ran(at) && s.commands.get(id(*at)).is_some_and(|c| !c.running)),
        }?;
        let id_here = id(row);
        let c = s.commands.get(id_here)?;
        let end = match c.running {
            true => Some((range.end + u64::from(s.y), s.x)),
            false => c.end.map(|end| self.before_eol_mark(end, c.start)),
        };
        // 清过屏、局部滚动过的话记下的行号和内容对不上：起点得在提示符之后，终点不能越过下一条的提示符。
        let output = c.start.zip(end).filter(|(start, end)| {
            *start <= *end
                && start.0 >= row
                && end.0 < last
                && !(row + 1..end.0).any(|at| id(at) != 0)
        });
        Some(Found {
            id: id_here,
            row,
            exit: c.exit,
            running: c.running,
            text: c.text.clone(),
            output,
        })
    }

    /// 输出没有换行结尾时，zsh 先印一个反显的 `%`（root 是 `#`）和一串折到下一行的空格，再轮到我们的标记：
    /// 这些不是输出，终点退回到它们前面。
    fn before_eol_mark(
        &self,
        end: crate::commands::Point,
        start: Option<crate::commands::Point>,
    ) -> crate::commands::Point {
        let range = self.history_range();
        let Some(row) = end
            .0
            .checked_sub(1)
            .filter(|row| end.1 == 0 && *row >= range.first && start.is_some_and(|s| *row >= s.0))
        else {
            return end;
        };
        let mut cells = Vec::new();
        let wrapped = match row.checked_sub(range.end) {
            Some(y) if y < u64::from(self.screen.grid.rows()) => {
                self.snapshot_row(y as u16, &mut cells);
                self.screen.grid.row_meta(y as u16).wrapped
            }
            Some(_) => false,
            None => match self.history_row((row - range.first) as usize) {
                Some(r) => {
                    cells = r.cells;
                    r.wrapped
                }
                None => false,
            },
        };
        let last = cells.iter().rposition(|c| !matches!(c.text(), "" | " "));
        match last {
            Some(x) if wrapped && cells[x].inverse() && matches!(cells[x].text(), "%" | "#") => {
                (row, x as u16).max(start.unwrap_or_default())
            }
            _ => end,
        }
    }

    /// 一共结束过多少条命令。
    pub fn finished_commands(&self) -> u64 {
        self.screen.commands.finished()
    }

    /// 第 `since` 条之后结束的命令（最近 256 条以内）。
    pub fn finished_since(&self, since: u64) -> Vec<crate::commands::CommandMark> {
        self.screen.commands.finished_since(since)
    }

    /// 屏幕第 `y` 行是写满之后折到下一行的。
    pub fn row_wrapped(&self, y: u16) -> bool {
        let g = &self.screen.grid;
        y < g.rows() && g.row_meta(y).wrapped
    }

    /// 选区里的文本，以及是不是因为超过 `max` 字节截断了。已经淘汰的行跳过。
    pub fn selection_text(&self, span: crate::selection::Span, max: usize) -> (String, bool) {
        let (range, (cols, rows)) = (self.history_range(), self.size());
        let mut out = crate::selection::Builder::new(span, cols, max);
        let last = span.end.0.min(range.end + u64::from(rows) - 1);
        for at in span.start.0.max(range.first)..=last {
            let more = if at < range.end {
                let index = (at - range.first) as usize;
                let Some((cells, meta)) = self.screen.history.stored_row(index, cols) else {
                    continue;
                };
                let cells: Vec<RenderCell> = cells.into_iter().map(RenderCell::from_cell).collect();
                out.row(at, &cells, meta)
            } else {
                let y = (at - range.end) as u16;
                let mut cells = Vec::new();
                self.snapshot_row(y, &mut cells);
                out.row(at, &cells, self.screen.grid.row_meta(y))
            };
            if !more {
                break;
            }
        }
        out.finish()
    }

    /// 在 `[first, end)` 这些行里从下往上找。返回找到的（一段逻辑行之内从前往后）与找到了哪一行为止：
    /// 没到 `first` 就是这一批的量够了，从那里接着找。起点落在折行的中间时往上取整。
    pub fn find(
        &self,
        needle: &crate::find::Needle,
        first: u64,
        end: u64,
        max: usize,
    ) -> (Vec<crate::find::Hit>, u64) {
        use crate::find::{Line, find_in_row};
        /// 一批最多找多少行（多少字节见 `Needle::batch`）。
        const ROWS: u64 = 20_000;
        let (range, (cols, rows)) = (self.history_range(), self.size());
        let join = needle.max_join(cols);
        let first = first.max(range.first);
        let end = end.min(range.end + u64::from(rows));
        let grid = &self.screen.grid;
        let stored = |at: u64| self.screen.history.text((at - range.first) as usize);
        let wrapped = |at: u64| match at.checked_sub(range.end) {
            Some(y) => grid.row_meta(y as u16).wrapped,
            None => stored(at).is_some_and(|r| r.3.wrapped),
        };
        let (mut hits, mut line, mut cells) = (Vec::new(), Line::default(), Vec::new());
        let (mut at, mut bytes) = (end, 0);
        while at > first && hits.len() < max && end - at < ROWS && bytes < needle.batch() {
            let last = at - 1;
            at = last;
            while at > range.first && last - at + 1 < join && wrapped(at - 1) {
                at -= 1;
            }
            if at == last && at < range.end {
                if let Some((text, lens, ..)) = stored(at) {
                    find_in_row(at, text, &lens, needle, &mut hits);
                    bytes += needle.spent(text.len());
                }
                continue;
            }
            line.clear();
            for row in at..=last {
                if let Some(y) = row.checked_sub(range.end) {
                    cells.clear();
                    self.snapshot_row(y as u16, &mut cells);
                    line.push_cells(row, &cells, grid.row_meta(y as u16));
                } else if let Some((text, lens, used, meta)) = stored(row) {
                    line.push_stored(row, text, &lens, used, meta);
                }
            }
            line.find(needle, &mut hits);
            bytes += needle.spent(line.len());
        }
        (hits, at.min(end))
    }

    /// 图片现在占多少账：(字节, 张数)。
    pub fn image_usage(&self) -> (usize, usize) {
        self.screen.graphics.usage()
    }

    pub fn cursor(&self) -> (u16, u16) {
        (self.screen.x, self.screen.y)
    }

    fn visible_cursor(&self) -> Option<(u16, u16)> {
        self.screen
            .cursor_visible
            .then_some((self.screen.x, self.screen.y))
    }
}

impl TermEngine for Terminal {
    fn feed(&mut self, bytes: &[u8], out: &mut Vec<TermEvent>) {
        self.parser.feed(&mut self.screen, bytes);
        out.append(&mut self.screen.events);
    }

    fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.screen.replies)
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        let (cols, rows) = clamp_size(cols, rows);
        self.screen.resize(cols, rows);
    }

    fn set_cell_pixels(&mut self, width: u16, height: u16) {
        self.screen.cell_px = (width, height);
    }

    fn set_default_colors(&mut self, fg: (u8, u8, u8), bg: (u8, u8, u8), cursor: (u8, u8, u8)) {
        self.screen.palette.set_defaults(fg, bg, cursor);
    }

    fn colors(&self) -> &crate::palette::Palette {
        &self.screen.palette
    }

    fn scrollback(&self) -> crate::history::ScrollbackStats {
        self.screen.history.stats()
    }

    fn history_row(&self, index: usize) -> Option<crate::history::HistoryRow> {
        let cols = self.screen.grid.cols();
        let (cells, meta) = self.screen.history.row(index, cols)?;
        Some(crate::history::HistoryRow {
            cells: cells.into_iter().map(RenderCell::from_cell).collect(),
            wrapped: meta.wrapped,
            marks: meta.marks,
            command: self.screen.commands.mark(meta.command),
        })
    }

    fn link(&self, id: u16) -> Option<crate::links::Link<'_>> {
        self.screen.links.get(id)
    }

    fn size(&self) -> (u16, u16) {
        (self.screen.grid.cols(), self.screen.grid.rows())
    }

    fn snapshot(&self) -> RenderGrid {
        let g = &self.screen.grid;
        let mut cells = Vec::with_capacity(g.cols() as usize * g.rows() as usize);
        for y in 0..g.rows() {
            cells.extend(g.row(y).iter().map(RenderCell::from_cell));
        }
        RenderGrid {
            cols: g.cols(),
            rows: g.rows(),
            cells,
            cursor: self.visible_cursor(),
        }
    }

    fn snapshot_row(&self, y: u16, out: &mut Vec<RenderCell>) {
        out.clear();
        let g = &self.screen.grid;
        if y < g.rows() {
            out.extend(g.row(y).iter().map(RenderCell::from_cell));
        }
    }

    fn take_delta(&mut self) -> Option<ScreenDelta> {
        let dirty_rows: Vec<u16> = self
            .screen
            .dirty
            .iter()
            .enumerate()
            .filter(|(_, d)| **d)
            .map(|(i, _)| i as u16)
            .collect();
        if dirty_rows.is_empty() {
            return None;
        }
        self.screen.dirty.iter_mut().for_each(|d| *d = false);
        Some(ScreenDelta {
            dirty_rows,
            cursor: self.visible_cursor(),
        })
    }

    fn modes(&self) -> Modes {
        let s = &self.screen;
        Modes {
            alt_screen: s.alt,
            app_cursor: s.app_cursor,
            cursor_hidden: !s.cursor_visible,
            bracketed_paste: s.bracketed_paste,
            mouse: s.mouse,
            mouse_encoding: s.mouse_encoding,
            focus_reporting: s.focus_reporting,
            alternate_scroll: s.alt && s.alternate_scroll,
            synchronized_output: s.synchronized_output,
            kitty_flags: s.kitty_flags(),
            modify_other_keys: s.modify_other_keys,
            insert: s.insert,
            newline: s.newline,
            origin: s.origin,
            autowrap_off: !s.autowrap,
            app_keypad: s.app_keypad,
            backarrow_bs: s.backarrow_bs,
            reverse_video: s.reverse_video,
            cursor_blink: s.cursor_blink,
            cursor_shape: s.cursor_shape,
            cursor_explicit: s.cursor_explicit,
            custom_tabs: !s.tabs.is_default(),
            lr_margins: s.lr_margins(),
            reverse_wrap: s.reverse_wrap,
            reverse_wrap_ext: s.reverse_wrap_ext,
            grapheme_clusters: s.graphemes,
        }
    }

    fn encode_key(&self, ev: &KeyEvent) -> Vec<u8> {
        let s = &self.screen;
        // 当前屏开了 Kitty 键盘协议的「消歧义」或「全部按键」就按协议编码；否则是 xterm 的老办法
        //（只开了事件类型 / 备用键 / 关联文字而没开那两个时，kitty 自己也基本还是 legacy）。
        let flags = s.kitty_flags();
        if flags & (crate::keys::kitty::DISAMBIGUATE | crate::keys::kitty::ALL_KEYS) != 0 {
            return encode_kitty(ev, flags);
        }
        encode_legacy_with(
            ev,
            &LegacyModes {
                app_cursor: s.app_cursor,
                app_keypad: s.app_keypad,
                backarrow_bs: s.backarrow_bs,
                modify_other_keys: s.modify_other_keys,
            },
        )
    }

    fn encode_mouse(&mut self, ev: &crate::mouse::MouseEvent) -> Option<Vec<u8>> {
        let s = &mut self.screen;
        if s.mouse == crate::engine::MouseTracking::Off {
            s.mouse_cell = None;
            return None;
        }
        // 屏幕之外的位置夹到边上。
        let ev = crate::mouse::MouseEvent {
            x: ev.x.min(s.grid.cols() - 1),
            y: ev.y.min(s.grid.rows() - 1),
            ..*ev
        };
        // 同一格里的移动只报一次；按下、松开总是报。
        let cell = Some((ev.x, ev.y));
        let moved = s.mouse_cell != cell;
        s.mouse_cell = cell;
        if ev.kind == crate::mouse::MouseKind::Move && !moved {
            return None;
        }
        crate::mouse::encode(&ev, s.mouse, s.mouse_encoding)
    }

    fn encode_focus(&self, focused: bool) -> Option<Vec<u8>> {
        self.screen.focus_reporting.then(|| {
            if focused {
                b"\x1b[I".to_vec()
            } else {
                b"\x1b[O".to_vec()
            }
        })
    }

    fn encode_paste(&self, text: &str) -> Vec<u8> {
        encode_paste(text, self.screen.bracketed_paste)
    }
}
