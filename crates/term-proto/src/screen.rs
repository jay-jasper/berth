//! 屏幕同步的编码（docs/08 第 3.4 节的 S1b 子集）：把终端内核的一行编码成 `RowPatch`，按订阅
//! 比较出变化的行。daemon 用它发，客户端的镜像与测试用它对照。纯逻辑。

use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;

use term_core::commands::Which;
use term_core::find::Needle;
use term_core::selection::Span;
use term_core::{
    CellStyle, CellWidth, Color, CursorShape as Shape, MouseTracking, RenderCell, TermEngine,
    Terminal, Underline,
};

use crate::msg::{
    BookmarkTable, Cluster, CommandFetch, CommandInfo, CommandMark, CommandWhich, CursorShape,
    DeltaOp, FindFetch, FindHits, GridSize, HistoryFetch, HistoryRange, HistoryRows,
    ImagePlacement, ImageTable, LinkDef, OutputRange, PaletteColor, RowPatch, RowsOp, Run,
    ScreenColor, ScreenColors, ScreenCursor, ScreenDelta, ScreenSnapshot, ScreenStyle, TextData,
    TextFetch, delta_op, screen_color,
};

/// 默认样式不写（`style` 缺省即默认）。链接不在 `ScreenStyle` 里，走 `Run.link`。
fn style_to_proto(style: &CellStyle) -> Option<ScreenStyle> {
    let visual = CellStyle { link: 0, ..*style };
    if visual == CellStyle::default() {
        return None;
    }
    Some(ScreenStyle {
        fg: color(style.fg),
        bg: color(style.bg),
        bold: style.bold,
        inverse: style.inverse,
        faint: style.faint,
        italic: style.italic,
        blink: style.blink,
        hidden: style.hidden,
        strike: style.strike,
        overline: style.overline,
        underline: match style.underline {
            Underline::None => 0,
            Underline::Single => 1,
            Underline::Double => 2,
            Underline::Curly => 3,
            Underline::Dotted => 4,
            Underline::Dashed => 5,
        },
        underline_color: color(style.underline_color),
    })
}

fn color(c: Color) -> Option<ScreenColor> {
    let v = match c {
        Color::Default => return None,
        Color::Indexed(i) => screen_color::V::Indexed(u32::from(i)),
        Color::Rgb(r, g, b) => {
            screen_color::V::Rgb(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b))
        }
    };
    Some(ScreenColor { v: Some(v) })
}

fn is_blank(c: &RenderCell) -> bool {
    matches!(c.text(), "" | " ") && c.style() == CellStyle::default()
}

/// 把一行格编码成整行替换：相邻同样式的格合成一个 run，空白格写成空格，行尾默认样式的
/// 空白不写；宽字符的尾格由头格的 `cells = 2` 隐含。
pub fn encode_row(y: u16, cells: &[RenderCell]) -> RowPatch {
    let end = cells
        .iter()
        .rposition(|c| !is_blank(c))
        .map_or(0, |i| i + 1);
    let mut runs: Vec<Run> = Vec::new();
    let mut current: Option<(CellStyle, Run, bool)> = None; // (样式, run, 需要 clusters)
    for (x, cell) in cells[..end].iter().enumerate() {
        if cell.width() == CellWidth::WideTail {
            continue;
        }
        let text = match cell.text() {
            "" => " ",
            t => t,
        };
        let width = if cell.width() == CellWidth::WideHead {
            2
        } else {
            1
        };
        let style = cell.style();
        if current.as_ref().is_none_or(|(s, _, _)| *s != style) {
            if let Some((_, run, complex)) = current.take() {
                runs.push(finish(run, complex));
            }
            let run = Run {
                x: x as u32,
                style: style_to_proto(&style),
                link: u32::from(style.link),
                ..Default::default()
            };
            current = Some((style, run, false));
        }
        let (_, run, complex) = current.as_mut().expect("run started above");
        run.text.push_str(text);
        run.clusters.push(Cluster {
            bytes: text.len() as u32,
            cells: width,
        });
        *complex |= width != 1 || text.chars().count() != 1;
    }
    if let Some((_, run, complex)) = current {
        runs.push(finish(run, complex));
    }
    RowPatch {
        y: u32::from(y),
        // 调用方填：这里只看得到格子。
        wrapped: false,
        runs,
        trailing_spacer: false,
        command: None,
    }
}

fn command_mark(c: term_core::commands::CommandMark) -> CommandMark {
    CommandMark {
        id: c.id,
        exit: c.exit,
        running: c.running,
        duration_ms: c.duration_ms,
    }
}

/// 每格都是单个窄字符的 run 用 Narrow 布局（不带 clusters）。
fn finish(mut run: Run, complex: bool) -> Run {
    if !complex {
        run.clusters.clear();
    }
    run
}

