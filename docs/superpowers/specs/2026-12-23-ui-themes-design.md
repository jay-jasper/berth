# 界面改版：主题系统与新的界面元素（设计）

状态：待批准。讨论时的草图在 `.superpowers/brainstorm/`（不进仓库）。

## 1. 为什么做

用户要一个「现代化、个性化、好看」的界面，参考 AgentTerm（用户自己的项目）与 Rex。现在的界面：

- 侧栏是写死的一套浅灰（`berth-shell/src/nsh/mod.rs` 里 38 处 `rgb(0x…)`），终端是深色（`berth-render/src/palette.rs`
  默认 `#1e1e1e` 加 xterm 原始 16 色），两边一深一浅不协调。
- 没有内边距、圆角、阴影、悬停；按钮是文字加空格（「 + pane 」「 移除 」）。
- 颜色只能在 `config.toml` 的 `[colors]` 改终端那几项。

nsh 其实支持圆角、阴影、内边距、间距、悬停、SVG、线性与径向渐变背景、字重、隐藏系统标题栏（三平台保留系统的窗口按钮），
现在的代码一样都没用。

## 2. 目标、非目标、反目标

**目标**

1. 主题可切换：内置多套（深色、浅色都有），支持导入别人的主题（iTerm2、Ghostty、base16、Warp）与 Berth 自己的主题文件。
2. 外观分两条独立的轴：**配色**（颜色、背景）与**造型**（形状、疏密、标题栏），可以随意组合；再加字体、终端、侧栏的细节参数。
   参数多、能高度自定义。
3. 所有参数有上下限，颜色有最低对比度：怎么调、导入什么，界面都不会坏到没法用或很难看。
4. 界面元素重做：图标代替文字按钮，侧栏的行、分组、收件箱、弹层、状态行、内容区顶栏都换成新样子（见 §6）。
5. 窗口骨架三种：系统标题栏 / 融合（分栏分离）/ 紧凑（见 §5.3）。
6. 中英两种界面（已有 berth-i18n）：新加的文字都走 `tr!`，主题名、参数名都有中英。

**非目标（这次不做）**

- 标签页（一个窗口多组分屏）：用户说「之后再做」。这次内容区顶栏只放当前 pane 的信息。
- 每个 pane 用不同主题；在线主题市场、从网上下载主题。
- 终端内容背后的毛玻璃（系统 vibrancy）。
- 复杂动画：只做悬停过渡、「等你」状态点的呼吸、在干活的转圈；系统开了「减少动态效果」时都不动。

**反目标（做出来也算失败）**

- 任何内置或导入的主题、任何参数组合下文字看不清、控件找不到、窗口布局挤坏。
- 终端渲染变慢：每帧的预算不变（docs/11 的指标照旧）。
- 现有的 `config.toml`（`[colors]`、`[font]`、`[app] icon`）读不了。
- 某个平台上窗口打不开、拖不动、关不掉（隐藏系统标题栏最容易出这个问题）。
- 内置主题里抄 Rex 的配色数据：仓库是公开的，Rex 是商业软件（见 §8）。

## 3. 约束

- **仓库公开。** 内置主题的颜色要么是原创，要么来自许可证允许的配色（如 MIT 的 Nord、Solarized、Dracula、Catppuccin、Gruvbox、
  Tokyo Night），并写进第三方声明（`about.toml` 走的是 crate；这些配色要在 `packaging/about/about.hbs` 里加一段静态声明，
  像现在的 ConPTY 那样）。导入功能的测试样例只用自己造的文件。
- **三平台同等**（README 原则 1）：做不到的要写明替代，不能只做 macOS。
- **终端画布是独立的原生子视图**（macOS 的 Metal 层，Windows 的子 HWND，Linux 的 GL 区域）：系统不能给它切圆角、
  不能让它透出后面的东西。所以「浮起」造型的终端圆角与背后的渐变由我们自己的渲染器画（§5.4）。
- **nsh 能做的就交给 nsh**（侧栏、弹层、状态行、顶栏），终端画布只画终端、分隔线、变暗与圆角。
- **依赖**：许可证白名单（deny.toml）。图标用 Lucide（ISC）的 SVG，挑用到的几十个，`include_str!` 进来，写进第三方声明。
  解析 iTerm2 的 XML plist、Ghostty、base16（YAML）、Warp（YAML）不新加依赖：这几种都是扁平结构，手写小解析器；
  二进制 plist 不支持（报错说明「请导出成 XML」）。

