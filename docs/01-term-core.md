# 01 term-core：自研终端内核

状态：设计。参考实现只读不引入代码（清单见 [14](14-references.md)）。引用的外部事实都标了依据。

term-core 是纯 Rust 库：输入字节，输出网格状态和事件；不做 IO、不碰线程、不依赖任何平台 API。daemon 为每个 pane 持有一个 `Terminal`。

## 1. 模块划分（设计）

```text
term-core/src/
  scan.rs        # 字节入口：SIMD 扫描可打印 ASCII，UTF-8 增量解码
  parser.rs      # VT 状态机（14 状态）
  params.rs      # CSI 参数与冒号子参数
  dispatch/      # csi.rs sgr.rs osc.rs dcs.rs esc.rs 控制字符
  cell.rs        # 8 字节 Cell
  style.rs       # Style 与每页 style 表
  page.rs        # Page：定长行块 + 旁路表
  pagelist.rs    # PageList：滚动历史、冷页压缩
  screen.rs      # Screen（主屏/备用屏）、光标、选区锚点
  reflow.rs      # 重排
  unicode/       # 宽度表、字素断点表（生成物）+ 生成器入口
  modes.rs       # DECSET/DECRST 全表
  keys/          # 键盘编码：legacy + Kitty
  query.rs       # DA1/DA2/XTVERSION/DECRQSS/DECRQM/OSC 10-12/DSR
  delta.rs       # 脏行跟踪与 ScreenDelta 生成
  engine.rs      # TermEngine trait 与 Terminal 实现
```

`TermEngine` trait（设计）把 daemon 和具体内核隔开，便于测试替身与将来重构：

```rust
pub trait TermEngine: Send {
    /// 喂入 PTY 输出。返回本次产生的事件（标题变化、铃声、剪贴板请求、OSC 7501 记录等）。
    fn feed(&mut self, bytes: &[u8], out: &mut Vec<TermEvent>);
    /// 需要写回 PTY 的应答（DA、DSR、颜色查询、Kitty 查询……），顺序必须保持。
    fn take_replies(&mut self) -> Vec<u8>;
    fn resize(&mut self, size: GridSize, policy: ResizePolicy);
    fn snapshot(&self, region: Region) -> ScreenSnapshot;
    /// 自上次调用以来的增量；同步输出（DEC 2026）期间返回 None。
    fn take_delta(&mut self, now: Instant) -> Option<ScreenDelta>;
    fn encode_key(&self, ev: &KeyEvent) -> Vec<u8>;
    fn encode_mouse(&self, ev: &MouseEvent) -> Option<Vec<u8>>;
    fn encode_paste(&self, text: &str) -> Vec<u8>; // 按 bracketed paste 模式
    fn mode(&self, m: ModeId) -> ModeState;
    fn scrollback_stats(&self) -> ScrollbackStats;
    // 检查点不在 trait 里：`attach::checkpoint(&Terminal)` 写成一段字节（喂给同样大小的新终端就回来）与书签，
    // daemon 重启后先喂它、再接着重放 berth-pty 缓冲里之后的字节（ADR-0009，docs/03 第 4 节）。
}
```

`encode_*` 只在 daemon 里调用：客户端发送语义输入事件，由 daemon 按这里的权威模式状态编码后写入 PTY（[08](08-protocol-transport.md) 第 3.2 节）。字素切分与格宽也只在这里决定，`ScreenDelta` 显式携带结果，客户端不重算（[08](08-protocol-transport.md) 第 3.4 节）。

## 2. 字节入口与解析器

### 2.1 快路径（设计）

用 `memchr` 一类 SIMD 扫描找下一个 ESC、控制字符或非 ASCII 字节；之前的一整段可打印 ASCII 一次性写进网格，不进状态机。UTF-8 增量解码，多字节序列可以跨读取块续接。

指标要分开定义（见 [11](11-testing-perf.md)）：解析微基准（只扫描加分派）和端到端 `cat`（受 PTY、样式应用、宽度查表限制）是两个数。第三方实测 WezTerm `cat` 11 MB 用了 1,246 ms（bitdoze，2026-11-30，已确认来源，数字的测试条件待核）。

### 2.2 状态机

基于 Paul Williams 的 DEC 解析器，14 个状态（已确认：vt100.net 列出从 ground 到 sos/pm/apc string 共 14 个）。原图有两处不能照抄（已确认）：

