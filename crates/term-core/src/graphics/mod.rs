//! 终端图片：Kitty 图形协议的内核一侧（S4c 规格）。
//!
//! 内核管账：有哪些图、放在哪、跟着怎么滚、什么时候清、怎么应答。它不碰像素——载入（解压、核对尺寸、
//! 读文件、存字节）由宿主的 `ImageHost` 做，内核只拿到一个句柄。没有宿主时图形命令整条忽略、不应答：
//! 程序探测时看到的就是「不支持」。
//!
//! 放置的位置用屏幕上的行列；行可以是负的：图片滚上去了一部分，或者整个进了滚动历史。

mod command;

use command::{Command, Malformed};

/// 一张图拼起来（解 base64 之后）的数据、以及解压之后的像素，都不超过这么多字节。
pub const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;
/// 图片的宽、高（像素）。
pub const MAX_IMAGE_SIDE: u32 = 10_000;
/// 默认的配额：两个屏合计。
pub const DEFAULT_IMAGE_QUOTA: usize = 256 * 1024 * 1024;
const MAX_IMAGES: usize = 4096;
const MAX_PLACEMENTS: usize = 1024;
/// 一个放置最多占这么多行 / 列。
const MAX_CELLS: u32 = 1024;
/// 每张图在宿主报的占用之外另记的账：很多一个像素的图也有开销。
const OVERHEAD: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    Rgb,
    Rgba,
    Png,
}

