//! 网格 → 实例（纯函数，不需要 GPU 就能测试）。先全部背景矩形（含光标块），再全部字形矩形。

use term_core::width::{is_wide, is_zero_width};
use term_core::{CellWidth, Color, CursorShape, RenderGrid, Underline};

use crate::font::{CellMetrics, FontStyle};
use crate::palette::{Theme, resolve};

pub const KIND_SOLID: u32 = 0;
pub const KIND_GRAY: u32 = 1;
pub const KIND_COLOR: u32 = 2;
/// 圆角矩形：圆角半径（像素）放在种类的高 16 位（卡片样式的命令块）。
pub const KIND_ROUNDED: u32 = 3;
/// 种类上的标志位：斜体（着色器把矩形切成平行四边形；字体没有斜体变体也能画）。
pub const KIND_ITALIC: u32 = 0x100;

/// 网格之外的画法：光标的形状、整屏反显（`?5`）、选区。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Decor {
    pub cursor: CursorShape,
    pub reverse_video: bool,
    /// 选中的格：(行, 从第几格, 到第几格)，按行排好，一行最多一段。
    pub selection: Vec<[u16; 3]>,
    /// 鼠标底下的链接：加下划线。格式同上。
    pub link: Vec<[u16; 3]>,
    /// 失败的命令的提示符在哪几行：左缘画一条红的，不占列。
    pub failed: Vec<u16>,
    /// 有书签的行：左缘再画一条蓝的，挨着上面两条的右边。
    pub bookmarks: Vec<u16>,
    /// 跳到的那条命令的提示符在哪一行：左缘画一条主题色的。也失败了时两条并排。
    pub current: Option<u16>,
    /// 查找命中的格子 `[行, 起, 止)`，按行排；同一行可以有几段。
    pub found: Vec<[u16; 3]>,
    /// 查找的现在这一处：前景与背景对调。
    pub found_now: Vec<[u16; 3]>,
    /// 分屏里没有焦点的一栏：整个画面压暗一点。
    pub dimmed: bool,
    /// 命令块（终端像 Mac 的 spec B7）：块之间一条细线，失败的左边一道红、在跑的一道光标色，选中的一块淡淡的底色。
    pub blocks: Vec<BlockDecor>,
    /// 翻上去了：右下角画「回到底部」。
    pub jump: bool,
}

/// 画面上的一个命令块：第 `top` 行到第 `end` 行之前。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BlockDecor {
    pub top: u16,
    pub end: u16,
    pub failed: bool,
    pub running: bool,
    /// 接着画面上面的输出：顶上不画分隔线。
    pub continues: bool,
    /// 选中的那一块。
    pub current: bool,
    /// 失败时的退出码：画在提示符那一行的最右边（那里空着才画）。
    pub exit: Option<i32>,
    /// 跑了多久（毫秒）：一秒以上、或失败了，和退出码一起写在最右边。
    pub duration_ms: Option<u64>,
    /// 块的外观（界面重做 spec §5.2 blocks.style）。
    pub look: BlockLook,
    /// 成功的块的用时总是写（否则悬停那一块才写）。
    pub meta_always: bool,
    /// 鼠标在这一块上。
    pub hovered: bool,
    /// agent 写的命令（`#` 让 agent 写、原样执行的）：提示符那一行右边一个 ✦。
    pub agent: bool,
    /// 卡片样式的圆角（点；画的时候按行高换成像素）。
    pub radius: u16,
    /// 画「↻ ⋯」（重跑、更多）：悬停或选中的块。
    pub actions: bool,
}

/// 命令块的外观。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlockLook {
    /// 左边条（失败红、在跑光标色、其余淡）+ 块间线。
    #[default]
    Edge,
    /// 每块垫一层底 + 块间线。
    Card,
    /// 只有块间线。
    Line,
}

