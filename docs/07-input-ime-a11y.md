# 07 输入、IME、剪贴板与无障碍

状态：设计。画布是自绘的，这四件事系统不会替我们做，每个平台都要自己实现客户端接口。这里的 API 名称来自各平台公开文档；标注为「待验证」的是需要 spike 或逐条核对。

自绘 UI 最容易翻车的六处：文本编辑、IME、选区、滚动惯性、高 DPI、无障碍。分工上的对策：多行 Compose 输入、批注框、设置这类真正的文本编辑**一律用 nsh 的 Input**（macOS 是 NSTextView，Linux 是 GtkTextView，Windows 是 nsh 自己的编辑器 + IMM32，已确认），不自己写编辑器。给 agent 写长提示的 Compose 框（[09](09-ui-blocks.md) 第 2 节）也是 nsh Input：中文长文本在系统文本控件里编辑，比在终端里经 IME 逐字送进 TUI 稳得多，这也是绕开终端内 IME 边界情况的主要手段。Windows 上 nsh Input 不是系统控件，新版微软拼音走 TSF，所以 P0 要单独验证；不通过时 Windows 改用系统 RichEdit 控件（原生支持 TSF）作退路（[06](06-shell-nsh.md) 第 4 节）。画布里只保留终端必须的部分：IME 预编辑、按 cell 的选区（含矩形选区、双击选词）、惯性滚动、DPI 重建、无障碍文本。

## 1. 统一的输入模型

```rust
/// 宿主视图把平台事件翻译成这些，交给 InputHandler。
pub enum InputEvent {
    Key(KeyEvent),                 // 未被 IME 消费的按键
    Text(String),                  // IME 提交或普通字符输入（已是最终文本）
    Preedit(Preedit),              // 预编辑串更新（画在光标处，不写 PTY）
    PreeditEnd,
    Mouse(MouseEvent),             // 位置为 cell 坐标 + 像素偏移
    Wheel(WheelEvent),             // 精确（触控板）与步进（滚轮）区分
    Paste(String),                 // 来自剪贴板
    DropFiles(Vec<PathBuf>),       // 拖放：转成（带转义的）路径文本
    FocusChanged(bool),            // 若模式 1004 开，写 CSI I / CSI O
}
pub struct Preedit { pub text: String, pub cursor: Option<(usize, usize)>, pub segments: Vec<PreeditSegment> }

pub trait InputHandler {
    fn handle(&mut self, ev: InputEvent) -> InputResult;     // 内部：快捷键分发（06 第 6 节）→ 作为 PaneInput 发给 daemon
}
```

规则（设计）：

1. 按键先给 IME。IME 没消费的才构造 `KeyEvent`（客户端按平台 API 填好 `shifted`、`base_layout`），查外壳快捷键表，没命中就作为 `PaneInput` 发给 daemon；**编码在 daemon 完成**，按 term-core 里权威的 Kitty / legacy 模式状态（[02](02-protocols.md) 第 5 节、[08](08-protocol-transport.md) 第 3.2 节）。
2. IME 提交的文本作为 `Text` 发给 daemon，由 daemon 以 UTF-8 写入 PTY（不走键盘协议编码，Kitty 的「附带文本」标志开启时才附带）。
3. 预编辑串**只在客户端画**，不进 term-core、不进 PTY；画在光标 cell 处，带下划线和选中段高亮。
4. 候选窗定位用「光标所在 cell 的屏幕矩形」，由宿主视图随每次光标移动、滚动、缩放更新。
5. 组合期间退格、回车、空格、方向键归输入法；外壳快捷键不触发（终端视图自己做第一道分发，见 [06](06-shell-nsh.md)）。

## 2. 键盘

- **逻辑键与物理键**：Kitty 协议要求同时能报「键码、移位后字符、基础布局字符」。三平台各自取：macOS `keyCode` + `charactersIgnoringModifiers`；Windows 虚拟键 + `MapVirtualKeyW`/`ToUnicodeEx`；Linux GDK keyval + hardware keycode + 布局组（待验证：多布局下 Kitty 的 base-layout 键如何取）。
- **macOS Option 键**：设置项「Option 当 Alt」（默认开，设计）；关则按系统输入法产出文本。
- **Windows AltGr**：视为 Ctrl+Alt 时若该键产生了字符，按字符处理（nsh 的 Windows 键盘层也是这个规则，源码已确认；Berth 自己的视图要实现同样规则）。
- **死键**：交给系统/IME 组合，不发送中间态。
- **Windows win32-input-mode**：ConPTY 会请求 DECSET 9001，term-core 支持其编码（待验证细节，见 [03](03-daemon.md)）。

**滚轮与翻看（S5a 计划 1，`berth-ui-model` 的 `AppModel::wheel`）**：翻看中或按着 Shift → 翻看；程序要鼠标 → 程序；备用屏 →
方向键（`?1007l` 可关）；其余翻看。触控板一格一行，鼠标滚轮一格三行。快捷键：macOS `Cmd+↑/↓` 半屏、`Cmd+Home/End` 到顶到底；
其他平台 `Shift+PageUp/PageDown/Home/End`（没有历史可翻时照样给程序）。打字、粘贴回到底部。粘贴是 `Cmd+V` / `Ctrl+Shift+V`，
三个宿主各自直接读系统剪贴板。