## 4. 做法

考虑过三种，选了 ①。

1. **一套主题引擎，nsh 的部分和终端画布都用它（选定）。** 纯 Rust 的主题模块：读主题文件与导入格式，从种子颜色推出整套界面颜色，
   夹住参数、保证对比度；nsh 画的侧栏、弹层、状态行把写死的颜色换成主题里的颜色并改成新样子；终端画布用同一个主题的终端颜色，
   「浮起」造型的圆角与背后的背景由渲染器自己画。分四步交付（§9）。
2. **整个界面都由 GPU 渲染器画**：最自由，但侧栏、弹层要从 nsh 搬出来重写，输入法、读屏、系统文本框都得自己做，会丢无障碍。不合适。
3. **只在 nsh 那层做漂亮，终端区保持方的纯色**：最省事，但「晚霞 · 玻璃」只能做成配色，没有浮起的圆角卡片与背后的渐变，
   和用户选的「颜色加形状」冲突。

## 5. 设计

### 5.1 主题模型

一个**配色主题**（下称主题）由这些组成，只有 `name` 和 `seeds` 必填：

```toml
name = "晚霞"                 # 显示名
name_en = "Afterglow"         # 英文界面下的显示名（可省，省了用 name）
appearance = "dark"           # dark | light（可省：按背景亮度判断）
pairs_with_icon = "dusk"      # 与哪套程序坞图标成对（可省）

[seeds]                       # 必填三项，其余可省
background = "#150c2b"
text = "#e9e3f5"
accent = "#ff9a3c"
accent2 = "#ff5e62"           # 第二强调色（可省：由 accent 转色相得到）
success = "#4dffb5"           # 可省，省了取默认的绿、黄、红并调到和背景对比够
warning = "#ffd23f"
danger = "#ff5e62"

[backdrop]                    # 窗口背景（可省 = 纯色 background）
kind = "gradient"             # solid | gradient | image
angle = 160                   # 线性渐变角度
stops = ["#241046", "#0f0820"]
glows = [                     # 光晕（径向渐变），最多 4 个；x、y 是窗口里的相对位置 0–1，radius 是相对窗口对角线
  { color = "#ff5e6260", x = 0.0, y = 1.0, radius = 0.9 },
]
# kind = "image" 时：path = "…"、fit = "fill" | "fit" | "tile"、opacity = 0.0–1.0、blur = 0–40

[terminal]                    # 终端颜色（可省：由 seeds 推出；见下）
background = "#120a24"
foreground = "#e9e3f5"
cursor = "#ff9a3c"
selection = "#3a1c71"
palette = ["#1b1036", "#ff5e62", "…16 个…"]

[overrides]                   # 直接指定某个界面颜色（可省）：键是 §5.2 的令牌名
"bg.sidebar" = "#1b1036"
```

**令牌**（界面画的时候只用这些名字，不再出现写死的颜色）：

| 组 | 令牌 |
|---|---|
| 底色 | `bg.window`（造型为浮起时露出的那层，就是 backdrop）、`bg.sidebar`、`bg.panel`（内容区、终端外框）、`bg.raised`（卡片、选中行）、`bg.overlay`（弹层） |
| 文字 | `fg.primary`、`fg.secondary`、`fg.tertiary`、`fg.disabled`、`fg.on_accent` |
| 强调 | `accent`、`accent.soft`（胶囊、选中描边的底）、`accent2`、`accent2.soft` |
| 状态 | `status.waiting`（等你）、`status.working`、`status.done`、`status.error`、`status.idle`、`status.resting` |
| 线 | `stroke.subtle`（分隔）、`stroke.strong`（输入框、焦点外的描边）、`focus.ring` |
| 交互 | `hover`、`pressed`、`selected` |
| 阴影 | `shadow`（投影的颜色；深色主题用比底色更深或带色的） |
| diff | `diff.added`、`diff.removed`、`diff.added_text`、`diff.removed_text`（审查窗口的增删行；由 success、danger 混进背景得到，与状态色分开，免得满屏的增删行和状态抢眼） |
| 终端 | `term.background`、`term.foreground`、`term.cursor`、`term.cursor_text`、`term.selection`、`term.selection_text`、`term.search`、`term.search_active`、`term.ansi.0`…`term.ansi.15` |