/// 光标的位置、可见性、形状与闪不闪。
pub fn cursor_of(term: &Terminal) -> ScreenCursor {
    let (x, y) = term.cursor();
    let modes = term.modes();
    ScreenCursor {
        x: u32::from(x),
        y: u32::from(y),
        shape: match modes.cursor_shape {
            Shape::Block => CursorShape::Block,
            Shape::Underline => CursorShape::Underline,
            Shape::Bar => CursorShape::Bar,
        } as i32,
        visible: !modes.cursor_hidden,
        blink: modes.cursor_blink,
        explicit: modes.cursor_explicit,
    }
}

/// 这些行里用到的、这个订阅还没收到过的超链接（每个只列一次，按编号排序）。
///
/// `sent` 记着发过的：编号 → 内容的指纹。发过且内容没变的不再发——否则程序每帧动一下带链接的行，
/// 就能让每一帧都带上屏幕上所有链接的全文（一条能有 2 KiB）。编号被内核回收后给了别的链接时
/// 指纹不同，会重发。
fn links_of(
    term: &Terminal,
    rows: &[RowPatch],
    sent: &mut HashMap<u32, u64>,
    keys: &RandomState,
) -> Vec<LinkDef> {
    let mut ids: Vec<u32> = rows
        .iter()
        .flat_map(|row| row.runs.iter().map(|run| run.link))
        .filter(|id| *id != 0)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.into_iter()
        .filter_map(|id| {
            let link = term.link(u16::try_from(id).ok()?)?;
            // 指纹的密钥每个订阅随机：程序没法事先凑出两个指纹相同的地址来让窗口留着旧的。
            let print = keys.hash_one((link.uri, link.id));
            if sent.insert(id, print) == Some(print) {
                return None;
            }
            Some(LinkDef {
                id,
                uri: link.uri.to_string(),
                name: link.id.to_string(),
            })
        })
        .collect()
}

/// 屏幕上的图片。
fn images_of(term: &Terminal) -> ImageTable {
    ImageTable {
        placements: term.images().into_iter().map(placement).collect(),
    }
}

fn placement(p: term_core::graphics::ImagePlacement) -> ImagePlacement {
    let [source_x, source_y, source_width, source_height] = p.source;
    ImagePlacement {
        handle: p.handle,
        col: u32::from(p.col),
        row: p.row,
        x: p.x,
        y: p.y,
        width: p.width,
        height: p.height,
        source_x,
        source_y,
        source_width,
        source_height,
        z: p.z,
    }
}

/// 一次最多给多少行历史。
const MAX_HISTORY_ROWS: u64 = 512;
/// 一次最多看多少格：宽终端上几百行的编码要好几毫秒，daemon 只有一个线程管状态。
const MAX_HISTORY_CELLS: u64 = 64 * 1024;
/// 一次最多给多少字节，行与链接合计（每格都换颜色、换链接的行一行就很大）。至少给一行。
const MAX_HISTORY_BYTES: usize = 1024 * 1024;

/// 选区文本最多多少字节。
pub const MAX_SELECTION_BYTES: usize = 8 * 1024 * 1024;

/// 答一个 `TextFetch`。
pub fn selection_text(pane: &str, term: &Terminal, fetch: &TextFetch) -> TextData {
    let col = |v: u32| u16::try_from(v).unwrap_or(u16::MAX);
    let span = Span {
        start: (fetch.start_row, col(fetch.start_col)),
        end: (fetch.end_row, col(fetch.end_col)),
        block: fetch.block,
    };
    let (text, truncated) = if fetch.epoch == term.history_range().epoch {
        term.selection_text(span, MAX_SELECTION_BYTES)
    } else {
        Default::default()
    };
    TextData {
        pane: pane.to_string(),
        text,
        truncated,
    }
}

/// 一条答复最多多少处。
const MAX_HITS: usize = 10_000;

/// 答一个 `FindFetch`。
pub fn find_hits(pane: &str, term: &Terminal, fetch: &FindFetch) -> FindHits {
    let epoch = term.history_range().epoch;
    let mut out = FindHits {
        pane: pane.to_string(),
        id: fetch.id,
        epoch,
        from: fetch.end,
        hits: Vec::new(),
        error: String::new(),
    };
    if fetch.epoch != epoch {
        return out;
    }
    let needle = match fetch.regex {
        true => regex_needle(&fetch.text, fetch.match_case),
        false => Needle::new(&fetch.text, fetch.match_case).map(Ok),
    };
    let needle = match needle {
        Some(Ok(n)) => n,
        bad => {
            out.from = fetch.first;
            out.error = bad.and_then(Result::err).unwrap_or_default();
            return out;
        }
    };
    let (hits, from) = term.find(&needle, fetch.first, fetch.end, MAX_HITS);
    out.from = from;
    out.hits = hits
        .into_iter()
        .map(|(start, end)| OutputRange {
            start_row: start.0,
            start_col: u32::from(start.1),
            end_row: end.0,
            end_col: u32::from(end.1),
        })
        .collect();
    out
}