**选区（S5a 计划 2，`berth-ui-model/src/selection.rs`）**：归谁在按下时定——按着 Shift、程序没要鼠标、或正在翻看时归窗口。拖动选字、
双击选词、三击选逻辑行、按着 Alt 拖选矩形；拖出上下边自动滚。复制 `Cmd+C` / `Ctrl+Shift+C`；Linux 选完写主选区、中键粘贴它。
选中的内容变了就取消选区。文本由 daemon 拼（`Terminal::selection_text`），高亮与它用同一条宽字符取整规则。

**字号（S5a 计划 4）**：`Cmd` / `Ctrl+Shift` 加 `=`、`-`、`0` 放大、缩小、复位，只改当前窗口、不落盘。

**链接（S5a 计划 3）**：按着 `Cmd` / `Ctrl` 点链接优先于程序的鼠标与选区；那次按下的拖动与松开也不给程序。规则见 [02](02-protocols.md) 第 6 节。

## 3. 三平台 IME

| 项 | macOS | Windows | Linux |
|---|---|---|---|
| 接口 | `NSTextInputClient` | v1（spike 起）：IMM32；P4 换 TSF | `GtkIMMulticontext`（`GtkIMContext`） |
| 按键进入 | `keyDown:` 先交 `inputContext.handleEvent(_:)`（或 `interpretKeyEvents:`），没被消费再自己编码 | 子 HWND 收 `WM_KEYDOWN`；IME 占用的键 `VK_PROCESSKEY`（nsh 的 Windows 键盘层也据此判断，源码已确认） | `GtkEventControllerKey` 用 `set_im_context` 把按键先过滤给 IM 上下文，未过滤的再自己处理 |
| 预编辑 | `setMarkedText:selectedRange:replacementRange:`、`unmarkText`、`hasMarkedText`、`markedRange`、`selectedRange` | `WM_IME_STARTCOMPOSITION`、`WM_IME_COMPOSITION`（`GCS_COMPSTR`、`GCS_CURSORPOS`、`GCS_COMPATTR`）、`WM_IME_ENDCOMPOSITION`，用 `ImmGetCompositionStringW` 读取；自绘预编辑时拦截默认的组合窗口 | 信号 `preedit-start`、`preedit-changed`、`preedit-end`；`get_preedit_string` 读取 |
| 提交 | `insertText:replacementRange:` | `GCS_RESULTSTR`（或 `WM_IME_CHAR`/`WM_CHAR`，注意代理对） | 信号 `commit` |
| 候选窗定位 | `firstRectForCharacterRange:actualRange:`（返回光标 cell 的屏幕坐标） | `ImmSetCompositionWindow`、`ImmSetCandidateWindow`（光标 cell 的客户区坐标） | `set_cursor_location`（相对 client widget 的矩形） |
| 其他必须实现的 | `attributedSubstringForProposedRange:actualRange:`、`validAttributesForMarkedText`、`characterIndexForPoint:`、`doCommandBySelector:` | 焦点进出时 `ImmAssociateContext`/`ImmReleaseContext`；中日韩切换状态 | `focus_in/focus_out`、`set_client_widget`、`reset`（失焦或移动光标时） |
| 后端 | 系统 | 系统（新版微软拼音走 TSF，IMM32 兼容层可用性待验证） | Wayland：GTK 内置 text-input-v3；X11：IBus 或 Fcitx5 的 GTK4 模块；已确认：GTK3/4 原生支持 text-input-v3，几乎所有 compositor 支持，weston 除外（Fcitx 官方文档）。GTK4 已去掉非平台 IM 模块并把平台模块移入 GTK 本体（GTK 开发博客，已确认）；**XIM 在 GTK4 下能否用待验证** |

参考实现（只读，已确认存在）：winit 的 `winit-appkit/src/view.rs`（NSTextInputClient）、Ghostty 的 `SurfaceView_AppKit.swift`、Zed 的 `crates/gpui_macos/src/window.rs`、Windows Terminal 的 `src/tsf/`（TSF）。

**Wayland/X11 注意**：Fcitx 官方建议在 Wayland 下不要设置 `GTK_IM_MODULE`（让 GTK 用内置 text-input-v3），X11 下用 fcitx 模块；设了 `GTK_IM_MODULE=fcitx` 也能工作，且当 compositor 不支持输入法前端协议时是必须的（已确认）。Berth 不自己对接这些协议，一律走 GTK；`berth doctor` 打印当前 IM 模块以便排错（设计）。