/// 块头那一行最右边的字：agent 标记、失败的退出码、用时（一秒以上），悬停时再接「↻ ⋯」。
pub fn block_label(b: &BlockDecor) -> Option<String> {
    let code = b.exit.filter(|_| b.failed).map(|c| format!("✕ {c}"));
    // 成功的用时：悬停那一块、或设了常驻才写；失败的总是写。
    let show_meta = b.failed || b.meta_always || b.hovered;
    let took = b
        .duration_ms
        .filter(|ms| show_meta && (*ms >= 1000 || b.failed))
        .map(duration_label);
    let label = match (code, took) {
        (Some(c), Some(t)) => Some(format!("{c} · {t}")),
        (c, t) => c.or(t),
    };
    let label = match (b.agent, label) {
        (true, Some(l)) => Some(format!("✦ {l}")),
        (true, None) => Some("✦".to_string()),
        (false, l) => l,
    };
    match (b.actions, label) {
        (true, Some(l)) => Some(format!("{l} ↻ ⋯")),
        (true, None) => Some("↻ ⋯".to_string()),
        (false, l) => l,
    }
}

/// 标签（含「↻ ⋯」，共 `len` 个字）画在 `cols` 列宽的最右边（留 1 列）时，↻ 和 ⋯ 各在哪一列；放不下 = None。
pub fn block_actions_cols(cols: u16, len: u16) -> Option<(u16, u16)> {
    let from = cols.checked_sub(len + 1).filter(|f| *f > 0)?;
    Some((from + len - 3, from + len - 1))
}

/// 「回到底部」在哪：(左边那一格的列, 行)。两格宽，离右边 2 格、离底 1 行；画布太小就不画。
pub fn jump_cells(cols: u16, rows: u16) -> Option<(u16, u16)> {
    (cols >= 6 && rows >= 3).then(|| (cols - 4, rows - 2))
}

/// 「左边条」的颜色：失败红、在跑光标色；完成的很淡，悬停时深一点（照 AgentTerm）。
pub fn edge_bar_color(theme: &Theme, failed: bool, running: bool, hovered: bool) -> [u8; 4] {
    match (failed, running, hovered) {
        (true, _, _) => theme.ansi[9],
        (_, true, _) => theme.cursor,
        (_, _, true) => toward(theme.bg, theme.fg, 0.22),
        _ => toward(theme.bg, theme.fg, 0.08),
    }
}

/// 用时的写法：`850ms`、`3.2s`、`2m 5s`、`1h 3m`。
pub fn duration_label(ms: u64) -> String {
    match ms {
        0..=999 => format!("{ms}ms"),
        1000..=59_999 => format!("{:.1}s", ms as f64 / 1000.0),
        60_000..=3_599_999 => format!("{}m {}s", ms / 60_000, ms % 60_000 / 1000),
        _ => format!("{}h {}m", ms / 3_600_000, ms % 3_600_000 / 60_000),
    }
}

/// `a` 往 `b` 靠 `k`（0–1）。
pub fn toward(a: [u8; 4], b: [u8; 4], k: f32) -> [u8; 4] {
    let mix = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * k).round() as u8;
    [mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2]), 255]
}

/// 淡色（SGR 2）：前景往背景靠一半。
fn faint(fg: [u8; 4], bg: [u8; 4]) -> [u8; 4] {
    let mix = |a: u8, b: u8| ((u16::from(a) + u16::from(b)) / 2) as u8;
    [
        mix(fg[0], bg[0]),
        mix(fg[1], bg[1]),
        mix(fg[2], bg[2]),
        fg[3],
    ]
}

/// 一格的下划线：从 (x, y) 起宽 `w` 的一段，线粗 `t`。波浪线画成高低交替的四段，
/// 点线是一粗一空，虚线是每格两划。
fn push_underline(
    kind: Underline,
    (x, y, w, t): (f32, f32, f32, f32),
    color: [u8; 4],
    out: &mut Vec<Instance>,
) {
    match kind {
        Underline::None => {}
        Underline::Single => out.push(solid(x, y, w, t, color)),
        Underline::Double => {
            out.push(solid(x, y - t, w, t, color));
            out.push(solid(x, y + t, w, t, color));
        }
        Underline::Curly => {
            let seg = w / 4.0;
            for i in 0..4u8 {
                let dy = if i % 2 == 0 { 0.0 } else { t };
                out.push(solid(x + seg * f32::from(i), y - t + dy, seg, t, color));
            }
        }
        Underline::Dotted => {
            let mut at = 0.0;
            while at + t <= w {
                out.push(solid(x + at, y, t, t, color));
                at += 2.0 * t;
            }
        }
        Underline::Dashed => {
            let dash = w / 4.0;
            out.push(solid(x, y, dash, t, color));
            out.push(solid(x + w / 2.0, y, dash, t, color));
        }
    }
}