**推导规则**（在 OKLCH 色彩空间里算；精确系数留给实现者，§10）：

- `bg.sidebar`、`bg.panel`、`bg.raised`、`bg.overlay`：在 `background` 的亮度上分级（深色主题逐级变亮，浅色逐级变暗），色相不变。
- `fg.secondary`、`fg.tertiary`、`fg.disabled`：`text` 向背景混合，分别约 35%、55%、70%。
- `hover`、`pressed`、`selected`：`text` 叠在底色上，透明度约 5%、9%、8%（Rex 的做法），因此任何主题都自然。
- 状态色：`waiting` = `danger` 或 `accent2`，`working` = `warning`，`done` = `success`，`error` = `danger`。
- 终端：`[terminal]` 没写时，背景取 `bg.panel`，前景取 `text`，光标取 `accent`，选区取 `accent` 混进背景约 30%；
  16 色由 seeds 生成一套与背景协调的（色相固定为红黄绿蓝紫青，亮度和饱和度对齐背景的明暗），而不是 xterm 原始色。
- `[overrides]` 最后套用。

**对比度保证**：推导和 overrides 之后，`fg.primary` 对它所在底色不足 4.5:1、`fg.secondary` 不足 3:1、终端前景对终端背景不足 4.5:1、
16 色里的前景色对终端背景不足 3:1（0 号与 8 号作为「黑」除外）时，沿亮度方向调到够为止。调过的记一条提示（§5.6）。

### 5.2 内置主题

至少 16 套，每套中英两个名字：

- **与图标成对的 9 套（原创）**：暮色 Dusk、晚霞 Afterglow、纸面 Paper、港湾 Harbor、薄荷 Mint、深海 Ocean、葡萄 Grape、墨 Ink、樱 Sakura。
  配色取自 `packaging/icons/*.svg` 各自的颜色。暮色 = 讨论里的 A，晚霞 = B，纸面 = C。
- **经典配色 7 套以上**（许可证允许的）：Nord、Solarized 深/浅、Dracula、Catppuccin Mocha/Latte、Gruvbox、Tokyo Night（实现者按许可证挑，
  每套写进第三方声明）。

【我的决定】图标只有 8 套（`packaging/icons/`，没有晚霞）：晚霞与暮色共用 `dusk` 图标（两者都取自它的配色）。
`icon_follows_theme` 遇到没有成对图标的主题（经典配色、导入的）：图标不动。

主题与**造型预设的默认搭配**：晚霞默认配「浮起」，纸面默认配「纸片」，其余默认「平铺」；用户选了造型就以用户的为准。

### 5.3 造型

造型是另一条轴，有 5 个预设，每个参数都能单独改：

| 参数 | 键 | 范围（超出按边界值） | 平铺 | 浮起 | 纸片 | 锐利 | 紧凑 |
|---|---|---|---|---|---|---|---|
| 标题栏 | `title_bar` | system / unified / compact | unified | unified | unified | unified | compact |
| 面板 | `panels` | flat / floating | flat | floating | floating | flat | flat |
| 面板间距 | `gap` | 0–16 pt | 0 | 10 | 8 | 0 | 0 |
| 圆角 | `radius` | 0–20 pt | 6 | 12 | 10 | 0 | 4 |
| 阴影 | `shadow` | none / small / medium / large | none | medium | small | none | none |
| 边框 | `border` | 0–2 px | 1 | 1 | 0 | 1 | 1 |
| 密度 | `density` | compact / standard / comfortable | standard | standard | comfortable | standard | compact |

- 圆角只写一个数，小、中、大三级按 0.5×、1×、1.6× 推出（行、按钮用小，卡片、面板用中，弹层用大），都不超过 20。
- 密度决定侧栏一行的高度（紧凑 24、标准 30、宽松 36 pt）与内边距；控件最小点击区不小于 22 pt，不随密度缩。
- **标题栏三种**：
  - `system`：现在的样子，系统画标题栏。
  - `unified`（融合）：隐藏系统标题栏（nsh `TitleBarStyle::Hidden`），系统的窗口按钮留在 nsh 报告的 `title_bar()` 区域：
    macOS 的红绿灯在侧栏左上角，Windows / Linux 的按钮在右上角，内容区顶栏让出那块宽度。内容区顶栏高 34 pt，`window_drag` 可拖动窗口，
    双击按平台惯例放大 / 还原。
  - `compact`（紧凑）：同 unified，但顶栏高度等于系统按钮的高度（约 28 pt），没有缝和阴影。
  - 侧栏放右边时，macOS 的红绿灯仍在窗口左上角：内容区顶栏左边让出它的宽度。