IME 手测矩阵（每次发布前，设计）：macOS 拼音、双拼、日文；Windows 新版微软拼音（TSF）、搜狗、日文 IME；Linux GNOME Wayland + IBus、KDE Wayland + Fcitx5、X11 + Fcitx5；叠加混合 DPI、分数缩放、NVIDIA 驱动。检查项：预编辑画在光标处、候选窗跟随光标、组合期间退格/回车/空格归输入法、emoji 面板（macOS Ctrl+Cmd+Space）能插入。

## 4. 鼠标与滚动

- 选区：按 cell 坐标，支持字符、单词（双击）、行（三击）、矩形（Alt 拖动，设计）；跨滚动历史的选区用「绝对行号 + 列」锚点，重排时随逻辑行移动（[01](01-term-core.md) 第 5 节）。
- 鼠标上报：模式 1000/1002/1003 + SGR 1006；程序开启鼠标上报时，Shift+拖动绕过上报做本地选区（设计，终端通行做法）。
- 滚动：macOS 用 `hasPreciseScrollingDeltas` 与 `momentumPhase` 做惯性；Windows 用 `WM_MOUSEWHEEL`/`WM_MOUSEHWHEEL`，精确触控板给出不满 120 的增量；Linux 用 `GtkEventControllerScroll`（含 kinetic）。备用屏下滚轮按模式转成方向键或鼠标事件（设计）。
- 拖放文件：转成路径文本（按目标 shell 转义；Windows 路径含空格加引号），写入前走 bracketed paste（设计）。

## 5. 剪贴板

| 平台 | 读写 | 备注 |
|---|---|---|
| macOS | `NSPasteboard` | |
| Windows | `OpenClipboard` + `CF_UNICODETEXT` | 注意重试：剪贴板可能被其他进程占用 |
| Linux | `GdkClipboard`（GTK 统一了 Wayland 与 X11）；另有 PRIMARY 选区（`gdk_display_get_primary_clipboard`）支持中键粘贴 | 选中即写 PRIMARY（设计） |

- **粘贴一律 bracketed paste**（模式 2004 开时）；剥掉内容里的 `ESC [ 201 ~`（[02](02-protocols.md) 第 6 节）。程序没开 2004 的多行粘贴由外壳先提示。
- **OSC 52**：默认只写不读；读需要白名单；写入有长度上限并提示（设计）。
- 复制时：选区文本去掉行尾空白，折行拼回逻辑行（软换行不插入换行符，设计）。

## 6. 无障碍

| 平台 | 接口 | 做法（设计） | 状态 |
|---|---|---|---|
| macOS | NSAccessibility | 视图报告 `AXTextArea`，提供可见行文本、选中范围、当前行；新输出通过通知播报；可参考 AccessKit macOS 适配器（BSD-3，`adapters/macos/src/adapter.rs`，已确认存在，只读） | 待验证 |
| Windows | UIA | 子 HWND 响应 `WM_GETOBJECT`，返回实现 `IRawElementProviderSimple` + TextPattern（`ITextProvider`/`ITextRangeProvider`）的 provider；新输出用 UIA 通知事件播报（所需最低系统版本待核对）；nsh 的 UIA 树是否会把子窗口串进去待查；nsh 自己的缺口：alert 与 toast 不暴露（已确认） | 待验证 |
| Linux | AT-SPI，经 GTK | 控件实现 `GtkAccessible` + `GtkAccessibleText`（GTK 4.14 起，已确认存在）；由 GTK 转成 AT-SPI。**不用 AccessKit 的 Unix 适配器**，免得和 GTK 自己的无障碍树打架（设计）；nsh 的 Linux 缺口：无障碍分组与自定义动作（已确认） | 已确认（API）/ 待验证（实际读屏效果，GNOME 的 Orca 读屏器） |

共用的数据与限流：

```rust
pub struct AccessibleSnapshot {
    pub rows: Vec<String>,                  // 当前可见行（逻辑文本，行尾空白已裁）
    pub cursor: (u16, u16),                 // 行、列
    pub selection: Option<((u16,u16),(u16,u16))>,
    pub new_output: Vec<String>,            // 自上次播报以来的新行
}
```

**S6f 落地（2026-12-20，只有 macOS）**：画布的值是可见各行用换行拼成的一段，按 UTF-16 下标实现行与下标互换、取子串、
插入点（`accessibilityLineForIndex:` 等），选中的文字给画面上看得到的那部分；值变了发 `ValueChanged`。新输出：主屏按历史
增长的行数对齐上一帧，旧画面的非空行对不上就当整屏重画不播报（备用屏的 vim、htop 原地刷新因此不读），不含光标所在行，
一次最多 20 行，`AnnouncementRequested`（中等优先级）每 500 毫秒至多一次，攒下的到时候补播。Windows、Linux 的宿主
仍然忽略快照，和安装包一起等真机。

新输出的播报要合并限流（默认至多每 500 ms 一次，且跳过全屏重绘类变化；值为估算，需用户测试后调整）。阶段：P0 给出最小可读文本（当前行），P3 三平台基础支持（当前行、选区、新输出播报），P4 补齐完整支持（[12](12-roadmap.md)）。