1. 原图把 `:`（0x3A）当错误转入 csi ignore，会吃掉 `CSI 4:3 m`（波浪下划线）和 `38:2::r:g:b`（冒号子参数）。Berth 把 `:` 当子参数分隔符。
2. 原图按 8 位 C1 设计。UTF-8 下 0x80–0x9F 是 UTF-8 续字节，不解释为 C1；C1 只接受 `ESC` + 0x40–0x5F 的 7 位形式。

```mermaid
stateDiagram-v2
  [*] --> Ground
  Ground --> Escape: ESC
  Escape --> EscapeIntermediate: 0x20-0x2F
  EscapeIntermediate --> Ground: 0x30-0x7E esc_dispatch
  Escape --> Ground: 0x30-0x7E esc_dispatch
  Escape --> CsiEntry: 左方括号
  Escape --> OscString: 右方括号
  Escape --> DcsEntry: P
  Escape --> SosPmApcString: X 或 ^ 或 下划线
  CsiEntry --> CsiParam: 数字 分号 冒号
  CsiEntry --> CsiParam: 0x3C-0x3F（私有标记）
  CsiEntry --> CsiIntermediate: 0x20-0x2F
  CsiParam --> CsiParam: 数字 分号 冒号
  CsiParam --> CsiIntermediate: 0x20-0x2F
  CsiParam --> CsiIgnore: 0x3C-0x3F 之后又出现
  CsiIntermediate --> CsiIgnore: 0x30-0x3F
  CsiEntry --> Ground: 0x40-0x7E csi_dispatch
  CsiParam --> Ground: 0x40-0x7E csi_dispatch
  CsiIntermediate --> Ground: 0x40-0x7E csi_dispatch
  CsiIgnore --> Ground: 0x40-0x7E
  DcsEntry --> DcsParam
  DcsEntry --> DcsIntermediate
  DcsParam --> DcsIntermediate
  DcsEntry --> DcsPassthrough: 0x40-0x7E hook
  DcsParam --> DcsPassthrough: 0x40-0x7E hook
  DcsIntermediate --> DcsPassthrough: 0x40-0x7E hook
  DcsEntry --> DcsIgnore
  DcsPassthrough --> Ground: ST unhook
  DcsIgnore --> Ground: ST
  OscString --> Ground: ST 或 BEL osc_dispatch
  SosPmApcString --> Ground: ST
```

任何状态下，CAN（0x18）、SUB（0x1A）回到 Ground；ESC 开始新序列（图中不逐条画出）。

**落地（S4a 计划 2，`crates/term-core/src/parser.rs`）**，与上图的出入：

- APC 单独一个状态（要收数据，S4c 的图片从这里进）；SOS / PM 仍然只吞不分派。一共 15 个状态。
- DCS 不是 hook / put / unhook 三段，而是**头走完之后把数据攒到 ST，一次分派**（`dcs_dispatch`）：S4a 里的 DCS
  （DECRQSS、XTGETTCAP）都很短；S4c 要流式时再拆。头不合法的（参数之后又来私有标记等）吞到 ST。