/// 数据从哪来。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageSource<'a> {
    /// 命令里直接带的（已经解了 base64）。
    Direct(&'a [u8]),
    /// 文件。路径是程序给的原始字节，不可信。`size` 为 0 = 到文件末尾；`temporary`：读完要删
    ///（只有符合规范的条件时才真的删）。
    File {
        path: &'a [u8],
        offset: u32,
        size: u32,
        temporary: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadRequest<'a> {
    pub source: ImageSource<'a>,
    pub format: ImageFormat,
    /// zlib 压缩过。
    pub compressed: bool,
    /// 程序说的宽、高（PNG 时不看，是 0）。
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadedImage {
    /// 宿主给的编号；内核不再用这张图时原样交回 `free`，正好一次。
    pub handle: u64,
    pub width: u32,
    pub height: u32,
    /// 宿主为它占了多少字节（算配额）。
    pub bytes: usize,
}

/// 载入失败的原因。应答里的话是固定的，不带程序给的内容，也不说读文件为什么失败。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageError {
    /// 数据不对：尺寸与字节数对不上、解不开、不是 PNG。
    BadData,
    /// 太大。
    TooBig,
    /// 读文件的任何失败（包括不允许读）。
    File,
}

/// 真正存图片的一方（daemon）。在 `feed` 里同步调用：应答要排在后面那条命令的应答之前。
pub trait ImageHost: Send {
    fn load(&mut self, request: &LoadRequest<'_>) -> Result<LoadedImage, ImageError>;
    fn free(&mut self, handle: u64);
    /// 允许 `t=f` / `t=t` 吗（特性查询据此回答）。
    fn files_allowed(&self) -> bool {
        false
    }
}

/// 屏幕上看得见的一个放置。尺寸与偏移的单位是单元格（可以是小数）：窗口按自己的单元格大小画。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImagePlacement {
    pub handle: u64,
    /// 左上角的单元格；行可以是负的（上半截滚出去了）。
    pub col: u16,
    pub row: i32,
    /// 相对那个单元格左上角的偏移与图片的大小。已经算好了缩放与留边。
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// 源矩形（像素）：x、y、宽、高。
    pub source: [u32; 4],
    pub z: i32,
}

#[derive(Clone, Debug)]
struct Image {
    /// 程序给的（或者我们按序号分配的）编号；0 = 没有。
    id: u32,
    number: u32,
    handle: u64,
    width: u32,
    height: u32,
    bytes: usize,
    /// 越大越新。
    seq: u64,
}

#[derive(Clone, Debug)]
struct Placement {
    /// 哪张图（`Image::seq`）。
    image: u64,
    id: u32,
    seq: u64,
    cols: u32,
    rows: u32,
    view: ImagePlacement,
    /// 没裁过时的样子，与上、下各裁掉了几行：裁剪总是从它算，反复滚动不积累误差。
    whole: ImagePlacement,
    whole_rows: u32,
    cut: (u32, u32),
}

impl Placement {
    /// 上、下再裁掉几行（上面的裁掉之后 `view.row` 由调用方放到新的第一行）。什么都不剩时返回 false。
    fn cut(&mut self, top: u32, bottom: u32) -> bool {
        self.cut = (self.cut.0 + top, self.cut.1 + bottom);
        let Some(rows) = self
            .whole_rows
            .checked_sub(self.cut.0 + self.cut.1)
            .filter(|n| *n > 0)
        else {
            return false;
        };
        let whole = &self.whole;
        let y = whole.y - self.cut.0 as f32;
        let (from, to) = (y.max(0.0), (y + whole.height).min(rows as f32));
        if to <= from {
            return false;
        }
        // 留下的那一段对应原图的哪几行像素。
        let [_, sy, _, sh] = whole.source;
        let pixel = |at: f32| (at - y) / whole.height * sh as f32;
        let first = (pixel(from).round() as u32).min(sh.saturating_sub(1));
        let last = (pixel(to).round() as u32).clamp(first + 1, sh.max(first + 1));
        self.rows = rows;
        self.view.y = from;
        self.view.height = to - from;
        self.view.source[1] = sy + first;
        self.view.source[3] = last - first;
        true
    }

    /// 最后一行的下一行。
    fn end(&self) -> i32 {
        self.view.row + self.rows as i32
    }

    fn covers_col(&self, col: i64) -> bool {
        let first = i64::from(self.view.col);
        (first..first + i64::from(self.cols)).contains(&col)
    }

    fn covers_row(&self, row: i64) -> bool {
        (i64::from(self.view.row)..i64::from(self.end())).contains(&row)
    }
}

#[derive(Clone, Default)]
struct Store {
    /// 按 `seq` 升序。
    images: Vec<Image>,
    placements: Vec<Placement>,
}

/// 正在分块传的一张图。
#[derive(Clone)]
struct Loading {
    start: Command,
    /// 分到的编号（程序用 `I` 时是我们定的）。
    id: u32,
    data: Vec<u8>,
    /// 收到过只带 `m` / `q` 的后续块：这个客户端不重复全部的键。之后再来一条和第一块一样的命令，
    /// 就是重新传（上一次被 Ctrl-C 打断了），不是后续块。
    bare: bool,
}

/// 载入或放置失败：错误码与说明（都是我们自己的固定文字）。
type Failure = &'static str;

const E_INVALID: Failure = "EINVAL:Invalid graphics command";
const E_UNSUPPORTED: Failure = "EINVAL:Unsupported graphics feature";
const E_IDS: Failure = "EINVAL:Both image id and image number given";
const E_DATA: Failure = "EINVAL:Invalid image data";
const E_BIG: Failure = "EFBIG:Image too large";
const E_SPACE: Failure = "ENOSPC:Image exceeds the storage quota";
const E_FILE: Failure = "EBADF:Failed to read image file";
const E_NOENT: Failure = "ENOENT:No such image";
const E_CELL: Failure = "EINVAL:Cell size unknown";
const E_AREA: Failure = "EINVAL:Placement is empty or too large";

/// 放一张图要知道的：光标、单元格的像素大小。
#[derive(Clone, Copy)]
pub(crate) struct Context {
    pub alt: bool,
    pub x: u16,
    pub y: u16,
    pub cell: (u16, u16),
}

/// 一条命令对屏幕的影响。
#[derive(Default)]
pub(crate) struct Outcome {
    pub reply: Option<String>,
    /// 放了一张图、要动光标：它占几列、几行。
    pub advance: Option<(u32, u32)>,
}

pub(crate) struct Graphics {
    host: Option<Box<dyn ImageHost>>,
    quota: usize,
    loading: Option<Loading>,
    next_seq: u64,
    /// 主屏、备用屏。
    stores: [Store; 2],
    /// 放置增减过、还没告诉屏幕。
    dirty: bool,
}

/// 拷一份（`Terminal::clone`，存检查点用的快照）：不带图片宿主——拷贝不该去加载、释放宿主那边的图片。
impl Clone for Graphics {
    fn clone(&self) -> Self {
        Graphics {
            host: None,
            quota: self.quota,
            loading: self.loading.clone(),
            next_seq: self.next_seq,
            stores: self.stores.clone(),
            dirty: self.dirty,
        }
    }
}

impl Default for Graphics {
    fn default() -> Self {
        Graphics {
            host: None,
            quota: DEFAULT_IMAGE_QUOTA,
            loading: None,
            next_seq: 1,
            stores: Default::default(),
            dirty: false,
        }
    }
}

impl Drop for Graphics {
    fn drop(&mut self) {
        self.clear_all();
    }
}

impl Graphics {
    /// 换宿主（`None` = 不支持图片）。原来的图都清掉：它们的句柄属于旧的宿主。
    pub fn set_host(&mut self, host: Option<Box<dyn ImageHost>>, quota: usize) {
        self.clear_all();
        self.host = host;
        self.quota = quota;
    }

    pub fn enabled(&self) -> bool {
        self.host.is_some()
    }

    /// 图片占的账（字节）与张数。
    pub fn usage(&self) -> (usize, usize) {
        let images = || self.stores.iter().flat_map(|s| &s.images);
        (images().map(|i| i.bytes).sum(), images().count())
    }

    /// 放置增减过吗（问过就忘掉）。
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// 一条图片命令没收全就丢了（见 `Perform::graphics_dropped`）：拼到一半的图作废。
    /// 太大的要答一声，等着应答的客户端才不会干等；被打断的不答。
    pub fn dropped(&mut self, data: &[u8], too_big: bool) -> Option<String> {
        let loading = self.loading.take();
        if self.host.is_none() || !too_big {
            return None;
        }
        // 控制键在数据前面，应该收全了。
        let command = match Command::parse(data).0 {
            Ok(c) | Err(Malformed(c)) => c,
        };
        match loading.filter(|l| command.continues(&l.start)) {
            Some(l) => Reply::new(&l.start, l.id).text(E_BIG),
            None => Reply::new(&command, command.num(b'i')).text(E_BIG),
        }
    }

    /// 处理一条图片命令（`data` 是 `G` 之后的内容）。
    pub fn command(&mut self, data: &[u8], ctx: Context) -> Outcome {
        if self.host.is_none() {
            return Outcome::default();
        }
        let (parsed, payload) = Command::parse(data);
        let command = match parsed {
            Ok(c) => c,
            // 没有编号的：多半是后续块写错了，答给正在传的那张。
            Err(Malformed(c)) => {
                return match self.loading.take() {
                    Some(l) if c.num(b'i') == 0 && c.num(b'I') == 0 => {
                        Outcome::failed(&l.start, l.id, E_INVALID)
                    }
                    _ => Outcome::failed(&c, c.num(b'i'), E_INVALID),
                };
            }
        };
        if command.has(b'i')
            && command.has(b'I')
            && command.num(b'i') != 0
            && command.num(b'I') != 0
        {
            self.loading = None;
            return Outcome::failed(&command, command.num(b'i'), E_IDS);
        }
        // 特性查询不传数据，也不打断正在传的图。
        if command.letter(b'a', b't') == b'q' && command.has(b'e') {
            return self.feature_query(&command);
        }
        let bare = command.is_bare();
        // 又是一个 PNG 的开头：上一次传了一块就被打断，现在从头来。别的格式分不出来。
        let new_png = command.num(b'f') == 100 && payload.starts_with(b"iVBORw0KGgo");
        if let Some(mut loading) = self
            .loading
            .take_if(|l| bare || (!l.bare && !new_png && command.continues(&l.start)))
        {
            loading.bare |= bare;
            return self.chunk(loading, &command, payload, ctx);
        }
        // 传到一半来了别的命令：那张图作废。
        self.loading = None;
        match command.letter(b'a', b't') {
            b't' | b'T' | b'q' => self.begin(command, payload, ctx),
            b'p' => self.put_command(&command, ctx),
            b'd' => self.delete(&command, ctx),
            _ => Outcome::failed(&command, command.num(b'i'), E_UNSUPPORTED),
        }
    }

    // ---- 载入 ----

    fn begin(&mut self, command: Command, payload: &[u8], ctx: Context) -> Outcome {
        let query = command.letter(b'a', b't') == b'q';
        if query && command.num(b'i') == 0 {
            return Outcome::default();
        }
        // 只有 `m` / `q`、又没有正在传的图：一张已经作废的图剩下的块。
        if command.is_bare() && command.has(b'm') {
            return Outcome::default();
        }
        if let Err(e) = check_load(&command) {
            return Outcome::failed(&command, command.num(b'i'), e);
        }
        let mut id = command.num(b'i');
        if !query {
            // 重发同一个编号：旧图和它的放置先删掉（规范），不等新图传完。
            if id != 0 {
                self.remove_images(ctx.alt, |i| i.id == id);
            } else if command.num(b'I') != 0 {
                id = self.free_id(ctx.alt);
            }
        }
        let loading = Loading {
            start: command.clone(),
            id,
            data: Vec::new(),
            bare: false,
        };
        self.chunk(loading, &command, payload, ctx)
    }

    fn chunk(
        &mut self,
        mut loading: Loading,
        command: &Command,
        payload: &[u8],
        ctx: Context,
    ) -> Outcome {
        // `q` 以最后给的为准。
        if command.has(b'q') {
            loading.start.set(b'q', command.num(b'q'));
        }
        // shell 里 `base64` 的输出常带换行。
        let decoded = if payload.iter().any(u8::is_ascii_whitespace) {
            let compact: Vec<u8> = payload
                .iter()
                .copied()
                .filter(|b| !b.is_ascii_whitespace())
                .collect();
            crate::base64::decode(&compact)
        } else {
            crate::base64::decode(payload)
        };
        let Some(decoded) = decoded else {
            return Outcome::failed(&loading.start, loading.id, E_DATA);
        };
        if loading.data.len() + decoded.len() > MAX_IMAGE_BYTES {
            return Outcome::failed(&loading.start, loading.id, E_BIG);
        }
        loading.data.extend_from_slice(&decoded);
        if command.num(b'm') == 1 {
            self.loading = Some(loading);
            return Outcome::default();
        }
        self.finish_load(loading, ctx)
    }

    fn finish_load(&mut self, loading: Loading, ctx: Context) -> Outcome {
        let Loading {
            start, id, data, ..
        } = loading;
        let action = start.letter(b'a', b't');
        let loaded = match self.load(&start, &data) {
            Ok(l) => l,
            Err(e) => return Outcome::failed(&start, id, e),
        };
        let free = |g: &mut Graphics| {
            if let Some(host) = &mut g.host {
                host.free(loaded.handle);
            }
        };
        if action == b'q' {
            free(self);
            return Outcome::ok(&start, id);
        }
        let bytes = loaded.bytes.saturating_add(OVERHEAD);
        if loaded.bytes > self.quota / 4 {
            free(self);
            return Outcome::failed(&start, id, E_SPACE);
        }
        // 传的过程中可能切过屏：这个屏上同编号的也要让位。
        if id != 0 {
            self.remove_images(ctx.alt, |i| i.id == id);
        }
        let seq = self.seq();
        self.store(ctx.alt).images.push(Image {
            id,
            number: start.num(b'I'),
            handle: loaded.handle,
            width: loaded.width,
            height: loaded.height,
            bytes,
            seq,
        });
        let mut advance = None;
        let result = if action == b'T' {
            self.put(&start, seq, ctx).map(|a| advance = a)
        } else {
            Ok(())
        };
        // 没有编号、又没放成的图再也指不到了：不留。
        self.drop_unplaced(ctx.alt, &[seq], false);
        self.enforce_quota(seq);
        Outcome {
            advance,
            ..match result {
                Ok(()) => Outcome::ok(&start, id),
                Err(e) => Outcome::failed(&start, id, e),
            }
        }
    }

    fn load(&mut self, start: &Command, data: &[u8]) -> Result<LoadedImage, Failure> {
        let Some(host) = &mut self.host else {
            return Err(E_UNSUPPORTED);
        };
        let format = match start.num(b'f') {
            24 => ImageFormat::Rgb,
            100 => ImageFormat::Png,
            _ => ImageFormat::Rgba,
        };
        let source = match start.letter(b't', b'd') {
            b'd' => ImageSource::Direct(data),
            _ if !host.files_allowed() => return Err(E_FILE),
            medium => ImageSource::File {
                path: data,
                offset: start.num(b'O'),
                size: start.num(b'S'),
                temporary: medium == b't',
            },
        };
        let png = format == ImageFormat::Png;
        let loaded = host
            .load(&LoadRequest {
                source,
                format,
                compressed: start.has(b'o'),
                width: if png { 0 } else { start.num(b's') },
                height: if png { 0 } else { start.num(b'v') },
            })
            .map_err(|e| match e {
                ImageError::BadData => E_DATA,
                ImageError::TooBig => E_BIG,
                ImageError::File => E_FILE,
            })?;
        // 宿主说了算，但尺寸不合理的图后面会除以零、溢出：不收。
        let side = 1..=MAX_IMAGE_SIDE;
        if side.contains(&loaded.width) && side.contains(&loaded.height) {
            return Ok(loaded);
        }
        host.free(loaded.handle);
        Err(E_DATA)
    }

    /// 没人用的编号：从大的往小找，程序自己挑的多半是小数字。
    fn free_id(&mut self, alt: bool) -> u32 {
        let used: std::collections::HashSet<u32> =
            self.store(alt).images.iter().map(|i| i.id).collect();
        (1..=u32::MAX)
            .rev()
            .find(|id| !used.contains(id))
            .unwrap_or(0)
    }

    fn feature_query(&self, command: &Command) -> Outcome {
        let id = command.num(b'i');
        if id == 0 {
            return Outcome::default();
        }
        let files = self.host.as_ref().is_some_and(|h| h.files_allowed());
        let action = command.letter(b'e', 0);
        let mut reply = Reply::new(command, id);
        reply.placement = 0;
        if supports_action(action) {
            reply.extra = format!(",e={}", char::from(action));
            for (key, value) in command.iter() {
                if !matches!(key, b'a' | b'e' | b'i' | b'I' | b'm' | b'q')
                    && value != default_value(key)
                    && supports(action, key, value, files)
                {
                    let shown = match u8::try_from(value) {
                        Ok(c) if matches!(key, b'd' | b'o' | b't') => char::from(c).to_string(),
                        _ => value.to_string(),
                    };
                    reply.extra += &format!(",{}={shown}", char::from(key));
                }
            }
        }
        Outcome {
            reply: reply.text("OK"),
            ..Outcome::default()
        }
    }

    // ---- 放置 ----

    fn put_command(&mut self, command: &Command, ctx: Context) -> Outcome {
        let (id, number) = (command.num(b'i'), command.num(b'I'));
        if id == 0 && number == 0 {
            return Outcome::default();
        }
        // 序号指的是最新的那张。
        let found = self
            .store(ctx.alt)
            .images
            .iter()
            .rev()
            .find(|i| {
                if id != 0 {
                    i.id == id
                } else {
                    i.number == number
                }
            })
            .map(|i| (i.id, i.seq));
        let Some((id, seq)) = found else {
            return Outcome::failed(command, id, E_NOENT);
        };
        match check_display(command).and_then(|()| self.put(command, seq, ctx)) {
            Ok(advance) => Outcome {
                advance,
                ..Outcome::ok(command, id)
            },
            Err(e) => Outcome::failed(command, id, e),
        }
    }

    /// 在光标处放一张图。返回光标要走几列、几行（`C=1` 时不走）。
    fn put(
        &mut self,
        command: &Command,
        image: u64,
        ctx: Context,
    ) -> Result<Option<(u32, u32)>, Failure> {
        let (cw, ch) = (u32::from(ctx.cell.0), u32::from(ctx.cell.1));
        if cw == 0 || ch == 0 {
            return Err(E_CELL);
        }
        let seq = self.seq();
        let store = &mut self.stores[usize::from(ctx.alt)];
        let Some(img) = store.images.iter().find(|i| i.seq == image) else {
            return Err(E_NOENT);
        };
        // 源矩形与图片的交集；宽、高缺省是到边。
        let (sx, sy) = (command.num(b'x'), command.num(b'y'));
        let clip = |start: u32, want: u32, whole: u32| {
            let left = whole.saturating_sub(start);
            if want == 0 { left } else { want.min(left) }
        };
        let (sw, sh) = (
            clip(sx, command.num(b'w'), img.width),
            clip(sy, command.num(b'h'), img.height),
        );
        if sw == 0 || sh == 0 {
            return Err(E_AREA);
        }
        let (ox, oy) = (command.num(b'X').min(cw - 1), command.num(b'Y').min(ch - 1));
        let (c, r) = (command.num(b'c'), command.num(b'r'));
        if c > MAX_CELLS || r > MAX_CELLS {
            return Err(E_AREA);
        }
        // 图片画多大（像素）、相对格子左上角的偏移。
        let (w, h) = (f64::from(sw), f64::from(sh));
        let (cwf, chf) = (f64::from(cw), f64::from(ch));
        let (mut x, mut y) = (f64::from(ox), f64::from(oy));
        let (width, height) = match (c, r) {
            // 原大小。
            (0, 0) => (w, h),
            // 只给一个：另一个按比例。
            (c, 0) => {
                let width = (f64::from(c) * cwf - x).max(1.0);
                (width, width * h / w)
            }
            (0, r) => {
                let height = (f64::from(r) * chf - y).max(1.0);
                (height * w / h, height)
            }
            // 两个都给：按比例放进去，居中留边。
            (c, r) => {
                let (bw, bh) = (
                    (f64::from(c) * cwf - x).max(1.0),
                    (f64::from(r) * chf - y).max(1.0),
                );
                let scale = (bw / w).min(bh / h);
                let (width, height) = (w * scale, h * scale);
                x += (bw - width) / 2.0;
                y += (bh - height) / 2.0;
                (width, height)
            }
        };
        let cells = |given: u32, size: f64, cell: f64| {
            if given != 0 {
                f64::from(given)
            } else {
                // 浮点误差不该多占一格。
                (size / cell - 1e-6).ceil().max(1.0)
            }
        };
        let cols = cells(c, f64::from(ox) + width, cwf);
        let rows = cells(r, f64::from(oy) + height, chf);
        if cols > f64::from(MAX_CELLS) || rows > f64::from(MAX_CELLS) {
            return Err(E_AREA);
        }
        let (cols, rows) = (cols as u32, rows as u32);
        // 同一张图上同编号的放置：换掉。
        let id = if img.id != 0 { command.num(b'p') } else { 0 };
        let handle = img.handle;
        if id != 0 {
            store.placements.retain(|p| (p.image, p.id) != (image, id));
        }
        if self
            .stores
            .iter()
            .map(|s| s.placements.len())
            .sum::<usize>()
            >= MAX_PLACEMENTS
        {
            self.drop_oldest_placement();
        }
        let view = ImagePlacement {
            handle,
            col: ctx.x,
            row: i32::from(ctx.y),
            x: (x / cwf) as f32,
            y: (y / chf) as f32,
            width: (width / cwf) as f32,
            height: (height / chf) as f32,
            source: [sx, sy, sw, sh],
            z: command.get(b'z').unwrap_or(0) as i32,
        };
        self.dirty = true;
        self.stores[usize::from(ctx.alt)]
            .placements
            .push(Placement {
                image,
                id,
                seq,
                cols,
                rows,
                view,
                whole: view,
                whole_rows: rows,
                cut: (0, 0),
            });
        Ok((command.num(b'C') != 1).then_some((cols, rows)))
    }

    /// 看得见的放置，按画的顺序：z 小的在下面；同 z 的按图片的先后、再按放置的先后。
    ///
    /// 规范说同 z 时编号小的在下面；kitty 实际按创建的先后。照编号排的话，没有编号的图（编号 0）和
    /// 我们从大往小分配的编号都会被压在旧图下面，程序画了却看不见。
    pub fn visible(&self, alt: bool, rows: u16) -> Vec<ImagePlacement> {
        let mut out: Vec<&Placement> = self.stores[usize::from(alt)]
            .placements
            .iter()
            .filter(|p| p.end() > 0 && p.view.row < i32::from(rows))
            .collect();
        out.sort_by_key(|p| (p.view.z, p.image, p.seq));
        out.into_iter().map(|p| p.view).collect()
    }

    /// 主屏上有几个放置整个在历史里。
    pub fn count_in_history(&self) -> usize {
        self.stores[0]
            .placements
            .iter()
            .filter(|p| p.end() <= 0)
            .count()
    }

    /// 主屏上整个进了历史（一行都不在屏幕上）、与行 [top, bottom)（相对屏幕顶，负的）重叠的放置。
    pub fn in_history(&self, top: i32, bottom: i32) -> Vec<ImagePlacement> {
        let mut out: Vec<&Placement> = self.stores[0]
            .placements
            .iter()
            .filter(|p| p.end() <= 0 && p.end() > top && p.view.row < bottom)
            .collect();
        out.sort_by_key(|p| (p.view.z, p.image, p.seq));
        out.into_iter().map(|p| p.view).collect()
    }

    // ---- 删除 ----

    /// `a=d`。不应答（kitty 同）。大写的字母：放置删光了的图连数据一起删。
    fn delete(&mut self, command: &Command, ctx: Context) -> Outcome {
        let what = command.letter(b'd', b'a');
        let purge = what.is_ascii_uppercase();
        let (x, y) = (i64::from(command.num(b'x')), i64::from(command.num(b'y')));
        let z = command.get(b'z').unwrap_or(0);
        let (id, number, pid) = (command.num(b'i'), command.num(b'I'), command.num(b'p'));
        let store = &self.stores[usize::from(ctx.alt)];
        // 按图删的几种：先找出是哪些图。
        let newest = store.images.iter().rev().find(|i| i.number == number);
        let newest = newest.filter(|_| number != 0).map(|i| i.seq);
        let by_image = |i: &Image| match what.to_ascii_lowercase() {
            b'i' => id != 0 && i.id == id,
            b'n' => Some(i.seq) == newest,
            b'r' => i.id != 0 && (x..=y).contains(&i64::from(i.id)),
            _ => false,
        };
        let images: std::collections::HashSet<u64> = store
            .images
            .iter()
            .filter(|i| by_image(i))
            .map(|i| i.seq)
            .collect();
        let hit = |p: &Placement| match what.to_ascii_lowercase() {
            b'a' => p.end() > 0,
            b'i' | b'n' => images.contains(&p.image) && (pid == 0 || p.id == pid),
            b'r' => images.contains(&p.image),
            b'c' => p.covers_col(i64::from(ctx.x)) && p.covers_row(i64::from(ctx.y)),
            b'p' => p.covers_col(x - 1) && p.covers_row(y - 1),
            b'q' => p.covers_col(x - 1) && p.covers_row(y - 1) && i64::from(p.view.z) == z,
            b'x' => p.covers_col(x - 1),
            b'y' => p.covers_row(y - 1),
            b'z' => i64::from(p.view.z) == z,
            _ => false,
        };
        let mut touched = self.remove_placements(ctx.alt, hit);
        // 本来就没有放置的图，按编号点名删时也删。
        if pid == 0 {
            touched.extend(images);
        }
        self.drop_unplaced(ctx.alt, &touched, purge);
        Outcome::default()
    }

    /// 删掉符合条件的放置，返回它们的图。
    fn remove_placements(&mut self, alt: bool, hit: impl Fn(&Placement) -> bool) -> Vec<u64> {
        let mut touched = Vec::new();
        self.store(alt).placements.retain(|p| {
            let gone = hit(p);
            if gone {
                touched.push(p.image);
            }
            !gone
        });
        self.dirty |= !touched.is_empty();
        touched
    }

    /// `images` 里已经没有放置的图：没有编号的（再也指不到了）一定删，有编号的 `purge` 时才删。
    fn drop_unplaced(&mut self, alt: bool, images: &[u64], purge: bool) {
        if images.is_empty() {
            return;
        }
        let store = self.store(alt);
        let placed: std::collections::HashSet<u64> =
            store.placements.iter().map(|p| p.image).collect();
        let images: std::collections::HashSet<u64> = images.iter().copied().collect();
        self.remove_images(alt, |i| {
            images.contains(&i.seq) && !placed.contains(&i.seq) && (purge || i.id == 0)
        });
    }

    /// 删图：连它的放置一起，句柄还给宿主。
    fn remove_images(&mut self, alt: bool, gone: impl Fn(&Image) -> bool) {
        let store = &mut self.stores[usize::from(alt)];
        let mut dead = std::collections::HashSet::new();
        let host = &mut self.host;
        store.images.retain(|i| {
            let gone = gone(i);
            if gone {
                dead.insert(i.seq);
                if let Some(host) = host {
                    host.free(i.handle);
                }
            }
            !gone
        });
        if !dead.is_empty() {
            let before = store.placements.len();
            store.placements.retain(|p| !dead.contains(&p.image));
            self.dirty |= store.placements.len() != before;
        }
    }

    fn drop_oldest_placement(&mut self) {
        let oldest = |s: &Store| s.placements.iter().map(|p| p.seq).min();
        let alt = match (oldest(&self.stores[0]), oldest(&self.stores[1])) {
            (Some(a), Some(b)) => b < a,
            (a, _) => a.is_none(),
        };
        if let Some(seq) = oldest(&self.stores[usize::from(alt)]) {
            let touched = self.remove_placements(alt, |p| p.seq == seq);
            self.drop_unplaced(alt, &touched, false);
        }
    }

    /// 超了配额（或张数）：先丢没有放置的，再丢放置都滚出了屏幕的，最后才是屏上的；同类里旧的先走。
    /// 刚载入的那张（`keep`）留着。
    fn enforce_quota(&mut self, keep: u64) {
        let (mut bytes, mut count) = self.usage();
        if bytes <= self.quota && count <= MAX_IMAGES {
            return;
        }
        let mut order: Vec<(u8, u64, bool, usize)> = Vec::new();
        for (alt, store) in [(false, &self.stores[0]), (true, &self.stores[1])] {
            // 每张图的等级：0 没有放置、1 只在屏幕外、2 在屏上。
            let mut rank = std::collections::HashMap::new();
            for p in &store.placements {
                let r = rank.entry(p.image).or_insert(1);
                if p.end() > 0 {
                    *r = 2;
                }
            }
            order.extend(
                store
                    .images
                    .iter()
                    .filter(|i| i.seq != keep)
                    .map(|i| (rank.get(&i.seq).copied().unwrap_or(0), i.seq, alt, i.bytes)),
            );
        }
        order.sort_unstable();
        let mut dead = std::collections::HashSet::new();
        for (_, seq, _, size) in order {
            if bytes <= self.quota && count <= MAX_IMAGES {
                break;
            }
            bytes -= size;
            count -= 1;
            dead.insert(seq);
        }
        for alt in [false, true] {
            self.remove_images(alt, |i| dead.contains(&i.seq));
        }
    }

    // ---- 屏幕的别的操作 ----

    pub fn is_empty(&self) -> bool {
        self.stores.iter().all(|s| s.placements.is_empty())
    }

    /// 行上滚、滚出去的进了历史（主屏、整行宽、从第一行开始的滚动；`bottom` 是滚动区域的最后一行，
    /// 整屏时给 `i32::MAX`）：图片跟着它们的行走，行号变成负的。历史放不下的行没了，上面的图也没了。
    pub fn scrolled_into_history(&mut self, alt: bool, by: u16, bottom: i32, history: usize) {
        for p in &mut self.store(alt).placements {
            if p.end() - 1 <= bottom || bottom == i32::MAX {
                p.view.row = p.view.row.saturating_sub(i32::from(by));
            }
        }
        self.drop_lost(alt, history, None);
    }

    /// 整屏的行下移 `by`。`pulled`：是从历史里取回了行（屏幕变高；`by` 为负 = 变矮让出了行），历史里的
    /// 也跟着；否则（RI、SD）已经全在历史里的不动。滚出屏幕底的没了（那些行也没了）。
    pub fn shifted(&mut self, alt: bool, by: i32, pulled: bool, history: usize, rows: u16) {
        for p in &mut self.store(alt).placements {
            if pulled || p.end() > 0 {
                p.view.row = p.view.row.saturating_add(by);
            }
        }
        self.drop_lost(alt, history, Some(rows));
    }

    /// 一屏上各个放置的锚点 (相对屏幕顶的行, 列)。
    pub(crate) fn anchors(&mut self, alt: bool) -> Vec<(i32, u16)> {
        let all = &self.store(alt).placements;
        all.iter().map(|p| (p.view.row, p.view.col)).collect()
    }

    /// 主屏的放置按 `place` 换到新的位置（重排用）：传入、传出都是 (相对屏幕顶的行, 列)。
    pub(crate) fn remap(
        &mut self,
        place: impl Fn(i32, u16) -> (i32, u16),
        history: usize,
        rows: u16,
    ) {
        for p in &mut self.store(false).placements {
            let (row, col) = place(p.view.row, p.view.col);
            let dr = row - p.view.row;
            (p.view.row, p.view.col) = (row, col);
            p.whole.row += dr;
            p.whole.col = col;
        }
        self.drop_lost(false, history, Some(rows));
    }

    /// 行已经不在了的放置：比最旧的历史还旧，或者在屏幕底下面。
    fn drop_lost(&mut self, alt: bool, history: usize, rows: Option<u16>) {
        let floor = -i32::try_from(history).unwrap_or(i32::MAX);
        let touched = self.remove_placements(alt, |p| {
            p.end() <= floor || rows.is_some_and(|r| p.view.row >= i32::from(r))
        });
        self.drop_unplaced(alt, &touched, false);
    }

    /// 边距围出的矩形（行、列都是闭区间）滚动：完全在里面的放置跟着动，伸出去的部分裁掉。
    pub fn region_scrolled(&mut self, alt: bool, rows: (u16, u16), cols: (u16, u16), by: i32) {
        let (top, bottom) = (i32::from(rows.0), i32::from(rows.1));
        let mut gone = std::collections::HashSet::new();
        for p in &mut self.store(alt).placements {
            let inside = p.view.row >= top
                && p.end() - 1 <= bottom
                && p.view.col >= cols.0
                && u32::from(p.view.col) + p.cols - 1 <= u32::from(cols.1);
            if !inside {
                continue;
            }
            let row = p.view.row.saturating_add(by);
            let above = top.saturating_sub(row).max(0) as u32;
            let below = (row.saturating_add(p.rows as i32) - 1 - bottom).max(0) as u32;
            p.view.row = row.max(top);
            if (above > 0 || below > 0) && !p.cut(above, below) {
                gone.insert(p.seq);
            }
        }
        if gone.is_empty() {
            return;
        }
        let touched = self.remove_placements(alt, |p| gone.contains(&p.seq));
        self.drop_unplaced(alt, &touched, false);
    }

    /// 清屏（ED 2）：屏上看得见的放置清掉，连带再没有放置的图（kitty 同）。
    pub fn clear_screen(&mut self, alt: bool) {
        let touched = self.remove_placements(alt, |p| p.end() > 0);
        self.drop_unplaced(alt, &touched, true);
    }

    /// 清历史（ED 3）：整个在历史里的清掉。
    pub fn clear_history(&mut self, alt: bool) {
        let touched = self.remove_placements(alt, |p| p.end() <= 0);
        self.drop_unplaced(alt, &touched, true);
    }

    /// 一个屏上的图全清掉（进、出备用屏）。
    pub fn clear_store(&mut self, alt: bool) {
        self.remove_images(alt, |_| true);
    }

    pub fn clear_all(&mut self) {
        self.loading = None;
        self.clear_store(false);
        self.clear_store(true);
    }

    fn store(&mut self, alt: bool) -> &mut Store {
        &mut self.stores[usize::from(alt)]
    }

    fn seq(&mut self) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        seq
    }
}