/// 着色器的实例：像素矩形 (x, y, w, h)、图集纹素矩形 (x0, y0, x1, y1)、sRGB 颜色、种类。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Instance {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    pub color: [u8; 4],
    pub kind: u32,
}

/// 已放进图集的字形：纹素矩形与相对笔位置 / 基线的偏移。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacedGlyph {
    pub uv: [f32; 4],
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub color: bool,
    /// 已经是真的斜体：不用再切斜。
    pub slanted: bool,
}

pub trait GlyphLookup {
    /// `text` 是一格的字素簇；返回 None 表示这一格不画字形。
    fn lookup(&mut self, text: &str, style: FontStyle) -> Option<PlacedGlyph>;
    /// 相邻几格的文字合起来是不是一个图形（见 `joined`）；不是的返回 None，各格各画。
    fn lookup_joined(&mut self, _text: &str, _style: FontStyle) -> Option<PlacedGlyph> {
        None
    }
}

pub(crate) fn solid(x: f32, y: f32, w: f32, h: f32, color: [u8; 4]) -> Instance {
    Instance {
        rect: [x, y, w, h],
        uv: [0.0; 4],
        color,
        kind: KIND_SOLID,
    }
}

/// 从 (x, y) 起的几格合起来是不是可能是一个图形：国旗（两个区域指示符）、肤色、ZWJ 连着的 emoji。
/// 程序没有打开「按字素簇算宽度」（模式 2027）时，它们各占各的格子，但用户看到的应该是一个图形。
/// 返回合起来的文字与到第几格为止。
fn joined(grid: &RenderGrid, x: u16, y: u16) -> Option<(String, u16)> {
    const ZWJ: char = '\u{200d}';
    let flag = |c: char| ('\u{1f1e6}'..='\u{1f1ff}').contains(&c);
    let tone = |c: char| ('\u{1f3fb}'..='\u{1f3ff}').contains(&c);
    let first = grid.cell(x, y).text();
    let width = |x: u16| match grid.cell(x, y).width() {
        CellWidth::WideHead => 2,
        _ => 1,
    };
    // 绝大多数格子在这里就回去了（每帧每格都问，别先分配）。
    let c = first.chars().next().filter(|c| *c >= '\u{2000}')?;
    let mut end = x + width(x);
    let follows = end < grid.cols && {
        let next = grid.cell(end, y).text().chars().next();
        flag(c) && next.is_some_and(flag) || next.is_some_and(tone) || first.ends_with(ZWJ)
    };
    if !follows {
        return None;
    }
    let mut text = first.to_string();
    while end < grid.cols && text.chars().count() < 16 {
        let next = grid.cell(end, y).text();
        let Some(c) = next.chars().next() else { break };
        let pair = flag(c) && text.chars().count() == 1 && text.chars().all(flag);
        if !(pair || tone(c) || text.ends_with(ZWJ)) {
            break;
        }
        text.push_str(next);
        end += width(end);
    }
    Some((text, end))
}

/// 画在光标处的输入法预编辑：从 (x, y) 起逐个字符占 1 或 2 格，超出行尾的部分不画。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreeditOverlay {
    pub x: u16,
    pub y: u16,
    pub text: String,
}

/// 预编辑背景：光标色、约 35% 不透明。
const PREEDIT_ALPHA: u8 = 90;