- 隐藏标题栏后任何一个平台上窗口不能正常拖动、放大、关闭的，那个平台就只提供 `system`（设置里不列另两项），写进 docs/06。
- 【我的决定】现在没有 Windows / Linux 机器实测，CI 冒烟只能证明窗口打得开，证明不了拖动、双击放大。所以 Windows / Linux 的默认先是
  `system`，`unified` / `compact` 可以选，设置里标「实验」；等用户在实机上验收过再改默认。

### 5.4 终端画布怎么配合造型

- 【我的决定】浮起造型下**一个窗口一张卡片**：整块终端画布（含里面的分屏）是一张圆角卡片，分屏之间仍是细分隔线，不在分屏之间留缝露出背景
  （讨论时给用户看的 B 就是这样）。`gap` 只用在侧栏与内容区之间、面板与窗口边缘之间。
- 画布总是不透明的。浮起造型下，nsh 在终端外面包一层面板视图（`bg.panel`、圆角、阴影），画布嵌在面板里，四周留 `border` 的距离。
- 画布的四个角：渲染器拿到「背后是什么」（纯色、渐变的参数、或背景图片与它在窗口里的位置）以及画布在窗口里的矩形、圆角半径，
  在圆角之外的地方画出和背后完全一样的东西，圆角之内画终端。这样不需要系统支持子视图透明或切圆角，三平台一样。
  背景图片时渲染器也加载同一张图（已有图片支持，`berth-render`），按窗口坐标取那一块。
- 分屏之间的分隔线用 `stroke.subtle`；没选中的分屏按 `inactive_dim` 变暗（0–60%，默认 25%）。
- 光标：方块 / 竖线 / 下划线，可选闪烁（`cursor_style`、`cursor_blink`）；程序用 DECSCUSR 设的优先。
- 终端内边距 `terminal_padding` 0–24 pt，默认 8。

### 5.5 字体与侧栏

| 参数 | 键 | 范围 | 默认 |
|---|---|---|---|
| 界面字体 | `ui_font` | 系统里有的字体名；找不到用系统界面字体 | 系统 |
| 界面字号 | `ui_font_size` | 11–16 | 13 |
| 终端字体、字号 | 现有 `[font] family`、`size` | 字号 6–72（现有） | 现有 |
| 终端行高 | `line_height` | 1.0–1.6 | 1.2 |
| 侧栏位置 | `sidebar_position` | left / right | left |
| 侧栏宽度 | `sidebar_width` | 160–360 pt（拖动分隔条也夹在这里） | 220 |
| 侧栏每行显示 | `sidebar_rows` | 任选：branch、port、dir、latest | branch、port、latest |
| 窗口透明度 | `window_opacity` | 0.6–1.0；只在支持的平台列出（§10） | 1.0 |
| 动效 | `motion` | on / off；系统「减少动态效果」时视为 off | on |

### 5.6 配置写法与兼容

```toml
[appearance]
theme = "晚霞"                # 内置主题名（中文或英文名都认）或 themes/ 目录里的文件名
form = "floating"            # 造型预设：flat | floating | paper | sharp | compact
icon_follows_theme = true    # 换主题时程序坞图标跟着换成成对的那套
# 下面任何一项写了就覆盖造型预设 / 主题里的值：
radius = 12
gap = 10
title_bar = "unified"
inactive_dim = 0.25
# ……其余键见 §5.3–5.5
```