// ---- 支持哪些键 ----
// 特性查询的回答与命令真的接不接受出自同一组函数。

fn supports_action(action: u8) -> bool {
    matches!(action, b't' | b'T' | b'q' | b'p' | b'd')
}

/// 键的默认值：查询里写了默认值的键不出现在应答里。
fn default_value(key: u8) -> i64 {
    match key {
        b'f' => 32,
        b't' => i64::from(b'd'),
        b'd' => i64::from(b'a'),
        _ => 0,
    }
}

/// 动作 `action` 认得键 `key` 取 `value` 吗。
fn supports(action: u8, key: u8, value: i64, files: bool) -> bool {
    let letter = u8::try_from(value).unwrap_or(0);
    let transmit = match key {
        b'f' => matches!(value, 24 | 32 | 100),
        b't' => letter == b'd' || files && matches!(letter, b'f' | b't'),
        b'o' => letter == b'z',
        b's' | b'v' => value <= i64::from(MAX_IMAGE_SIDE),
        b'S' | b'O' => true,
        _ => false,
    };
    let display = match key {
        b'p' | b'x' | b'y' | b'w' | b'h' | b'X' | b'Y' | b'z' => true,
        b'c' | b'r' => value <= i64::from(MAX_CELLS),
        b'C' => value <= 1,
        _ => false,
    };
    match action {
        b't' | b'q' => transmit,
        b'T' => transmit || display,
        b'p' => display,
        b'd' => match key {
            b'd' => b"aincpqrxyz".contains(&letter.to_ascii_lowercase()),
            b'p' | b'x' | b'y' | b'z' => true,
            _ => false,
        },
        _ => false,
    }
}