- 字符串状态里的 ESC 先看下一个字节：是 `\` 就结束（ST），否则字符串作废、从这个 ESC 起是新序列。
  BEL 只结束 OSC（xterm 的写法）；在 DCS / APC 里它是数据。
- 序列走到一半来了非 ASCII 字节：序列作废，这个字节按普通文字处理（不吞字、不留下半个 UTF-8 字符）。
- 上限：CSI 参数 32 个（多的丢弃并置溢出标记）、中间字节 2 个、OSC / DCS / APC 的数据各 4096 字节；
  超限的整条丢弃，不截断分派。
- 「怎么分块都得到同一串动作」由 `fuzz/fuzz_targets/parser.rs` 守着。

### 2.3 参数与子参数（设计）

```rust
/// CSI 参数。扁平存储，冒号分隔的子参数用位掩码标记「与前一个值同组」。
pub struct Params {
    values: [u32; Params::MAX],   // 超出上限的参数丢弃并置 overflow
    colon_mask: u32,              // 第 i 位为 1 表示 values[i] 是 values[i-1] 的子参数
    len: u8,
    overflow: bool,
}
impl Params {
    pub const MAX: usize = 32;    // 上限防 DoS；值是 Berth 的设计选择
    pub fn groups(&self) -> impl Iterator<Item = ParamGroup<'_>>; // 一组 = 主参数 + 其子参数
}
pub struct ParamGroup<'a> { pub main: u32, pub sub: &'a [u32] }
```

空参数记为 0（`CSI ;5H`），`38:2::r:g:b` 中间的空子参数保留为 0 并按 SGR 规则解释。单个 OSC 字符串、DCS 数据都有长度上限（默认 OSC 4096 字节起，OSC 52 和 7577 另有自己的上限，见 [02](02-protocols.md)），超限整条丢弃。

### 2.4 分派接口（设计）

```rust
pub trait Perform {
    fn print(&mut self, text: &str);                 // 已合并的一段文本，带字素与宽度处理
    fn execute(&mut self, byte: u8);                 // C0 控制字符
    fn csi(&mut self, params: &Params, inter: &[u8], private: Option<u8>, fin: u8);
    fn esc(&mut self, inter: &[u8], fin: u8);
    fn osc(&mut self, payload: &[u8], term: OscTerminator);
    fn dcs_hook(&mut self, params: &Params, inter: &[u8], fin: u8);
    fn dcs_put(&mut self, byte: u8);
    fn dcs_unhook(&mut self);
    fn apc(&mut self, payload: &[u8]);               // Kitty 图形协议：首版只解析并丢弃
}
```

SGR 全集（含下划线样式 `4:0..5`、下划线颜色 `58/59`、`38/48` 的冒号与分号两种写法）在 `dispatch/sgr.rs`，用例对照 esctest2。

**落地（S4a 计划 2）**：现在的 `Perform` 是 `print(char)`、`execute`、`csi_dispatch`、`esc_dispatch`、`osc_dispatch`、
`dcs_dispatch`（头 + 完整的数据）、`apc_dispatch`（批量的 `print(&str)` 快路径在 S4b）。SGR 在 `src/sgr.rs`：
`apply` 把参数应用到画笔上，`params_of` 把画笔写回参数串——XTREPORTSGR 的应答与 attach 的重画用的是同一份，
并且有测试保证「写出去的每一种写法自己都认得」。单元格属性是一个 `u16` 的位标志加下划线样式与下划线颜色。

## 3. 单元格：8 字节

> **已落地（S4b 计划 2，2026-12-15，`src/cell.rs`）**，布局与下面的设计不同：内容 24 位、簇标志 1、宽度 2、保护 1、超链接编号 12、
> 样式编号 24，正好 64 位。没有超链接旁路表、没有引用计数（攒够一批扫整屏回收）、没有「仅背景色」的内容标签；OSC 133 标在行上，
> 不标在格上。样式表与簇池现在是每块屏幕一份，分页在计划 3。下面是当初的设计，留作依据。

原方案的 16 字节 `PackedCell` 被推翻（已确认）：没有给下划线颜色（SGR 58）留位置；OSC 8 超链接只有一个标志位却没有 URI 的存放处；并且是 Ghostty 8 字节 cell 的两倍。Ghostty 的 `Cell = packed struct(u64)` 已在源码中确认（`src/terminal/page.zig`），样式去重到每页的 style 表，超链接和字素放进每页旁路表。

Berth 同样用 8 字节，字段分配是自己的设计：

```rust
/// 8 字节单元格。位布局（低位在前）——设计，实现时以测试固定。
///  0..2   content_tag : 0 = 单码点, 1 = 字素簇（content 是页内字素池索引）,
///                       2 = 仅背景色（调色板）, 3 = 仅背景色（RGB）
///  2..26  content     : 24 位，按 content_tag 解释（码点 21 位 / 池索引 / u8 调色板 / RGB24）
/// 26..42  style_id    : 16 位，页内 style 表索引，0 = 默认样式
/// 42..44  width       : 0 = 窄, 1 = 宽字符头, 2 = 宽字符尾（占位）, 3 = 跨行宽字符头
/// 44..45  hyperlink   : 1 = 此 cell 有 OSC 8 超链接（URI 在页内超链接表）
/// 45..46  protected   : DECSCA 保护
/// 46..48  semantic    : 0 = 输出, 1 = 提示符, 2 = 用户输入（OSC 133 按 cell 标注）
/// 48..64  reserved
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Cell(u64);