/// 正则编译出来最多多大。
const MAX_REGEX: usize = 1 << 20;

/// 空的、太长的是 None；写错了、太大的给出原因（英文的，引擎说的）。
fn regex_needle(text: &str, match_case: bool) -> Option<Result<Needle, String>> {
    if text.is_empty() || text.len() > term_core::find::MAX_NEEDLE {
        return None;
    }
    let built = regex::RegexBuilder::new(text)
        .case_insensitive(!match_case)
        .size_limit(MAX_REGEX)
        .dfa_size_limit(MAX_REGEX)
        .build();
    Some(match built {
        Ok(re) => Ok(Needle::custom(move |hay, from| {
            Some(re.find_at(hay, from)?.range())
        })),
        // 多行的说明里最后一行是原因，前面是画出来的位置。
        Err(e) => {
            let e = e.to_string();
            let last = e.lines().last().unwrap_or_default();
            Err(last.trim_start_matches("error: ").to_string())
        }
    })
}

/// 答一个 `CommandFetch`。
pub fn command_info(pane: &str, term: &Terminal, fetch: &CommandFetch) -> CommandInfo {
    let epoch = term.history_range().epoch;
    let mut out = CommandInfo {
        pane: pane.to_string(),
        epoch,
        ..Default::default()
    };
    if fetch.epoch != epoch {
        return out;
    }
    let which = match CommandWhich::try_from(fetch.which) {
        Ok(CommandWhich::Above) => Which::Above(fetch.row),
        Ok(CommandWhich::Below) => Which::Below(fetch.row),
        Ok(CommandWhich::At) => Which::At(fetch.row),
        Ok(CommandWhich::Last) => Which::Last,
        Err(_) => return out,
    };
    if let Some(c) = term.find_command(which) {
        out.mark = Some(CommandMark {
            id: c.id,
            exit: c.exit,
            running: c.running,
            duration_ms: None,
        });
        out.row = c.row;
        out.text = c.text;
        out.output = c.output.map(|(start, end)| OutputRange {
            start_row: start.0,
            start_col: u32::from(start.1),
            end_row: end.0,
            end_col: u32::from(end.1),
        });
    }
    out
}

/// 答一个 `HistoryFetch`。
pub fn history_rows(pane: &str, term: &Terminal, fetch: &HistoryFetch) -> HistoryRows {
    // 用存着的范围：程序刚好闪了一下备用屏也照答，不然窗口得等下一帧才会再问。
    let range = term.stored_history();
    let from = fetch.from.max(range.first);
    let mut out = HistoryRows {
        pane: pane.to_string(),
        epoch: range.epoch,
        from,
        ..Default::default()
    };
    if fetch.epoch != range.epoch {
        return out;
    }
    let end = fetch
        .from
        .saturating_add(u64::from(fetch.count).min(MAX_HISTORY_ROWS))
        .min(range.end)
        .min(from.saturating_add((MAX_HISTORY_CELLS / u64::from(term.size().0)).max(1)));
    let mut bytes = 0;
    let (mut sent, keys) = (HashMap::new(), RandomState::new());
    let most = (MAX_HISTORY_CELLS / u64::from(term.size().0)).clamp(1, MAX_HISTORY_ROWS) as usize;
    let some = fetch.only.iter().copied();
    let some = some.filter(|at| (from..range.end).contains(at)).take(most);
    let rows: Vec<u64> = match fetch.only.is_empty() {
        true => (from..end).collect(),
        false => some.collect(),
    };
    for at in rows {
        let Some(row) = term.history_row((at - range.first) as usize) else {
            break;
        };
        let mut patch = encode_row(0, &row.cells);
        patch.y = u32::try_from(at - from).unwrap_or(u32::MAX);
        patch.wrapped = row.wrapped;
        patch.command = row.command.map(command_mark);
        let links = links_of(term, std::slice::from_ref(&patch), &mut sent, &keys);
        bytes += prost::Message::encoded_len(&patch)
            + links.iter().map(prost::Message::encoded_len).sum::<usize>();
        if bytes > MAX_HISTORY_BYTES && !out.rows.is_empty() {
            break;
        }
        out.rows.push(patch);
        out.links.extend(links);
    }
    if !fetch.only.is_empty() {
        return out;
    }
    let given = from..from + out.rows.len() as u64;
    out.images = term
        .history_images(given)
        .into_iter()
        .map(placement)
        .collect();
    out
}