- 主题文件放在配置目录的 `themes/`（`~/.config/berth/themes/`，Windows `%APPDATA%\berth\themes\`），窗口得到焦点时和配置一起重读。
- **导入**：按文件内容判断格式（plist / `base00` / `palette =` / Warp 的 `terminal_colors` / Berth 的 TOML），不看扩展名。
  解析成功后转成 Berth 的 TOML 写进 `themes/`（重名加 ` 2`），原文件不动。别家主题只有终端颜色：界面颜色由它的背景、前景、光标按 §5.1 推出。
  命令行也能导入：`berth theme import <文件>`、`berth theme ls`。
- **兼容**：现有 `[colors]` 照旧最后套到终端颜色上（覆盖主题）；`[app] icon` 照旧，`icon_follows_theme = true` 时换主题会改它（写回配置）。
  默认（没写 `[appearance]`，不管有没有配置文件）：「暮色 × 平铺」，标题栏 macOS 用 `unified`、Windows / Linux 先用 `system`（见 §5.3）。
  【我的决定】还没发过版，没有要保持旧样子的用户，所以不做一套复刻现在浅灰侧栏的「经典」主题；第一次用新版时状态行说一句
  「界面换了新主题，可在设置 → 外观里换」。
- **出错**：参数超范围、主题文件有问题、对比度被调过、导入失败，都在状态行说一句（和现在的配置警告一样，最多 20 条），用的是夹过的值；
  主题文件整个读不了就退回「暮色」。

### 5.7 外观设置页

- 设置弹层加一个「外观」页（现有的「常规」是今天的设置表单）。外观页不是通用表单，是一个专门的 nsh 视图：
  色板网格（每个主题一块，显示它的背景、强调色、名字；最后一块「＋ 导入…」打开文件选择框），造型预设的胶囊，
  滑块（圆角、间距、阴影、变暗、透明度），下拉（字体），胶囊（光标、密度、标题栏、侧栏位置、每行显示）。
- **实时套用**：在外观页改的任何一项立刻作用到当前窗口（不另做缩略预览）；「保存」写回配置，「取消」或 Esc 恢复打开时的样子。
  标题栏样式的改动要重开窗口才生效（系统限制），页面上写明。
- 键盘能走遍所有控件；控件都有读屏标签（nsh 的无障碍属性）。

### 5.8 双语

- 新增的所有文字走 `tr!`，en.toml 补英文；完整性测试照旧拦漏翻。
- 主题名：内置主题有 `name` 与 `name_en`；导入的用文件里的名字。
- 排版按英文宽度留空间（英文通常长 30–60%）：侧栏、按钮、胶囊里放不下就截断加省略号，鼠标移上去显示全文；对话框按内容伸缩，有最大宽度。

## 6. 新的界面元素

草图：`.superpowers/brainstorm/…/components.html`（讨论时给用户看过）。所有颜色、圆角、间距都取自 §5 的令牌和造型参数。

- **侧栏顶部**：融合 / 紧凑时让出系统窗口按钮的位置；「收件箱」一行带未读数胶囊（`status.waiting` 底）。
- **仓库分组**：小号大写的仓库名；右边图标按钮「＋」（新建 worktree）和「⋯」（菜单：移除等）。有警告时显示一个警告图标，
  展开看详情。
- **worktree 行**：分支图标、分支名、状态胶囊（进行中 / 待审查 / 完成，`accent.soft` 等底）。原来的「+ pane」等文字按钮进「⋯」或悬停图标。
- **pane 行**（两行）：
  - 左：20 pt 的 agent 图标块，右下角状态小点（带底色描边）。图标：Claude、Codex、Gemini 等如果其品牌规范允许就用官方标志，
    否则用带颜色的首字母方块；shell 用 `›_`。
  - 第一行：名字（截断）+ 右侧状态文字或对勾。第二行（`sidebar_rows` 控制）：agent 最新的一句话 / 端口 / 分支 / 目录，小字。
  - 选中：`bg.raised` 底加一圈 `accent` 低透明度描边（造型「纸片」时改成白色浮起加小阴影）。
  - 悬停：`hover` 底，出现图标按钮：并到右边、休眠、⋯（关闭、改名、复制 id 等）。
- **侧栏底部**：「＋ 新建 pane」和设置齿轮。
- **内容区顶栏**（融合 / 紧凑）：agent 图标、pane 名字、状态胶囊、分支；右侧图标按钮：向右分、向下分、看改动、写长消息。
  `system` 标题栏时这条也显示，只是不承担拖动。
- **弹层**（改名、设置、欢迎、粘贴确认、链接确认、恢复、远端、快捷命令）：居中对话框，`bg.overlay`、大圆角、`shadow` large；
  标题加粗，说明用 `fg.secondary`；主按钮 `accent` 底（主题允许时可以是 accent→accent2 的渐变），次要按钮 `hover` 底；
  危险操作的按钮 `status.error`。
- **收件箱**：一条一张卡片，左边 3 pt 色条表示类型（等你批准 / 提问 / 做完了 / 出错）；权限类直接带「允许 / 拒绝」按钮。
- **状态**：颜色 + 形状一起表达（色弱也分得清）：等你 = 实心圆 + 光晕呼吸；在干活 = 转圈；做完了 = 对勾；出错 = 叉；休眠 = Zz；空闲 = 空心圆。
- **状态行**：连接状态点 + 文字；配置问题、通知照现在的逻辑显示，换新样式。
- **空状态**（没有 pane）：画布中间的提示用 `fg.secondary`，快捷键用胶囊标出（照 `[keys]` 改过的键）。
- **查找框、欢迎弹层、设置表单**：换成同一套输入框、胶囊、按钮的样式。
- **审查窗口**（S3b，单独的 diff 窗口）：【我的决定】也在范围内，第 1 步就改用令牌（包括 `diff.*`），第 2 步换新样式，标题栏跟着造型设置；
  否则深色主窗口旁边还是一扇浅灰的窗口，正是这次要去掉的不协调。

## 7. 涉及的代码

- 新 crate `berth-theme`（不依赖 nsh、wgpu；只依赖 `toml`）：主题模型、内置主题、推导、对比度、夹值、导入解析、令牌表。
  `berth-client::config` 读 `[appearance]`，交给它。
- `berth-shell`：把主题令牌与造型参数传给 nsh 视图（新的 `set_theme`，类似现在的 `set_sidebar`）；`nsh/mod.rs` 的侧栏、弹层、
  表单、状态行全部改用令牌；图标 SVG；隐藏标题栏与 `title_bar()` 让位；外观页视图。
- `berth-render`：`Theme` 扩展（光标样式、变暗、行高、内边距、圆角与背景描述）；画圆角外的背景；分隔线与变暗。
- `berth-app`：`settings.rs` 从配置算出主题并下发（现有 `Event::ThemeChanged`）；外观页的实时套用与保存（用现有 `write_settings`）；
  `icon_follows_theme`。
- `berth-cli`：`berth theme import`、`berth theme ls`。
- 文档：用户指南加「外观与主题」一节（中英），README 的功能列表、`docs/06`（各平台标题栏的情况）。

## 8. 别家的东西怎么用

- **AgentTerm**（用户自己的项目）：可以照它的思路（种子推令牌、配色与造型分开、导入格式、对比度下限），Swift 代码不能直接用，按思路用 Rust 写。
- **Rex**：商业软件。只借鉴看得到的做法（界面颜色从终端背景推出、悬停是文字色叠一层很淡的透明度、侧栏行的样子），
  **不复制它的 themes.json 里的任何颜色值或主题名**。
- 经典配色只用许可证允许的，附声明。

## 9. 分几步交付（每步可用、各自审查）

1. **主题引擎与换色**：`berth-theme`、`[appearance]`、内置主题、导入（命令行）、对比度与夹值；侧栏、弹层、状态行、终端全部改用令牌
   （样子先不变，只是颜色从主题来）。老配置不变样。
2. **新的界面元素**：§6 的全部（图标、行、分组、顶栏、弹层、收件箱、状态）。
3. **造型**：标题栏三种、浮起面板、背景（渐变、光晕、图片）、渲染器的圆角背景、密度、字体、光标、变暗、侧栏位置宽度、透明度。
4. **外观页**：色板、导入按钮、预设、滑块、实时套用与保存；用户指南。

每步：单元测试 + 三平台 CI（含冒烟）+ 一次 opus 审查；本机不开窗口，外观由用户验收。

## 10. 留给实现者

- 推导的精确系数、内置主题的具体色值（照 §5.2 的来源）、造型预设的细节值（在 §5.3 的范围内）、Lucide 挑哪些图标。
- OKLCH 与对比度计算自己写（几十行），不加依赖。
- `window_opacity`：nsh 没找到窗口透明的接口，实现时逐平台确认；做不到的平台不列这一项。
- 「等你」呼吸、转圈的动效用 nsh 的动画能力；做不到的平台用静态的。
- agent 官方标志能不能用：查各家品牌规范；不确定就用首字母方块。
- 测试：推导、对比度、夹值、各导入格式（自己造的样例文件）的单元测试；渲染器圆角外背景的金样测试（`target/golden` 那套）；
  冒烟在三平台各跑一次 `unified` 标题栏。