/// 把网格转成实例，追加到 `out`：先全部背景矩形，再全部字形矩形。
pub fn build_instances(
    grid: &RenderGrid,
    cell: CellMetrics,
    theme: &Theme,
    glyphs: &mut dyn GlyphLookup,
    out: &mut Vec<Instance>,
) {
    build_instances_with(grid, cell, theme, glyphs, None, out);
}

/// 同 `build_instances_decor`，方块光标、不反显。
pub fn build_instances_with(
    grid: &RenderGrid,
    cell: CellMetrics,
    theme: &Theme,
    glyphs: &mut dyn GlyphLookup,
    overlay: Option<&PreeditOverlay>,
    out: &mut Vec<Instance>,
) {
    build_instances_decor(grid, cell, theme, Decor::default(), glyphs, overlay, out);
}

/// 实例里的分界：图片画在哪几段之间。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sections {
    /// 单元格的背景到这里为止。
    pub backgrounds: u32,
    /// 光标、文字、线到这里为止；后面是预编辑。
    pub text: u32,
}

/// 按行排好的各段里，第 `y` 行的那些。
fn on_row(spans: &[[u16; 3]], y: u16) -> &[[u16; 3]] {
    let from = spans.partition_point(|s| s[0] < y);
    &spans[from..from + spans[from..].partition_point(|s| s[0] == y)]
}