/// 传输的键取值都认得吗。没做的值（共享内存、索引色）在这里挡下；文件传输开没开由 `load` 判
///（关着时要答得和读不到文件一样）。
fn check_load(command: &Command) -> Result<(), Failure> {
    for (key, value) in command.iter() {
        if matches!(key, b'f' | b't' | b'o') && !(value == 0 || supports(b't', key, value, true)) {
            return Err(E_UNSUPPORTED);
        }
        if matches!(key, b's' | b'v') && !supports(b't', key, value, true) {
            return Err(E_BIG);
        }
    }
    let raw = !matches!(command.num(b'f'), 100);
    if raw && (command.num(b's') == 0 || command.num(b'v') == 0) {
        return Err(E_DATA);
    }
    if command.letter(b'a', b't') == b'T' {
        check_display(command)?;
    }
    Ok(())
}

/// 放置的键。占位符（`U`）与相对放置（`P` / `Q` / `H` / `V`）没做：当普通放置画会画在错的地方，所以拒绝。
fn check_display(command: &Command) -> Result<(), Failure> {
    for (key, value) in command.iter() {
        if matches!(key, b'U' | b'P' | b'Q' | b'H' | b'V') && value != 0
            || key == b'C' && !supports(b'p', key, value, false)
        {
            return Err(E_UNSUPPORTED);
        }
    }
    Ok(())
}