impl Cell {
    pub const EMPTY: Cell = Cell(0);
    pub fn codepoint(self) -> Option<char>;
    pub fn grapheme_index(self) -> Option<GraphemeIdx>;
    pub fn style_id(self) -> StyleId;
    pub fn width(self) -> CellWidth;
    pub fn has_hyperlink(self) -> bool;
}
```

样式放进 style 表，cell 里只存 16 位 id：

```rust
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub underline_color: Color,        // SGR 58/59；Neovim 诊断波浪线要用
    pub underline: UnderlineStyle,     // None/Single/Double/Curly/Dotted/Dashed（SGR 4:n）
    pub flags: StyleFlags,             // bold faint italic blink inverse invisible strike overline
}
pub enum Color { Default, Palette(u8), Rgb(u8, u8, u8) }
```

页内 style 表是引用计数的去重集合（参考 Ghostty `ref_counted_set.zig`），16 位 id 最多 65,535 种样式；用满时拆页（设计）。

## 4. Page 与 PageList

### 4.1 Page（设计）

```rust
pub struct Page {
    cells: Box<[Cell]>,              // rows × cols，行主序
    rows: Box<[RowMeta]>,
    styles: StyleTable,              // 引用计数去重
    graphemes: GraphemePool,         // 字素簇的额外码点，按 cell 索引
    hyperlinks: HyperlinkTable,      // cell 偏移 -> uri id；uri 去重
    cols: u16,
    used_rows: u16,
}
pub struct RowMeta {
    pub wrapped: bool,               // 此行因折行延续到下一行（重排用）
    pub wrap_continuation: bool,     // 此行是上一行的延续
    pub semantic: RowSemantic,       // OSC 133 行级标记：提示符起点 / 命令输出起点 / 退出码
    pub dirty: bool,
}
```

页大小随列宽决定（设计）：目标每页约 64 KiB 的 cell，`rows_per_page = max(16, 64 KiB / (cols × 8))`。120 列时每行 960 B，约 68 行；200 列时 1,600 B，约 40 行（对比 16 B cell 时 200 列一行 3.2 KB，只能放约 20 行——原方案「64 KB 定长页」的页元数据占比问题，已确认算术）。

### 4.2 PageList 与滚动内存（设计）

> **没有照下面做（S4b 计划 3，2026-12-15）**：屏幕仍是 `Grid`，历史是成块的紧凑行（`src/history.rs`），不用 PageList、不用通用压缩；
> 理由与实测见 S4b 规格 5.4。下面是当初的设计。

```rust
pub struct PageList {
    pages: VecDeque<PageSlot>,       // 最旧在前
    active_rows: u16,                // 视口行数；最后 active_rows 行永远是热的
    byte_cap: usize,                 // 每个 pane 的滚动上限，按字节算（压缩后）
    bytes_used: usize,
}
enum PageSlot {
    Hot(Page),
    Cold(ColdPage),                  // 已压缩
}
pub struct ColdPage {
    cols: u16, rows: u16,
    payload: Box<[u8]>,              // 见下
    row_meta: Box<[RowMeta]>,
}
```

冷页压缩流水线（设计；压缩倍率 5 倍为估算）：

1. 裁掉每行行尾的空白 cell（默认样式的空 cell），记录每行有效列数；
2. cell 流改存成 run（相同 style 的连续 cell 合并），style 表原样随页保存；
3. 整页用 LZ4 或 zstd 压缩（首选 zstd 低级别；待基准选定）；
4. 翻看时按页解压，用一个小的热页缓存（LRU，默认 8 页，设计）。

淘汰：超过 `byte_cap` 时整页从最旧端淘汰，O(1)。滚动上限按字节而非行数，原因见 [11](11-testing-perf.md) 的内存预算。

**落地（S4a 计划 4，`src/history.rs`）**：Page / PageList 在 S4b；现在的滚动历史是一个按行的队列，接口是之后要保留的那一套。

- 只有主屏产生：整屏的滚动区（上边距在第一行）往上滚出去的行进历史；备用屏、局部滚动区不进。
- 每行存成紧凑的样子：文字、每格的字节数、样式 run、行的标记（软换行、OSC 133 的标记）。行尾默认样式的空白不存。
- 上限按实际占用的字节（默认 16 MiB，`Terminal::with_scrollback` 可改）；超了从最旧的一端整块（约 64 KiB）丢。`ED 3` 清空。
- resize：主屏变矮时让出来的行进历史，变高时从历史取回（光标所在的行保住）。历史里的行不重排（宽度是存的时候的）。
- 读：`TermEngine::scrollback()`（行数与字节数）、`history_row(i)`（0 = 最旧）。`berth pane capture --lines N` 用它拿
  屏幕上面的 N 行（不带 `--lines` 只有屏幕）。窗口里翻看历史（S5a 计划 1）用绝对行号：
  `Terminal::history_range()` 给 `first` / `end` / `epoch`，同一个 `epoch` 里一个行号的内容不变；取回行、清空之后 `epoch` 加一。

### 4.3 Screen 与 alt screen

- `Terminal` 持有 `primary: Screen` 和 `alt: Screen`；模式 1049 / 1047 / 47 切换，1049 同时保存/恢复光标（设计，行为按 xterm 手册，待 esctest2 校验）。
- 备用屏：没有滚动历史、不记 OSC 133、不重排（设计；与 xterm 备用屏的通行行为一致，待 esctest2 校验）。
- 光标状态（位置、样式、属性、charset、origin、wrap pending）在每个 Screen 内保存。

**落地（S4a 计划 2，`src/screen.rs`）**：

- DECSC / DECRC（以及 SCOSC / SCORC、`?1048`）保存位置、画笔（含保护属性）、字符集、原点模式、待换行；
  主屏、备用屏各一份。自动换行不在保存的范围里（xterm）。`?1049h` 保存光标用的就是主屏的这一份（xterm 里没有另外的位置）。
- 原点模式（DECOM）下，CUP / HVP / VPA、光标位置报告、矩形操作与查询的行列都从上、左边距算起。
- 软复位（DECSTR，以及 DECSCL 附带的）：模式、边距、画笔、字符集、保护、保存的光标回到默认；屏幕上的字、
  光标的位置、鼠标 / 括号粘贴 / 焦点 / 备用屏 / 键盘协议不动。
- 「待换行」状态被哪些操作取消、被哪些保留，列在 `src/screen.rs` 文件头的表里（擦除与字符编辑取消它；已在最后一列的制表符保留它）。
- 制表位（`src/tabs.rs`）两个屏共用，按最大宽度留着、不随窗口变窄而丢；字符集（`src/charset.rs`）实现了 DEC 特殊图形，别的当 ASCII。
- 保护有两种：SPA / EPA 的保护区挡普通擦除，DECSCA 的保护挡选择性擦除（DECSED / DECSEL）；最近打开的那种说了算。
- resize 不重排：变窄截断、变宽补空；主屏变矮保住光标所在的行，备用屏只夹紧光标；尺寸没变时什么都不动。
- 不做：80 / 132 列切换、一致性级别的模拟。

**落地（S4a 计划 6，`src/screen.rs`、`src/rect.rs`）**：

- 左右边距（`?69` 开着时 `CSI Pl ; Pr s`；关着时不带参数的 `CSI s` 仍是保存光标）：写字到右边距折回左边距；滚动、
  行与字符的插入删除只动边距围出的矩形，滚出去的不进历史。光标从边距里面出发才受约束。回车回第一列，
  原点模式下才回左边距（xterm 413 起的默认）。软复位、DECALN、改尺寸把边距放回整行。
- 列操作：DECIC / DECDC、DECFI / DECBI、SL / SR。
- 矩形：DECFRA / DECERA / DECSERA / DECCRA 填充、擦除、选择性擦除、复制；DECCARA / DECRARA 改、翻转属性
  （粗体、下划线、闪烁、反显），范围由 DECSACE 定。不在原点模式时不看边距。
  已知缺口：流模式不该碰从没写过字的格子，现在的单元格分不出它与空格，一并改了（S4b）。
- 反向折行：`?45` 只穿过折行折出来的行，`?1045` 不管是不是、到上边距绕到下边距；都要开着自动换行。
- attach 回放这些状态（重画期间边距关着）。外层终端不认左右边距时，用了它的全屏程序（声明支持后 tmux 会用）
  在外层会画乱——和 2027 一样是已知限制。
  另外三处不回放的小状态：行的折行标记（attach 之后 `?45` 退不回 attach 之前折的行）；边距模式关掉那一刻正好
  待换行的光标；只认「`CSI s` = 保存光标」的外层终端会把设边距当成保存光标，盖掉回放的那份。
- 收窄了左右边距时折行不记「这一行和下一行本是一行」（那个标记是给重排用的，指整行），所以 `?45` 也穿不过边距里折的行；
  xterm 能穿过。

## 5. 重排（reflow）

只对主屏的普通行有效；Claude Code、Codex、Neovim 这类按 PTY 宽度布局的全屏 TUI 无法重排（原理性结论：这些程序自己按 PTY 宽度定位光标绘制，终端拿到的不是可重排的文本流），见 [08](08-protocol-transport.md) 的尺寸协商。

算法（设计，参考 Alacritty `grid/resize.rs` 的思路，不引入代码）：

```mermaid
flowchart TD
  A["resize(new_cols)"] --> B{"alt screen?"}
  B -- 是 --> C["只调整网格，不重排；光标夹紧"]
  B -- 否 --> D["按 wrapped 把物理行合并成逻辑行"]
  D --> E["记录光标与选区锚点的 (逻辑行, 列偏移)"]
  E --> F["按新列宽重新切分；宽字符不允许卡在行尾，必要时留一个占位 cell 并标 spacer"]
  F --> G["重算光标与选区锚点"]
  G --> H["可见窗口立即完成；更早的滚动页在后台分块重排，用 generation 号保证翻页时看到一致内容"]