/// 程序改过的颜色（OSC 4 / 10–12）。
fn colors_of(term: &Terminal) -> ScreenColors {
    let palette = term.colors();
    let rgb = |(r, g, b): (u8, u8, u8)| u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b);
    ScreenColors {
        fg: palette.foreground().map(rgb),
        bg: palette.background().map(rgb),
        cursor: palette.cursor().map(rgb),
        palette: (0..=u8::MAX)
            .filter_map(|n| {
                Some(PaletteColor {
                    index: u32::from(n),
                    rgb: rgb(palette.indexed(n)?),
                })
            })
            .collect(),
        cleared: Vec::new(),
    }
}

/// `before` → `now` 之间变了的项：新设的 / 改了值的照写，还原了的记进 `cleared`。
/// 一帧里的输出因此与程序这一帧改了多少成正比，而不是每改一项就把整张表（两百多项）重发一遍。
fn colors_diff(before: &ScreenColors, now: &ScreenColors) -> ScreenColors {
    let mut diff = ScreenColors::default();
    for (code, was, is, slot) in [
        (256, before.fg, now.fg, &mut diff.fg),
        (257, before.bg, now.bg, &mut diff.bg),
        (258, before.cursor, now.cursor, &mut diff.cursor),
    ] {
        match is {
            Some(_) if is != was => *slot = is,
            None if was.is_some() => diff.cleared.push(code),
            _ => {}
        }
    }
    // 两边都按编号升序：归并着比。
    let (mut old, mut new) = (
        before.palette.iter().peekable(),
        now.palette.iter().peekable(),
    );
    loop {
        match (old.peek(), new.peek()) {
            (Some(o), Some(n)) if o.index == n.index => {
                if o.rgb != n.rgb {
                    diff.palette.push(**n);
                }
                old.next();
                new.next();
            }
            (Some(o), Some(n)) if o.index < n.index => {
                diff.cleared.push(o.index);
                old.next();
            }
            (Some(o), None) => {
                diff.cleared.push(o.index);
                old.next();
            }
            (_, Some(n)) => {
                diff.palette.push(**n);
                new.next();
            }
            (None, None) => break,
        }
    }
    diff
}

/// 每一帧都带的整屏状态；有一样变了就要发一帧。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Flags {
    reverse_video: bool,
    mouse: u32,
    key_release: bool,
    alternate_scroll: bool,
    bracketed_paste: bool,
    alt_screen: bool,
    history: HistoryRange,
}

/// 一个订阅（客户端 × pane）记住的状态：下一帧的 seq、上次发出去的屏幕。
#[derive(Debug)]
pub struct Subscription {
    /// 下一帧的 seq：单调递增、永不回退。
    pub seq: u64,
    /// 连接队列满过：停发增量，追上后补快照（规格 5.3）。
    pub lagging: bool,
    rows: Vec<RowPatch>,
    cursor: Option<ScreenCursor>,
    size: Option<(u16, u16)>,
    /// 上一帧的整屏状态（见 `next_update`）。
    flags: Flags,
    /// 上一帧时程序改过的颜色。
    colors: ScreenColors,
    /// 上一帧时屏幕上的图片。
    images: ImageTable,
    /// 上一帧时有书签的行。
    bookmarks: Vec<u64>,
    /// 这个订阅收到过的超链接：编号 → 内容的指纹（快照时重来）。
    links_sent: HashMap<u32, u64>,
    /// 算指纹用的密钥（每个订阅随机）。
    link_keys: RandomState,
    need_snapshot: bool,
    /// 上一帧时一共结束过多少条命令。
    finished: u64,
}

impl Default for Subscription {
    fn default() -> Self {
        Subscription::new()
    }
}

impl Subscription {
    pub fn new() -> Subscription {
        Subscription {
            seq: 0,
            lagging: false,
            rows: Vec::new(),
            cursor: None,
            size: None,
            flags: Flags::default(),
            colors: ScreenColors::default(),
            images: ImageTable::default(),
            bookmarks: Vec::new(),
            links_sent: HashMap::new(),
            link_keys: RandomState::new(),
            need_snapshot: true,
            finished: 0,
        }
    }

    /// 下一帧发快照（重复订阅、落后后恢复）。
    pub fn force_snapshot(&mut self) {
        self.need_snapshot = true;
    }
}

/// 上一帧之后滚进历史的行，哪些和上一帧发出去的样子不一样了。
fn changed_history(term: &Terminal, sub: &Subscription, now: HistoryRange) -> Vec<u64> {
    let before = sub.flags.history;
    if before.epoch != now.epoch {
        return Vec::new();
    }
    (before.end..now.end)
        .zip(&sub.rows)
        .filter(|(at, sent)| {
            let row = at
                .checked_sub(now.first)
                .and_then(|i| term.history_row(i as usize));
            // 已经淘汰的：无从比较，当作变了。
            row.is_none_or(|r| encode_row(0, &r.cells).runs != sent.runs)
        })
        .map(|(at, _)| at)
        .collect()
}