// ---- 应答 ----

/// `G i=…[,I=…][,p=…]<extra> ; <message>`：只有编号和我们自己的文字。
struct Reply {
    id: u32,
    number: u32,
    placement: u32,
    quiet: u32,
    extra: String,
}

impl Reply {
    fn new(command: &Command, id: u32) -> Reply {
        Reply {
            id,
            number: command.num(b'I'),
            placement: command.num(b'p'),
            quiet: command.num(b'q'),
            extra: String::new(),
        }
    }

    fn text(&self, message: &str) -> Option<String> {
        let ok = message == "OK";
        if (self.id == 0 && self.number == 0) || self.quiet >= 2 || (ok && self.quiet == 1) {
            return None;
        }
        let mut keys = Vec::new();
        for (key, value) in [('i', self.id), ('I', self.number), ('p', self.placement)] {
            if value != 0 {
                keys.push(format!("{key}={value}"));
            }
        }
        Some(format!(
            "\x1b_G{}{};{message}\x1b\\",
            keys.join(","),
            self.extra
        ))
    }
}

impl Outcome {
    fn ok(command: &Command, id: u32) -> Outcome {
        Outcome {
            reply: Reply::new(command, id).text("OK"),
            ..Outcome::default()
        }
    }

    fn failed(command: &Command, id: u32, why: Failure) -> Outcome {
        Outcome {
            reply: Reply::new(command, id).text(why),
            ..Outcome::default()
        }
    }
}