```

边界：`wrap pending` 状态的光标、OSC 8 超链接跨行、OSC 133 行标记随逻辑行移动。重排整体在 P3（[12](12-roadmap.md)）：先做全量同步重排并限制最大耗时（估算，需测），后台分块重排之后再做。

## 6. Unicode：宽度、字素与 Mode 2027

- 自己从 UCD 生成宽度表和字素断点表，并**锁定 Unicode 版本**；具体版本号在落地时由 ADR 记录（待定）。生成器放在 `term-core/tools/gen-unicode`，生成物入库并有测试保证可复现（设计）。
- 默认按保守的 wcwidth 兼容宽度计算。程序打开 Mode 2027（`CSI ? 2027 h`）后才按字素簇计算宽度，规范见 contour 的 terminal-unicode-core（已确认来源）。原因：程序算宽度用的是它自己的 libc 或 Node `string-width`，一律锚定最新 Unicode 反而可能和老程序对不上（设计判断）。
- emoji 变体选择符（VS15/VS16）、ZWJ 序列、区域指示符、组合字符都在字素簇规则内处理；单独处理 VS16 把窄 emoji 变宽的情形（待 spike 对照主流终端）。
- 模糊宽度（East Asian Ambiguous）：设置项，默认窄。

**落地（S4a 计划 5，`src/unicode/`，[ADR-0017](decisions/ADR-0017-unicode-version.md)）**：

- 版本锁定在 Unicode 18.0.0。`tools/gen-unicode` 从 UCD 生成 `unicode/tables.rs`（宽、零宽、字素断点属性、
  Extended_Pictographic、Indic_Conjunct_Break、变体序列的基字符，都是有序的区间表）；CI 的 conformance 任务按
  校验和取 UCD 并核对「入库的表 = 生成器的输出」。生成器不在仓库的 `term-core/tools/` 下而在顶层 `tools/`，和别的工具放一起。
- 默认（模式 2027 关）：`unicode/width.rs` 的 `char_width`，每个码点各算各的——零宽的并进前一格，
  East Asian Width 为 W / F 的占两格，其余一格。0x300 以下不查表。哪些算零宽照 glibc 的 `wcwidth`
  （Mn、Me、Default_Ignorable_Code_Point、谚文的中声与终声；软连字符一格、初声填充符两格）：程序多半拿它算。
- 字素簇断点：`unicode/grapheme.rs`，一次喂一个码点的状态机（UAX #29 的 GB3–GB13，GB9c 用 Unicode 18 的写法），
  UCD 的 GraphemeBreakTest 全过。
- 模式 2027（`CSI ? 2027 h`，规则按 terminal-unicode-core）：不断开的码点并进刚写下的那一格，光标不动；
  簇该变宽时（VS16 接在能按 emoji 呈现的基字符后面、并进来的码点自己是宽的、区域指示符凑成一对）把那一格改成宽的，
  在最后一列放不下就整个搬到下一行。VS15 不改宽度。簇只在紧接着写字时延续，任何控制字符、转义序列都让它作废。
  软复位与全复位关掉这个模式。
- 渲染器整簇塑形（2026-12-21，[05](05-renderer.md) 第 4 节）；没打开模式 2027 时拆在相邻几格里的国旗、肤色、ZWJ 序列也合起来画；模糊宽度没有设置项（恒为窄）；
  一格里的簇最多 31 字节，更长的序列后面的码点丢弃。
- `berth attach`：重画之前先把外层终端的 2027 设成和 pane 一样（开或关都明说），重画期间关掉自动换行——外层终端
  不认 2027（或 Unicode 版本不同）时，行尾的簇会画乱，但不会折行把屏幕顶上去。detach 时一律关掉 2027：
  默认开着这个模式的外层终端会被留在「关」上（要恢复得先用 DECRQM 问一遍原值，attach 端还没有这条读回的路）。

## 7. 模式表

SM / RM / DECSET / DECRST 由 `modes.rs` 的一张静态表驱动，DECRQM（`CSI Ps $ p`、`CSI ? Ps $ p`）的应答也出自它
（S4a 计划 2 落地）。表里三种条目：

- **可切换**（真的实现了）：ANSI 4（IRM）、20（LNM）；DEC 1（应用光标键）、5（整屏反显）、6（原点）、7（自动换行）、
  12（光标闪烁）、25（光标可见）、47 / 1047 / 1049（备用屏，见 4.3）、66（小键盘应用模式，同 `ESC =` / `ESC >`）、
  1000 / 1002 / 1003（鼠标）、1004（焦点）、1006 / 1015（鼠标编码）、2004（括号粘贴）、
  2026（同步输出：超时 150 ms，期间 daemon 暂停发 ScreenDelta，见 [02](02-protocols.md)）。
- **固定不变**（如实报「永久置位 / 永久复位」）：十几个现代终端都不实现的 ANSI 模式、SRM（我们从不本地回显）、
  DEC 3（80 / 132 列：尺寸由窗口定）、4（平滑滚动）、8（按键重复）、
  2027（字素簇宽度，S4a 计划 5 之前是关的，见第 6 节）、9001（win32-input-mode：ConPTY 会请求，我们不用这种编码）。
- **动作**：`?1048`（保存 / 恢复光标）。

表里没有的模式，置位复位都忽略，DECRQM 答「不认识」（0）。**没实现的模式不报成可切换**——程序问了就该得到真话，
哪怕因此有几条一致性用例不过。XTSAVE / XTRESTORE（`CSI ? Pm s` / `CSI ? Pm r`）记下、恢复可切换模式的值。

### 7.1 查询的应答（S4a 计划 3 落地，`src/reports.rs`）

原则：每一条应答都是程序可以依赖的事实。没实现的能力不声称有；宿主没告诉过的量不编；程序之前写进来的文字不送回输入。

| 查询 | 应答 |
|---|---|
| DA1（`CSI c`、DECID） | `CSI ? 62 ; 6 ; 22 c`：VT220 一类，选择性擦除、ANSI 颜色 |
| DA2（`CSI > c`） | `CSI > 1 ; 277 ; 0 c`：类别同上；277 是「相当于 xterm 的哪个补丁级别」——vim 在 >= 277 时自动用 SGR 鼠标、>= 141 时发 XTGETTCAP |
| DA3（`CSI = c`） | `DCS ! \| 00000000 ST` |
| XTVERSION（`CSI > q`） | `DCS > \| Berth <版本> ST` |
| DSR（`CSI 5 n`、`CSI 6 n`、`CSI ? 6 n`） | 状态正常；光标位置（原点模式下相对区域）。应答的形状跟着报的类别走：DECXCPR 不带页号 |
| DEC 的各种状态（`CSI ? 15 / 25 / 26 / 53 / 55 / 56 / 62 / 63 / 75 / 85 n`） | 如实报「没有这个设备 / 就绪」 |
| DECRQM | 见上面的模式表 |
| DECRQSS（`DCS $ q … ST`） | SGR、DECSTBM、DECSCUSR、DECSCA、DECSCL 的当前值；不认识的答无效，**不带请求的原文** |
| XTGETTCAP（`DCS + q … ST`） | 只答终端名、颜色数、真彩；其余答没有，同样不回显 |
| 文字区大小（`CSI 18 t`、`19 t`） | 行列数 |
| 像素大小（`CSI 14 t`、`16 t`） | 宿主用 `set_cell_pixels` 告诉过单元格多大才答 |
| 矩形校验和（DECRQCRA）、矩形的属性（XTREPORTSGR） | 见 4.3 |
| 标题报告（`CSI 20 t`、`21 t`）、窗口的状态与位置、会动窗口的操作 | 不答、不做 |

键盘、鼠标、焦点的编码见 [02](02-protocols.md) 第 5 节与 `src/keys/`、`src/mouse.rs`：鼠标没开上报时 `encode_mouse` 返回 `None`（事件归窗口自己）。

## 8. 协议清单

**必须在 P2 完成**（初稿缺项。agent CLI 启动时会探测它们、答错会降级或显示异常，这一点待 P0 信号调研的录制确认，见 [15](15-agent-signals.md)）：

| 类别 | 内容 |
|---|---|
| 查询与应答 | DA1、DA2、XTVERSION、DECRQSS、DECRQM、OSC 10/11/12 颜色查询、DSR 光标位置；应答写进 PTY 写队列，顺序不能乱 |
| 键盘 | legacy 编码；Kitty 键盘协议（CSI u，标志栈 push/pop/query），见 [02](02-protocols.md) |
| 鼠标 | X10/1000/1002/1003，SGR 1006 |
| 剪贴板 | OSC 52：默认只写不读；读需要用户确认或白名单 |
| 通知 | OSC 9、OSC 777、OSC 99（Kitty 通知协议，支持 subtitle 与通知 ID；cmux 三者都处理，已确认）；解析结果交给 daemon 的统一通知管线，按不可信文本处理（[16](16-attention.md) 第 4 节） |
| 超链接 | OSC 8（URI ≤ 2048 字节；打开时的协议白名单见 [02](02-protocols.md) 第 6 节） |
| 语义块 | OSC 133 A/B/C/D（见 [02](02-protocols.md)） |
| agent 协议 | OSC 7501（状态）、OSC 7577（resume） |
| 标题与 cwd | OSC 0/2、OSC 7 |

**落地（S4a 计划 4，`src/osc.rs`、`palette.rs`、`links.rs`）**：

| OSC | 做了什么 | 谁在用 |
|---|---|---|
| 0 / 2，`CSI 22 / 23 t` | 标题；标题栈（深 10） | daemon 记进 pane 的状态 |
| 7 | `file://host/path` → `TermEvent::Cwd { host, path }`（百分号解码；带控制字符或 `..` 的丢弃） | 还没人用（S5） |
| 4、10–12、104、110–112 | 调色板项与前景 / 背景 / 光标色的设置、查询、复位；写法认 `rgb:` 与 `#`，不认颜色名 | 设了的随屏幕帧到窗口、盖在主题上画；没设过时查询答的是窗口的主题色（订阅时告诉 daemon 的） |
| 8 | 超链接：单元格带链接编号，表最多 4096 条，没人引用的定期清掉 | 协议把它送到窗口的镜像；点击打开在 S5 |
| 52 | 写：`TermEvent::Clipboard { selection, data }`（最多 100 KiB）；读（`?`）丢弃 | 还没人用（S5） |
| 133 | A / B / C / D → `TermEvent::Mark` 与行上的标记（随行进历史） | 还没人用（S5 的命令块） |
| 9、777、99、7501 | 同以前 | 通知管线、agent 状态 |