/// 同 `build_instances`；有预编辑时不画网格的光标，预编辑的背景与字形排在最后（盖在上面）。
/// 顺序：背景、方块光标、字形、线（下划线 / 删除线 / 上划线）、竖线或下划线光标。
pub fn build_instances_decor(
    grid: &RenderGrid,
    cell: CellMetrics,
    theme: &Theme,
    decor: Decor,
    glyphs: &mut dyn GlyphLookup,
    overlay: Option<&PreeditOverlay>,
    out: &mut Vec<Instance>,
) -> Sections {
    // 清屏色是主题的背景；整屏反显时默认的前景与背景对调（每一格的背景都要画）。
    let clear = theme.bg;
    let swapped;
    let theme = if decor.reverse_video {
        swapped = Theme {
            fg: theme.bg,
            bg: theme.fg,
            ..theme.clone()
        };
        &swapped
    } else {
        theme
    };
    let (cw, ch) = (cell.width as f32, cell.height as f32);
    // 线粗：16 像素高的格子 1 像素。
    let thick = (ch / 16.0).round().max(1.0);
    let under_y = (cell.baseline as f32 + thick)
        .min(ch - 2.0 * thick)
        .max(0.0);
    let strike_y = (cell.baseline as f32 * 0.65).round();
    let mut lines = Vec::new();
    let mut cursor_line = None;
    let cursor = grid.cursor.filter(|_| overlay.is_none()).map(|(x, y)| {
        let tail = x > 0 && grid.cell(x, y).width() == CellWidth::WideTail;
        (if tail { x - 1 } else { x }, y)
    });
    let mut backgrounds = Vec::new();
    let mut cursor_block = None;
    let mut fronts = Vec::new();
    let mut selection = decor.selection.iter().peekable();
    let mut links = decor.link.iter().peekable();
    for y in 0..grid.rows {
        let picked = selection
            .next_if(|s| s[0] == y)
            .map_or(0..0, |s| s[1]..s[2]);
        let linked = links.next_if(|s| s[0] == y).map_or(0..0, |s| s[1]..s[2]);
        let (found, now) = (on_row(&decor.found, y), on_row(&decor.found_now, y));
        // 这一格之前的已经和前面的合起来画过了。
        let (mut drawn_to, mut asked_to) = (0, 0);
        for x in 0..grid.cols {
            let c = grid.cell(x, y);
            if c.width() == CellWidth::WideTail {
                continue;
            }
            let span = if c.width() == CellWidth::WideHead {
                2.0
            } else {
                1.0
            };
            let (mut fg, mut bg) = (resolve(theme, c.fg(), true), resolve(theme, c.bg(), false));
            if c.inverse() {
                std::mem::swap(&mut fg, &mut bg);
            }
            let hit = |spans: &[[u16; 3]]| spans.iter().any(|s| (s[1]..s[2]).contains(&x));
            if hit(found) {
                bg = theme.selection;
            }
            if hit(now) {
                (fg, bg) = (theme.bg, theme.fg);
            }
            // 选中的格换背景，字色不变。
            if picked.contains(&x) {
                bg = theme.selection;
            }
            let (px, py) = (f32::from(x) * cw, f32::from(y) * ch);
            if bg != clear {
                backgrounds.push(solid(px, py, cw * span, ch, bg));
            }
            if c.faint() {
                fg = faint(fg, bg);
            }
            if cursor == Some((x, y)) {
                match decor.cursor {
                    CursorShape::Block => {
                        cursor_block = Some(solid(px, py, cw * span, ch, theme.cursor));
                        fg = theme.bg;
                    }
                    CursorShape::Underline => {
                        let h = (2.0 * thick).min(ch);
                        cursor_line = Some(solid(px, py + ch - h, cw * span, h, theme.cursor));
                    }
                    CursorShape::Bar => {
                        let w = (2.0 * thick).min(cw);
                        cursor_line = Some(solid(px, py, w, ch, theme.cursor));
                    }
                }
            }
            // 隐藏（SGR 8）：背景照画，字与线都不画。
            if c.hidden() {
                // 藏起来的半面国旗也占着一对。
                if x >= asked_to {
                    asked_to = joined(grid, x, y).map_or(x, |(_, end)| end);
                }
                continue;
            }
            let under = match c.underline_color() {
                Color::Default => fg,
                other => resolve(theme, other, true),
            };
            push_underline(
                c.underline(),
                (px, py + under_y, cw * span, thick),
                under,
                &mut lines,
            );
            if linked.contains(&x) && c.underline() == Underline::None {
                lines.push(solid(px, py + under_y, cw * span, thick, fg));
            }
            if c.strike() {
                lines.push(solid(px, py + strike_y, cw * span, thick, fg));
            }
            if c.overline() {
                lines.push(solid(px, py, cw * span, thick, fg));
            }
            let text = c.text();
            if text.trim_matches(' ').is_empty() {
                continue;
            }
            let style = FontStyle::new(c.bold(), c.italic());
            if x < drawn_to {
                continue;
            }
            // 只占一格的彩色符号（`✔️`）画出来有两格宽：右边有字就用文字样式，别压上去。
            let tight = c.width() == CellWidth::Narrow
                && text.contains('\u{fe0f}')
                && (x + 1 >= grid.cols || !grid.cell(x + 1, y).text().trim().is_empty());
            // 键帽（`1️⃣`）、接不上的 ZWJ 也一样：只留下本来的字。
            let plain: String;
            let text = match tight {
                true => {
                    let extra = |c: &char| matches!(c, '\u{fe0f}' | '\u{20e3}' | '\u{200d}');
                    plain = text.chars().filter(|c| !extra(c)).collect();
                    plain.as_str()
                }
                false => text,
            };
            let whole = (x >= asked_to)
                .then(|| joined(grid, x, y))
                .flatten()
                .and_then(|(text, end)| {
                    // 没画成一个也算问过：后半面国旗不能再和下一面拼。
                    asked_to = end;
                    // 光标落在中间时不合：光标得看得见。
                    if cursor.is_some_and(|(cx, cy)| cy == y && cx > x && cx < end) {
                        return None;
                    }
                    let g = glyphs.lookup_joined(&text, style)?;
                    drawn_to = end;
                    Some(g)
                });
            let Some(g) = whole.or_else(|| glyphs.lookup(text, style)) else {
                continue;
            };
            fronts.push(Instance {
                rect: [
                    px + g.left as f32,
                    py + cell.baseline as f32 - g.top as f32,
                    g.width as f32,
                    g.height as f32,
                ],
                uv: g.uv,
                color: fg,
                kind: if g.color { KIND_COLOR } else { KIND_GRAY }
                    | if c.italic() && !g.slanted {
                        KIND_ITALIC
                    } else {
                        0
                    },
            });
        }
    }
    // 选中的命令块：淡淡的底色，垫在各格自己的背景下面。
    let width = f32::from(grid.cols) * cw;
    for b in decor.blocks.iter().filter(|b| b.current && b.top < b.end) {
        out.push(solid(
            0.0,
            f32::from(b.top) * ch,
            width,
            f32::from(b.end.min(grid.rows) - b.top) * ch,
            toward(theme.bg, theme.fg, 0.06),
        ));
    }
    // 「左边条」悬停的那一块：底色微微提亮。
    for b in decor
        .blocks
        .iter()
        .filter(|b| b.look == BlockLook::Edge && b.hovered && !b.current && b.top < b.end)
    {
        out.push(solid(
            0.0,
            f32::from(b.top) * ch,
            width,
            f32::from(b.end.min(grid.rows) - b.top) * ch,
            toward(theme.bg, theme.fg, 0.025),
        ));
    }
    // 卡片样式：每块垫一层很淡的底（也在各格背景下面）。
    for b in decor
        .blocks
        .iter()
        .filter(|b| b.look == BlockLook::Card && !b.current && b.top < b.end)
    {
        let h = f32::from(b.end.min(grid.rows) - b.top) * ch;
        // 圆角按行高换算（行高 16 像素时 1 点 = 1 像素），最多半行高。
        let r = (f32::from(b.radius) * thick).min(h / 2.0).round() as u32;
        out.push(Instance {
            kind: KIND_ROUNDED | (r.min(0xffff) << 16),
            ..solid(
                0.0,
                f32::from(b.top) * ch,
                width,
                h,
                toward(theme.bg, theme.fg, 0.04),
            )
        });
    }
    out.extend(backgrounds);
    let mut sections = Sections {
        backgrounds: out.len() as u32,
        text: 0,
    };
    out.extend(cursor_block);
    out.extend(fronts);
    out.extend(lines);
    out.extend(cursor_line);
    if let Some(y) = decor.current.filter(|y| *y < grid.rows) {
        out.push(solid(0.0, f32::from(y) * ch, 4.0 * thick, ch, theme.cursor));
    }
    // 失败的块自己有圆角竖线（左边条、卡片）：提示符那一行不再叠方的红条。
    let barred = |y: u16| {
        decor
            .blocks
            .iter()
            .any(|b| b.failed && b.top == y && b.look != BlockLook::Line)
    };
    for y in decor
        .failed
        .iter()
        .filter(|y| **y < grid.rows && !barred(**y))
    {
        let y = f32::from(*y) * ch;
        out.push(solid(0.0, y, 2.0 * thick, ch, theme.ansi[9]));
    }
    for b in decor.blocks.iter().filter(|b| b.top < grid.rows) {
        let (top, end) = (f32::from(b.top) * ch, f32::from(b.end.min(grid.rows)) * ch);
        // 块间横线只在「只有线」「卡片」画法里画；「左边条」靠竖线和间距分块（照 AgentTerm）。
        if !b.continues && b.top > 0 && b.look != BlockLook::Edge {
            out.push(solid(
                0.0,
                top,
                width,
                thick,
                toward(theme.bg, theme.fg, 0.15),
            ));
        }
        let bar = match (b.look, b.failed, b.running) {
            (BlockLook::Line, _, _) => None,
            (BlockLook::Card, false, false) => None,
            _ => Some(edge_bar_color(theme, b.failed, b.running, b.hovered)),
        };
        if let Some(color) = bar {
            // 上下各缩进 3、两头圆角：一节一节的细竖线，不连成一根长杆。
            let inset = 3.0 * thick;
            let h = (end - top - 2.0 * inset).max(thick);
            out.push(Instance {
                kind: KIND_ROUNDED | ((thick.round() as u32).min(0xffff) << 16),
                ..solid(0.0, top + inset, 2.0 * thick, h, color)
            });
        }
        // 块头：写在提示符那一行最右边，那几格空着才画（不盖住右边的提示符）。
        let label = block_label(b);
        if let (Some(label), false) = (label, b.continues) {
            let color = match b.failed {
                true => theme.ansi[9],
                false => toward(theme.fg, theme.bg, 0.45),
            };
            let mark = theme.cursor;
            let len = label.chars().count() as u16;
            let from = grid.cols.saturating_sub(len + 1);
            let blank = (from..grid.cols).all(|x| {
                let c = grid.cell(x, b.top);
                matches!(c.text(), "" | " ")
            });
            if from > 0 && blank {
                for (i, c) in label.chars().enumerate().filter(|(_, c)| *c != ' ') {
                    let color = if c == '✦' { mark } else { color };
                    let mut buf = [0u8; 4];
                    let Some(g) = glyphs.lookup(c.encode_utf8(&mut buf), FontStyle::Regular) else {
                        continue;
                    };
                    let px = f32::from(from + i as u16) * cw;
                    out.push(Instance {
                        rect: [
                            px + g.left as f32,
                            top + cell.baseline as f32 - g.top as f32,
                            g.width as f32,
                            g.height as f32,
                        ],
                        uv: g.uv,
                        color,
                        kind: if g.color { KIND_COLOR } else { KIND_GRAY },
                    });
                }
            }
        }
    }
    // 回到底部：两格宽的圆角底，中间一个「↓」。
    if let Some((x, y)) = jump_cells(grid.cols, grid.rows).filter(|_| decor.jump) {
        let (px, py) = (f32::from(x) * cw, f32::from(y) * ch);
        out.push(Instance {
            kind: KIND_ROUNDED | (((ch / 2.0).round() as u32).min(0xffff) << 16),
            ..solid(px, py, 2.0 * cw, ch, toward(theme.bg, theme.fg, 0.12))
        });
        let mut buf = [0u8; 4];
        if let Some(g) = glyphs.lookup('↓'.encode_utf8(&mut buf), FontStyle::Regular) {
            out.push(Instance {
                rect: [
                    px + cw / 2.0 + g.left as f32,
                    py + cell.baseline as f32 - g.top as f32,
                    g.width as f32,
                    g.height as f32,
                ],
                uv: g.uv,
                color: toward(theme.fg, theme.bg, 0.25),
                kind: if g.color { KIND_COLOR } else { KIND_GRAY },
            });
        }
    }
    for y in decor.bookmarks.iter().filter(|y| **y < grid.rows) {
        let y = f32::from(*y) * ch;
        out.push(solid(4.0 * thick, y, 2.0 * thick, ch, theme.ansi[12]));
    }
    sections.text = out.len() as u32;
    if let Some(o) = overlay {
        push_preedit(o, grid.cols, cell, theme, glyphs, out);
    }
    sections
}