pub enum Update {
    Snapshot(ScreenSnapshot),
    Delta(ScreenDelta),
}

/// 一帧的整屏状态：每次刷新编码一次，所有订阅共用（各订阅只和自己上次发的比）。
#[derive(Clone)]
pub struct FrameState {
    cols: u16,
    rows: u16,
    current: Vec<RowPatch>,
    cursor: ScreenCursor,
    flags: Flags,
    colors: ScreenColors,
    images: ImageTable,
    bookmarks: Vec<u64>,
}

fn encode_one(term: &Terminal, y: u16, cells: &mut Vec<term_core::RenderCell>) -> RowPatch {
    term.snapshot_row(y, cells);
    RowPatch {
        wrapped: term.row_wrapped(y),
        command: term.row_command(y).map(command_mark),
        ..encode_row(y, cells)
    }
}

/// 编码终端现在的整屏状态（每一行、光标、模式、颜色、图片、书签）。
pub fn frame_state(term: &Terminal) -> FrameState {
    let (_, rows) = term.size();
    let mut cells = Vec::new();
    let current: Vec<RowPatch> = (0..rows).map(|y| encode_one(term, y, &mut cells)).collect();
    state_with_rows(term, current)
}

/// 同 `frame_state`，但只重编码 `dirty` 里的行，其余沿用 `prev` 的。尺寸、历史的起止、主屏 / 备用屏
/// 任何一样变了（整屏都挪了位置）就整屏重编码。`dirty`：终端从上次起标过脏的行（`take_delta`）。
pub fn frame_state_reusing(term: &Terminal, prev: &FrameState, dirty: &[u16]) -> FrameState {
    let (cols, rows) = term.size();
    let range = term.history_range();
    let moved = (prev.cols, prev.rows) != (cols, rows)
        || prev.flags.history.end != range.end
        || prev.flags.history.epoch != range.epoch
        || prev.flags.alt_screen != term.modes().alt_screen;
    if moved {
        return frame_state(term);
    }
    let mut current = prev.current.clone();
    let mut cells = Vec::new();
    for &y in dirty.iter().filter(|y| **y < rows) {
        current[usize::from(y)] = encode_one(term, y, &mut cells);
    }
    state_with_rows(term, current)
}

/// 行以外的整屏状态（光标、模式、颜色、图片、书签：都便宜，每次现算）。
fn state_with_rows(term: &Terminal, current: Vec<RowPatch>) -> FrameState {
    let (cols, rows) = term.size();
    let modes = term.modes();
    let mouse = match modes.mouse {
        MouseTracking::Off => 0,
        MouseTracking::Normal => 1,
        MouseTracking::Button => 2,
        MouseTracking::Any => 3,
    };
    let range = term.history_range();
    let flags = Flags {
        reverse_video: modes.reverse_video,
        mouse,
        // Kitty 键盘协议的「上报事件类型」（标志 2）：程序要松开事件。
        key_release: modes.kitty_flags & 2 != 0,
        alternate_scroll: modes.alternate_scroll,
        bracketed_paste: modes.bracketed_paste,
        alt_screen: modes.alt_screen,
        history: HistoryRange {
            first: range.first,
            end: range.end,
            epoch: range.epoch,
        },
    };
    FrameState {
        cols,
        rows,
        current,
        cursor: cursor_of(term),
        flags,
        colors: colors_of(term),
        images: images_of(term),
        bookmarks: term.bookmarks(),
    }
}

/// 这个订阅的下一帧：需要快照（新订阅、`force_snapshot`、尺寸变了）时是快照；否则只含变了的
/// 行与光标的增量；什么都没变是 `None`。返回 `Some` 时 seq 加 1 并记下发出的内容。
pub fn next_update(pane: &str, term: &Terminal, sub: &mut Subscription) -> Option<Update> {
    next_update_with(pane, term, &frame_state(term), sub)
}