程序给的内容一律当不可信：进事件之前剥控制字符、限长，超限整条丢弃；颜色查询的应答只有我们自己格式化的数字，
没有哪条路径把程序给的字节送回它的输入。

终端图片（Kitty 图形协议，S4c）：内核（`src/graphics/`）、daemon、窗口（[05](05-renderer.md) 第 5.1 节）都已落地；Windows 上只收直接传的图（按文件传的不读），ConPTY 是否透传待实机验收。
没有声明能画图片的窗口连着时图片命令忽略、不应答，程序判定为不支持。内核管：命令解析与分块、图片与放置的账本
（主屏、备用屏各一份）、编号、删除、配额（两个屏合计 256 MiB，先丢没放置的）、光标、跟着文字滚动与进历史、应答与特性查询。
它不碰像素：解压、核对尺寸、读文件、存字节由宿主的 `ImageHost` 做。边距里的滚动把伸出去的部分裁掉。
不做：动画、共享内存传输、Unicode 占位符、相对放置、索引色（答 `EINVAL`，特性查询里不出现）。规格见
`docs/superpowers/specs/2026-12-14-s4c-kitty-graphics-design.md`。

首版不做：sixel、连字。

**落地顺序（S4）**：S4a 协议面（先测试设施，再解析器与屏幕操作、查询与键盘鼠标、OSC 与滚动历史、Unicode）→ S4c 终端图片 → S4b 数据结构（8 字节单元格、Page / PageList）。「对不对」由三样东西回答，入口见 [11](11-testing-perf.md) 第 1 节：回放语料、与对照内核的比对、esctest2。

## 9. 脏行与 ScreenDelta

每行有脏位；按帧（daemon 侧节流，默认与客户端显示节奏解耦，见 [08](08-protocol-transport.md)）生成增量：滚动用单独的操作编码（`ScrollRegion { top, bottom, n }`），其余是整行替换的行补丁，带显式的字素簇格宽（`RunLayout`）和按订阅的样式、超链接字典（[08](08-protocol-transport.md) 第 3.4 节）。参考 mosh 的状态同步思路（`src/terminal/terminaldisplay.cc`，已确认存在，只读）。DEC 2026 同步期间不产出 delta，超时 150 ms 强制恢复。

## 10. 与测试的关系

- `term-core` 无 IO，所有行为可在无界面测试里跑：喂字节、比网格哈希（[11](11-testing-perf.md)）。
- 每个 `dispatch` 处理器都要有对应的 esctest2 用例或回放语料出处，写在测试名里（设计）。