fn push_preedit(
    o: &PreeditOverlay,
    cols: u16,
    cell: CellMetrics,
    theme: &Theme,
    glyphs: &mut dyn GlyphLookup,
    out: &mut Vec<Instance>,
) {
    let (cw, ch) = (cell.width as f32, cell.height as f32);
    let [r, g, b, _] = theme.cursor;
    let py = f32::from(o.y) * ch;
    let mut x = o.x;
    let mut backgrounds = Vec::new();
    let mut fronts = Vec::new();
    for c in o.text.chars().filter(|c| !is_zero_width(*c)) {
        let span: u16 = if is_wide(c) { 2 } else { 1 };
        if x + span > cols {
            break;
        }
        let px = f32::from(x) * cw;
        backgrounds.push(solid(
            px,
            py,
            cw * f32::from(span),
            ch,
            [r, g, b, PREEDIT_ALPHA],
        ));
        let mut buf = [0u8; 4];
        if let Some(gl) = glyphs.lookup(c.encode_utf8(&mut buf), FontStyle::Regular) {
            fronts.push(Instance {
                rect: [
                    px + gl.left as f32,
                    py + cell.baseline as f32 - gl.top as f32,
                    gl.width as f32,
                    gl.height as f32,
                ],
                uv: gl.uv,
                color: theme.fg,
                kind: if gl.color { KIND_COLOR } else { KIND_GRAY },
            });
        }
        x += span;
    }
    out.extend(backgrounds);
    out.extend(fronts);
}