/// 同 `next_update`，用已经编码好的整屏状态（几个订阅共用一次编码）。
pub fn next_update_with(
    pane: &str,
    term: &Terminal,
    state: &FrameState,
    sub: &mut Subscription,
) -> Option<Update> {
    let (cols, rows) = (state.cols, state.rows);
    let current = &state.current;
    let cursor = state.cursor.clone();
    let flags = state.flags;
    let Flags {
        reverse_video,
        mouse,
        key_release,
        alternate_scroll,
        bracketed_paste,
        alt_screen,
        history,
    } = flags;
    let colors = state.colors.clone();
    let images = state.images.clone();
    let bookmarks = state.bookmarks.clone();
    let size = Some(GridSize {
        cols: u32::from(cols),
        rows: u32::from(rows),
    });
    let update = if sub.need_snapshot || sub.size != Some((cols, rows)) {
        // 快照是完整的：对方的链接表整个换掉，这边记的「发过的」也重来。
        sub.links_sent.clear();
        Update::Snapshot(ScreenSnapshot {
            pane: pane.to_string(),
            seq: sub.seq,
            size,
            links: links_of(term, current, &mut sub.links_sent, &sub.link_keys),
            rows: current.clone(),
            cursor: Some(cursor.clone()),
            reverse_video,
            mouse,
            key_release,
            colors: (colors != ScreenColors::default()).then(|| colors.clone()),
            images: (!images.placements.is_empty()).then(|| images.clone()),
            bookmarks: bookmarks.clone(),
            history: Some(history),
            alternate_scroll,
            bracketed_paste,
            alt_screen,
        })
    } else {
        let changed: Vec<RowPatch> = current
            .iter()
            .zip(&sub.rows)
            .filter(|(now, before)| now != before)
            .map(|(now, _)| now.clone())
            .collect();
        let links = links_of(term, &changed, &mut sub.links_sent, &sub.link_keys);
        let recolored = sub.colors != colors;
        let moved = sub.images != images;
        let marked = sub.bookmarks != bookmarks;
        let mut ops = Vec::new();
        if !changed.is_empty() {
            ops.push(DeltaOp {
                op: Some(delta_op::Op::Rows(RowsOp { rows: changed })),
            });
        }
        if sub.cursor.as_ref() != Some(&cursor) {
            ops.push(DeltaOp {
                op: Some(delta_op::Op::Cursor(cursor.clone())),
            });
        }
        let changed_history = changed_history(term, sub, history);
        if ops.is_empty()
            && sub.finished == term.finished_commands()
            && sub.flags == flags
            && !recolored
            && !moved
            && !marked
        {
            return None;
        }
        Update::Delta(ScreenDelta {
            pane: pane.to_string(),
            seq: sub.seq,
            size,
            links,
            ops,
            reverse_video,
            mouse,
            key_release,
            colors: recolored.then(|| colors_diff(&sub.colors, &colors)),
            images: moved.then(|| images.clone()),
            bookmarks: marked.then(|| BookmarkTable {
                rows: bookmarks.clone(),
            }),
            history: Some(history),
            alternate_scroll,
            bracketed_paste,
            alt_screen,
            changed_history,
            finished: term
                .finished_since(sub.finished)
                .into_iter()
                .map(command_mark)
                .collect(),
        })
    };
    sub.seq += 1;
    sub.rows = current.clone();
    sub.cursor = Some(cursor);
    sub.flags = flags;
    sub.colors = colors;
    sub.images = images;
    sub.bookmarks = bookmarks;
    sub.size = Some((cols, rows));
    sub.need_snapshot = false;
    sub.finished = term.finished_commands();
    Some(update)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msg::{RowPatch, ScreenDelta, delta_op, screen_color};
    use term_core::{TermEngine, Terminal};

    fn encode(bytes: &[u8], y: u16) -> RowPatch {
        let mut t = Terminal::new(20, 3);
        t.feed(bytes, &mut Vec::new());
        let mut cells = Vec::new();
        t.snapshot_row(y, &mut cells);
        encode_row(y, &cells)
    }

    fn rows_of(d: &ScreenDelta) -> Vec<RowPatch> {
        d.ops
            .iter()
            .filter_map(|op| match &op.op {
                Some(delta_op::Op::Rows(r)) => Some(r.rows.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    #[test]
    fn the_cursor_says_whether_its_style_was_set_explicitly() {
        let cursor = |s: &[u8]| {
            let mut t = Terminal::new(20, 3);
            t.feed(s, &mut Vec::new());
            cursor_of(&t)
        };
        assert!(!cursor(b"").explicit && !cursor(b"\x1b[0 q").explicit);
        let c = cursor(b"\x1b[1 q");
        assert!(c.explicit && c.blink && c.shape == CursorShape::Block as i32);
    }

    #[test]
    fn encode_row_merges_same_style_and_trims_trailing_blanks() {
        // "ab" 默认样式 + "cd" 红色，之后全是空白
        let row = encode(b"ab\x1b[31mcd\x1b[0m", 0);
        assert_eq!(row.runs.len(), 2);
        assert_eq!((row.runs[0].x, row.runs[0].text.as_str()), (0, "ab"));
        assert_eq!((row.runs[1].x, row.runs[1].text.as_str()), (2, "cd"));
        assert_eq!(
            row.runs[1].style.as_ref().unwrap().fg.as_ref().unwrap().v,
            Some(screen_color::V::Indexed(1))
        );
        assert!(row.runs.iter().all(|r| r.clusters.is_empty()));
    }

    #[test]
    fn encode_row_uses_clusters_for_wide_and_combining() {
        let row = encode("中a e\u{301}".as_bytes(), 0);
        let run = &row.runs[0];
        assert_eq!(run.text, "中a e\u{301}");
        let cl: Vec<(u32, u32)> = run.clusters.iter().map(|c| (c.bytes, c.cells)).collect();
        assert_eq!(cl, vec![(3, 2), (1, 1), (1, 1), (3, 1)]);
    }

    #[test]
    fn first_update_is_snapshot_then_only_changed_rows() {
        let mut t = Terminal::new(20, 3);
        let mut sub = Subscription::new();
        t.feed(b"one\r\ntwo", &mut Vec::new());
        assert!(
            matches!(next_update("p", &t, &mut sub), Some(Update::Snapshot(s)) if s.seq == 0 && s.rows.len() == 3)
        );
        assert!(next_update("p", &t, &mut sub).is_none());
        t.feed(b"!", &mut Vec::new());
        let Some(Update::Delta(d)) = next_update("p", &t, &mut sub) else {
            panic!("expected a delta")
        };
        assert_eq!(d.seq, 1);
        let ys: Vec<u32> = rows_of(&d).iter().map(|r| r.y).collect();
        assert_eq!(ys, vec![1]);
    }

    /// 几个订阅共用一次编码的整屏状态（`frame_state`）：各自拿到的帧和各自编码时一样。
    #[test]
    fn subscribers_share_one_encoded_state() {
        let mut t = Terminal::new(20, 3);
        let (mut a, mut b) = (Subscription::new(), Subscription::new());
        t.feed(b"one\r\ntwo", &mut Vec::new());
        next_update("p", &t, &mut a);
        t.feed(b"!", &mut Vec::new());
        let state = frame_state(&t);
        let Some(Update::Delta(da)) = next_update_with("p", &t, &state, &mut a) else {
            panic!("delta for the old subscriber")
        };
        assert_eq!(
            rows_of(&da).iter().map(|r| r.y).collect::<Vec<_>>(),
            vec![1]
        );
        assert!(
            matches!(next_update_with("p", &t, &state, &mut b), Some(Update::Snapshot(s)) if s.rows.len() == 3),
            "a new subscriber gets a snapshot from the same state"
        );
    }

    /// 只重编码变了的行（`frame_state_reusing`）和整屏重编码得到的一样：滚屏、清屏、光标乱跳、
    /// 宽字符、命令标记、改标题都试一遍。
    #[test]
    fn reusing_rows_matches_a_full_encode() {
        let mut t = Terminal::new(24, 6);
        let steps: [&[u8]; 12] = [
            b"hello\r\nworld",
            b"\x1b[3;5Hmid",
            b"\x1b]133;A\x07$ ls\x1b]133;C\x07\r\n",
            b"a\r\nb\r\nc\r\nd\r\ne\r\nf\r\ng\r\n",
            "中文宽字符 ok".as_bytes(),
            b"\x1b[2J\x1b[H",
            b"\x1b[1;31mred\x1b[0m plain",
            b"\x1b]133;D;1\x07\r\n",
            b"\x1b[?1049hALT",
            b"\x1b[?1049l",
            b"\x1b[6;20Hedge-of-screen-wrap-here",
            b"\x1b[1L\x1b[2M",
        ];
        let mut prev = frame_state(&t);
        let _ = t.take_delta();
        for step in steps {
            t.feed(step, &mut Vec::new());
            let dirty = t.take_delta().map(|d| d.dirty_rows).unwrap_or_default();
            let reused = frame_state_reusing(&t, &prev, &dirty);
            let full = frame_state(&t);
            assert_eq!(
                reused.current,
                full.current,
                "after {:?}",
                String::from_utf8_lossy(step)
            );
            prev = reused;
        }
    }

    #[test]
    fn diff_reports_every_changed_row_after_clear() {
        let mut t = Terminal::new(10, 3);
        let mut sub = Subscription::new();
        t.feed(b"a\r\nb\r\nc", &mut Vec::new());
        next_update("p", &t, &mut sub);
        t.feed(b"\x1b[2J", &mut Vec::new());
        let Some(Update::Delta(d)) = next_update("p", &t, &mut sub) else {
            panic!("expected a delta")
        };
        assert_eq!(rows_of(&d).len(), 3);
    }

    #[test]
    fn resize_and_force_produce_snapshots_with_increasing_seq() {
        let mut t = Terminal::new(10, 3);
        let mut sub = Subscription::new();
        next_update("p", &t, &mut sub); // seq 0
        t.resize(12, 4);
        assert!(matches!(next_update("p", &t, &mut sub), Some(Update::Snapshot(s)) if s.seq == 1));
        sub.force_snapshot();
        assert!(matches!(next_update("p", &t, &mut sub), Some(Update::Snapshot(s)) if s.seq == 2));
    }

    /// 行很小、链接很大：链接也算进一次给多少的上限里。
    #[test]
    fn a_history_reply_counts_its_links() {
        let mut t = Terminal::new(100, 4);
        for row in 0..40 {
            let mut s = String::new();
            for x in 0..80 {
                let pad = "u".repeat(2000);
                s += &format!("\x1b]8;;http://h/{row}/{x}/{pad}\x1b\\x");
            }
            t.feed((s + "\x1b]8;;\x1b\\\r\n").as_bytes(), &mut Vec::new());
        }
        let ask = |from, count| {
            let epoch = t.stored_history().epoch;
            let pane = "p".to_string();
            history_rows(
                "p",
                &t,
                &HistoryFetch {
                    pane,
                    epoch,
                    from,
                    count,
                    ..Default::default()
                },
            )
        };
        let got = ask(0, 512);
        assert!(!got.rows.is_empty() && got.rows.len() < 20);
        assert!(prost::Message::encoded_len(&got) < 2 * MAX_HISTORY_BYTES);
        // 每一行用到的链接都在。
        let known: Vec<u32> = got.links.iter().map(|l| l.id).collect();
        let used = got.rows.iter().flat_map(|r| r.runs.iter().map(|r| r.link));
        assert!(used.filter(|id| *id != 0).all(|id| known.contains(&id)));
        // 闪进备用屏时照答。
        t.feed(b"\x1b[?1049h", &mut Vec::new());
        let epoch = t.stored_history().epoch;
        let pane = "p".to_string();
        let f = HistoryFetch {
            pane,
            epoch,
            from: 0,
            count: 1,
            ..Default::default()
        };
        assert_eq!(history_rows("p", &t, &f).rows.len(), 1);
    }

    fn ask(t: &Terminal, text: &str, match_case: bool) -> FindHits {
        let fetch = FindFetch {
            epoch: t.history_range().epoch,
            text: text.into(),
            match_case,
            regex: true,
            end: u64::MAX,
            ..Default::default()
        };
        find_hits("p", t, &fetch)
    }

    #[test]
    fn regex_finds_across_folded_rows_and_wide_cells() {
        let mut t = Terminal::new(10, 4);
        t.feed(
            "error: 编译失败 now\r\nWARNING x\r\nok\r\nlast error\r\n".as_bytes(),
            &mut Vec::new(),
        );
        let at = |h: &FindHits| -> Vec<(u64, u32, u64, u32)> {
            let mut v: Vec<_> = h
                .hits
                .iter()
                .map(|h| (h.start_row, h.start_col, h.end_row, h.end_col))
                .collect();
            v.sort_unstable();
            v
        };
        let got = ask(&t, "error|warning", false);
        assert_eq!(got.error, "");
        assert_eq!(at(&got), [(0, 0, 0, 5), (2, 0, 2, 7), (4, 5, 4, 10)]);
        assert_eq!(at(&ask(&t, "error|warning", true)).len(), 2);
        // 「编译失败」折在第一、二行之间；行首行尾按整段逻辑行算。
        assert_eq!(at(&ask(&t, "编.*失败", true)), [(0, 7, 1, 6)]);
        assert_eq!(at(&ask(&t, "^ok$", true)), [(3, 0, 3, 2)]);
        // 空的匹配不算，也不会转圈。
        assert!(ask(&t, "x*", true).hits.len() == 1);
        assert!(ask(&t, "z*", true).hits.is_empty());
    }

    #[test]
    fn a_bad_regex_says_why() {
        let t = Terminal::new(10, 4);
        for bad in ["(", "[a", "(\\w{200}){200}"] {
            let got = ask(&t, bad, true);
            assert!(got.hits.is_empty() && !got.error.is_empty(), "{bad}");
            assert!(!got.error.contains('\n'), "{}", got.error);
            assert_eq!(got.from, 0, "nothing left to ask for");
        }
    }

    #[test]
    fn only_the_rows_asked_for_come_back() {
        let mut t = Terminal::new(10, 4);
        for i in 0..100 {
            t.feed(format!("line {i}\r\n").as_bytes(), &mut Vec::new());
        }
        let r = t.stored_history();
        let fetch = HistoryFetch {
            pane: "p".into(),
            epoch: r.epoch,
            from: 3,
            count: 1,
            only: vec![3, 40, 90, 5000],
        };
        let got = history_rows("p", &t, &fetch);
        assert_eq!(got.from, 3);
        let ys: Vec<u32> = got.rows.iter().map(|r| r.y).collect();
        assert_eq!(ys, [0, 37, 87]);
        assert!(got.rows[1].runs[0].text.starts_with("line 40"));
    }
}
