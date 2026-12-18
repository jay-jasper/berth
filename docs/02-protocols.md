# 02 终端协议：OSC 133 / 7501 / 7577、DEC 2026、Kitty 键盘、脱敏

状态：设计。外部协议细节以各自规范为准，规范原文核对日期 2026-12-06（迪拜时间）。OSC 7501/7577 是 Superlogical（Rex）发布的厂商协议，仍在快速修订，**不是 ECMA 或 xterm 标准**（已确认）；实现前必须重读当时的版本。

## 1. OSC 133 语义块

| 序列 | 含义 |
|---|---|
| `OSC 133 ; A ST` | 提示符开始 |
| `OSC 133 ; B ST` | 提示符结束，用户输入开始 |
| `OSC 133 ; C ST` | 命令输出开始 |
| `OSC 133 ; D ; <exit> ST` | 命令结束，带退出码 |

来源：FinalTerm / semantic prompts 规范（已确认来源，见 [14](14-references.md)；可选参数以规范为准，待核对）。

Berth 的使用（设计）：

- term-core 在 `RowMeta.semantic` 和 `Cell.semantic` 记录标记；PageList 提供「上一条/下一条命令」跳转和「复制上一条命令的输出」。
- **只有装了 shell integration 才有标记。** Claude Code、Codex 这类 TUI 预计自己不发 OSC 133（待 P0 信号调研录制确认，见 [15](15-agent-signals.md)）；Berth 为 zsh / bash / fish / PowerShell 各带一个注入脚本，通过启动参数或 `ZDOTDIR` 一类机制注入（具体注入手法各 shell 不同，待 spike）。
- TUI 在主屏上反复用光标重绘时，块边界不稳定（已确认）：规则是备用屏不记标记；主屏里 C 到 D 之间发生的光标上移不修改已有标记，只在 D 时封口。
- **落地（S5c 计划 1）**：
  - zsh 与 bash 由 daemon 生成的集成文件（`berthd/src/shims.rs`，不动用户的文件、不碰提示符字符串）报 `D;退出码`、`A`、`OSC 7`（提示符之前）和
    `C;cmdline_url=…`（执行之前，kitty 的扩展，带上命令行）。**不报 `B`**：它得塞进提示符，而很多框架每次重建提示符。
    `D` 排在用户的 hook 最前、`A` 排在最后，用户 hook 打印的东西两边都不算。`[shell] integration = false` 关掉。
  - bash 4.4 之前（macOS 自带的 3.2）没有 `PS0`：只有 `A` 与 `D`，没有命令文字与输出范围；靠历史多没多一条判断跑没跑过命令，
    所以用户不要重复历史（`ignoredups`）时，连着跑同一条命令，第二次不报。新 bash 里不进历史的命令（开头有空格、重复的）只是报不出文字。
  - 编码后超过约 3900 字节的命令行不报文字（终端一条 OSC 最多收 4096 字节），输出范围照样有。
  - 用户设了 `DEBUG` trap（多半在给命令计时）时，`A` 改在最前面报，不在他们的 `PROMPT_COMMAND` 后面加东西。
  - zsh 给没有换行结尾的输出补一个反显的 `%`，再轮到我们的标记：内核把它从输出里去掉。
  - fish、PowerShell 还没有（等 Windows / Linux 真机）。程序自己发的 OSC 133 一样认。
  - 内核（`term-core/src/commands.rs`）给每条命令一个编号，记在提示符那一行上；备用屏里的不记；清屏时还开着的提示符记到光标那一行。
- **跳转与复制（S5c 计划 2）**：`Cmd+Shift+↑` / `↓`（别的平台 `Ctrl+Shift+↑` / `↓`）跳到上一条、下一条跑过的命令；`Cmd+Shift+C`
  （别的平台 `Ctrl+Shift+O`）复制当前这条（没跳过就是最近跑完的）的输出，再按一次复制命令本身。输出的起止用之前核对：清过屏、插过行、
  和提示符对不上的当作不知道，不给错的。
- **查找（S5c 计划 3）**：`Cmd+F` / `Ctrl+Shift+F`，找这个 pane 的屏幕与历史。回车往上、`Shift+回车` 往下；输入里有大写字母时区分大小写；
  最多记 10000 处。备用屏里只找备用屏。
- OSC 133 A 还有一个用途：触发 OSC 7501 记录的生命周期（第 2 节）。

## 2. OSC 7501：程序状态

规范：<https://www.superlogical.com/rex/docs/build/program-status>，作者博文 <https://mitchellh.com/writing/program-status-osc7501>。核对到的版本是 0.4（2026-10-10，已确认）。

### 2.1 语法（已确认）

```text
OSC 7501 ; pairs ST        上报
OSC 7501 ; ? ST            特性探测

pairs := pair (":" pair)*
pair  := key "=" value
key   := [a-z]+
value := [A-Za-z0-9_.,+/=-]*
```

- `ST` 可以是 `ESC \` 或 `BEL`。值里不含 `:` 和 `;`，所以不需要转义。
- 格式错误的 pair 跳过，其余照常处理；未知 key 必须忽略；key 重复取最后一个。
- `msg`、`title` 是 UTF-8 的标准 base64（填充可选），解码后不得含控制字符（U+0000–U+001F、U+007F、U+0080–U+009F）。
- 超限、base64 解不开、解码后有控制字符：整条报告丢弃，什么都不应用。

### 2.2 记录与状态（已确认）

| 项 | 规则 |
|---|---|
| 记录 | 终端为每个 `id` 保存一条记录；每次上报完整替换该记录；无 `id` 是根记录 |
| `id` | `segment ("/" segment)*`，`segment := [A-Za-z0-9_.+-]{1,32}`；`/` 表示父子关系 |
| `state` | 必填：`idle`、`working`、`done`、`blocked`、`error`、`clear`；不认识的值整条忽略 |
| `kind` | 只配 `blocked`：`permission`、`question`、`auth` |
| `progress` | 0–100，配 `working` 或 `blocked`；缺省表示不确定 |
| `app` | `[A-Za-z0-9_.+-]{1,32}`，没有 `app` 的记录继承最近祖先的 |
| `title`、`msg` | base64 UTF-8，单行 |
| 生命周期 | `working`、`blocked`：进程退出或新 shell 提示符（OSC 133 A）时丢弃；`done`、`error`：这两个事件后依然保留；不需要心跳 |
| 屏幕无关 | 记录属于终端，不属于屏幕；主/备用屏切换不影响；`RIS` 清空全部，`DECSTR` 不清 |
| 限制 | 整条序列 ≤ 4096 字节；key ≤ 16 字节；`msg` 编码后 ≤ 2732（解码后 2048）；`title` 编码后 ≤ 256（192）；`app` ≤ 32；`id` 总长 ≤ 128、每段 ≤ 32、深度 ≤ 8；每终端 256 条记录（至少支持 64），超限淘汰最久未更新的 |
| 特性探测 | 程序发 `OSC 7501 ; ? ST`，终端必须回复 `OSC 7501 ; ? : states=… : kinds=… ST`；程序可紧跟 `CSI c`，先收到 DA1 应答就说明不支持 |

### 2.3 Berth 的实现（设计）

> **S2a 已实现**（`term-core/src/status.rs`，S2a 计划 1）：按 2.1–2.2 节解析，每终端一张记录表（256 条，淘汰最久未更新的）；`working` / `blocked` 记录在 OSC 133 A 与 pane 进程退出时丢弃，RIS 清空；pane 的状态取根记录，没有根记录取最近更新的。探测应答固定为 `ESC ] 7501 ; ? : states=idle,working,done,blocked,error,clear : kinds=permission,question,auth ESC \`，由 daemon 的终端写回 pane（attach 期间由用户的终端应答）。OSC 9 作为通知文本上报（第二段是数字的 `9;4;…` 进度忽略）。下面是最初的设计草稿。

```rust
pub struct StatusRecord {
    pub id: RecordId,                 // 空路径 = 根
    pub state: ProgramState,          // Idle/Working/Done/Blocked/Error
    pub kind: Option<BlockedKind>,    // Permission/Question/Auth
    pub progress: Option<u8>,
    pub app: Option<String>,          // 已应用继承
    pub title: Option<String>,
    pub msg: Option<String>,
    pub updated_at: Instant,
}

pub struct StatusTable { records: BTreeMap<RecordId, StatusRecord> } // 上限 256，LRU 淘汰

impl StatusTable {
    pub fn apply_report(&mut self, body: &[u8]) -> ApplyOutcome;   // 整条校验通过才应用
    pub fn on_prompt_start(&mut self);                              // OSC 133 A：丢 working/blocked
    pub fn on_process_exit(&mut self);                              // 同上
    pub fn on_user_seen(&mut self);                                 // 用户回到 pane 并按键：可淡出 done/error
    pub fn summary(&self) -> PaneStatus;                            // 供侧栏和状态环：取优先级最高的记录
}
```

- 聚合优先级（设计）：`blocked` > `error` > `working` > `done` > `idle`。
- 对终端之外产生的效果（桌面通知、声音）做限速，因为程序可以任意快地改状态（规范要求 SHOULD，已确认）。
- **OSC 7501 不受信**：没有 MAC，`cat` 一个文件、SSH 远端的输出都能伪造。它可以驱动状态环（参考信号），但默认**不**触发 Last-Turn baseline 捕获；由它引起的桌面通知标明来源 app 和「来自终端输出」（[ADR-0011](decisions/ADR-0011-agent-signal-trust.md)）。
- 状态来源按可信度从高到低：agent 的 hook（经 `berth hook` 上报，daemon 校验调用方属于该 pane 的进程树）→ OSC 7501 → 屏幕规则（进程识别 + 每个 agent 一份声明式屏幕规则，只作兜底，标明「推测」，[15](15-agent-signals.md) 第 5 节）。各 agent 实际发什么、hook 怎么配，见 [15](15-agent-signals.md)。Orca 会把 hook 合并进用户的 agent 配置（已确认），与 Berth 的「不侵入」原则不符，不作为兼容目标；Berth 采用 cmux 式的启动参数注入。

## 3. OSC 7577：程序恢复（resume）

规范：<https://www.superlogical.com/rex/docs/build/program-resume>，核对到的版本是 0.6（2026-12-01，已确认）。

### 3.1 语法（已确认）

```text
body := pair (":" pair)* ":mac=" hex64
ESC ] 7577 ; pid=74877:time=1795543200:argv=bnZpbQ==,LVM=,<...>:mac=9dbb…909b ESC \
```

| key | 规则 |
|---|---|
| `pid` | 必填；拥有者进程（可以不是发送者，包装脚本可代发） |
| `time` | 必填；Unix 秒 |
| `argv` | 与 `clear` 二选一；每个元素是 UTF-8 的 base64，用 `,` 连接；第一个元素是裸命令名或绝对路径，裸命令名不得以 `-` 开头；不得含控制字符；不能带环境变量 |
| `cwd` | 可选；绝对路径的 base64；相对路径拒绝 |
| `clear` | `1`，删除对应记录 |
| `need` | 可选；终端必须实现的 key 列表，不认识就整条拒绝 |
| `mac` | 必填且必须是最后一个 key |

下限：整条序列 ≥ 2048 字节、argv ≥ 64 个元素必须接受；Windows 要求绝对路径和命令名（0.6 修订，已确认）。

### 3.2 校验流程（已确认为规范要求；实现顺序为设计）

**mac 是普通 SHA-256，不是 HMAC**，规范明确这样设计：`mac = hex(SHA-256(body_before_final_":mac=" ‖ ":" ‖ token))`，token 放最后。

```mermaid
flowchart TD
  A["收到 OSC 7577"] --> B{"完整收到且未超 parser 上限?"}
  B -- 否 --> X["忽略，旧记录不动"]
  B -- 是 --> C["最后一个 key 是 mac?"]
  C -- 否 --> X
  C -- 是 --> D["计算 SHA-256(body ‖ ':' ‖ token)，常量时间比较"]
  D -- 不符 --> X
  D -- 相符 --> E{"|time - now| ≤ 60 s 且不早于该 pid 上次已接受的 time?"}
  E -- 否 --> X
  E -- 是 --> F["严格解析：pair 格式、key 不重复、base64、UTF-8、无控制字符、argv/clear 二选一"]
  F -- 失败 --> R["拒绝：删除该 owner 的记录"]
  F -- 通过 --> G["校验 pid：存活、同一用户、控制终端为本 pane PTY 或为其后代；记录进程启动时间防 pid 复用"]
  G -- 失败 --> R
  G -- 通过 --> H["写入 SQLite 记录"]
```

规范语义：mac 或 time 校验失败的报告**完全忽略**，不得因此删除或修改任何记录；严格解析失败才是「拒绝」并删除该 owner 的记录。

### 3.3 token（已确认为规范要求）

- 每个 pane 一个独立 token，daemon 启动时生成、不跨重启复用；长度 22–64 个 `[A-Za-z0-9_-]` 字符；设计：用 OS CSPRNG 生成 32 字节后 base64url 编码（43 字符）。
- 只通过该 pane 初始程序的环境变量 `OSC7577_TOKEN` 传递；不得在其他任何地方暴露；**不得继承**自己环境里已有的 `OSC7577_TOKEN`（Berth 被嵌套在别的终端里时先清掉）。
- 威胁模型：防的是不受信文本（`cat` 日志）和远端进程；不防同用户的其他本地进程（可读 `/proc/<pid>/environ`）和 root（规范原文，已确认）。因此程序不得把 token 经 ssh 或容器转发出本机。

> **S6c 的实际做法**：OSC 7577 还没有实现，恢复只用 hook 报的 session id，见 [ADR-0014](decisions/ADR-0014-native-resume-signed-approval.md) 的修订。

### 3.4 恢复执行（设计，依规范 Restoring 与 Threat model 的建议，细节待逐条核对）

- **何时需要恢复**：daemon 重启本身不需要——进程挂在 `berth-pty` 下继续运行（[ADR-0009](decisions/ADR-0009-pty-holder-process.md)）。只有 `berth-pty` 退出或机器重启后，才对记录执行恢复。
- **OSC 7577 只是恢复来源之一**：调研发现目前真正上报 7577 的只有 Claude Code（经 hook）和 Pi 1.6.1+（Rex 文档，已确认）。Berth 同时支持「hook 上报 session id → agent 原生 resume 命令」和 detect 规则，三者共用本节的确认流程，自动执行前要过签名的命令前缀批准（[ADR-0014](decisions/ADR-0014-native-resume-signed-approval.md)）。
- **确认**：恢复请求先排队，等第一个客户端连上后一次性列出「恢复这 N 个 agent？」（`ReverseReq::ConfirmResume`，[08](08-protocol-transport.md)）；不因超时丢弃，记录保持「待恢复」直到用户确认或手动丢弃。设置里可按 app 选「总是自动恢复」。

执行恢复时：

1. 对每条确认要恢复的记录：校验 `cwd` 存在且为绝对路径，缺失则**不恢复**；
2. 把 `argv` 作为参数列表直接执行，**不经 shell 拼接**（`$(reboot)`、`a; b` 只是文本）；裸命令名按严格的 PATH 查找；
3. trust 规则：拒绝 root 用户与 sudo 场景；每条记录只恢复一次；恢复失败不重试；
4. 用户有意关闭 pane 时丢弃记录；退出应用或重启时保留（规范 SHOULD）；
5. 存储：SQLite 文件权限 0600（Windows 用仅当前用户的 ACL）；argv 可能含秘密，列为待决项（见 [13](13-risks.md)）。

## 4. DEC 2026 同步输出

- 开始 `CSI ? 2026 h`，结束 `CSI ? 2026 l`，查询 `CSI ? 2026 $ p`（DECRQM）。规范：christianparpart 的 gist（已确认来源，见 [14](14-references.md)）。
- 超时：Alacritty 的 vte 里 `SYNC_UPDATE_TIMEOUT = 150ms`（已确认），Berth 取 150 ms（设计）。
- **C/S 架构下必须在 daemon 侧暂停生成 ScreenDelta**，只在客户端渲染层处理不够（设计推论：客户端只收到增量，看不到同步区间的边界，daemon 若照常发 delta，半帧画面已经出门）：

```rust
// term-core 内部
struct SyncState { active_since: Option<Instant> }
fn take_delta(&mut self, now: Instant) -> Option<ScreenDelta> {
    if let Some(t0) = self.sync.active_since {
        if now.duration_since(t0) < SYNC_TIMEOUT { return None; }   // 暂停
        self.sync.active_since = None;                               // 超时强制结束
    }
    self.build_delta()
}
```

- 同步期间 PTY 输出照常解析进网格，只是不对外发 delta；结束或超时后一次性发出（可能是整屏）。嵌套 `h` 的语义以规范为准（待核对）。

**落地**：暂停与 150 ms 超时做在 daemon（`berthd::screen`，`SYNC_TIMEOUT`），不在内核里：内核不读时钟，只在模式表里
记 2026 开没开；daemon 的节流定时器看「同步开了多久」，到点就照常发。超时不改模式本身（DECRQM 仍报开着，直到程序关掉它）。

## 5. Kitty 键盘协议

规范：<https://github.com/kovidgoyal/kitty/blob/master/docs/keyboard-protocol.rst>（已确认；下面的位定义取自该文档的公开描述，实现前对照原文）。

| 项 | 内容 |
|---|---|
| 标志位 | 1 = 消歧义；2 = 上报事件类型（按下/重复/释放）；4 = 上报备选键；8 = 所有键都用转义码上报；16 = 附带文本 |
| 标志栈 | 主屏和备用屏各一个栈；`CSI > flags u` 压栈，`CSI < n u` 弹 n 层，`CSI = flags ; mode u` 修改当前栈顶（mode 1 设置、2 置位、3 清位），`CSI ? u` 查询，终端回复 `CSI ? flags u` |
| 编码 | `CSI unicode-key-code[:shifted:base] ; modifiers[:event-type] [; text-codepoints] u` |
| 修饰键 | 上报值 = 1 + 位掩码：shift 1、alt 2、ctrl 4、super 8、hyper 16、meta 32、caps_lock 64、num_lock 128 |
| 事件类型 | 1 按下、2 重复、3 释放 |

```rust
bitflags! {
    pub struct KittyFlags: u8 {
        const DISAMBIGUATE   = 0b00001;
        const REPORT_EVENTS  = 0b00010;
        const REPORT_ALTERNATES = 0b00100;
        const REPORT_ALL_KEYS = 0b01000;
        const REPORT_TEXT    = 0b10000;
    }
}
pub struct KeyEvent {
    pub key: Key,                 // 物理/逻辑键（含功能键）
    pub mods: Modifiers,
    pub kind: KeyEventKind,       // Press/Repeat/Release
    pub text: Option<SmolStr>,    // 输入法未消费且已确定的文本
    pub shifted: Option<char>, pub base_layout: Option<char>,
}
pub fn encode_key(ev: &KeyEvent, flags: KittyFlags, legacy: &LegacyModes) -> SmallVec<[u8; 16]>;
```

**落地（S4a 计划 3，`crates/term-core/src/keys/`）**：

- `KeyEvent { key, mods, kind, text, shifted, base }`，`text` 是单个字符（保持 `Copy`；多码点的文本——IME 提交的一串——走粘贴 / 文本通道，不走按键事件）。
  标志位是 `keys::kitty` 里的 `u32` 常量，没有用 bitflags。
- `Terminal::encode_key` 按**当前屏**栈顶的标志分流：开了「消歧义」或「所有键」走 `encode_kitty`，否则走 `encode_legacy_with`（xterm 的表：应用光标键、
  应用小键盘、DECBKM、modifyOtherKeys）——只开了事件类型 / 备选键 / 附带文本而没开那两个时，kitty 自己也基本还是 legacy。
  走协议编码之后光标键不再看 `?1`、小键盘不再看 DECKPAM。
- 几条容易错的规则（都有表驱动的测试，出处是协议文档的各节）：
  - 只开「消歧义」时，纯文字（含只带 Shift 的）照常发文字；Enter / Tab / 退格**不带修饰键**时保持老样子，带了任何修饰键（包括 Shift）才用 `CSI u`——Shift+Enter 是 `CSI 13;2u`。
  - 开了「事件类型」而没开「所有键」时：文字键按下与重复仍是文字，松开发 `CSI 码;1:3u`；Enter / Tab / 退格没有松开事件。
  - 「备选键」只在这次按键用转义码编码时才有地方放；Shift 之后的字符只在按着 Shift 时报，标准布局的字符只在和键码不同时报。
  - 「附带文本」只在按下与重复时带，控制字符不算文本；没有修饰键时修饰键字段空着（`CSI 97;;97u`）。
  - 锁定状态（CapsLock、NumLock）不让文字键变成转义码，但一旦用了转义码就带上它们的位。
  - 小键盘上产生文字的键（数字、运算符）没开「所有键」时仍然是打字；带了 Ctrl / Alt 等、或开了「所有键」才用小键盘自己的键码。小键盘的 Enter 总是用自己的键码。
  - CapsLock / NumLock / ScrollLock 键自己和修饰键一样，只在「所有键」下上报。
- 文字键的键码取事件里字符的小写；没有布局信息时 Shift+1 的键码是 `!` 而不是 `1`——窗口层（计划 4）给出不带 Shift 的键与 `shifted` / `base` 之后才准。

与输入法的关系（设计）：宿主视图先把按键交给 IME；IME 没消费的才变成 `KeyEvent` 送到 `encode_key`；IME 提交的文本作为 `text` 或普通 UTF-8 写入 PTY（见 [07](07-input-ime-a11y.md)）。Windows 上经 ConPTY 时 Kitty 协议能否原样穿过待验证（见 [03](03-daemon.md)）。

## 6. OSC 52 剪贴板、OSC 8 链接与粘贴安全

- OSC 8 超链接按协议白名单处理（设计）：`http`、`https` 直接打开；`file://` 只用编辑器打开，不执行；其他协议先弹窗确认。URI 超过 2048 字节的整条丢弃。
- OSC 52 默认只写（程序写系统剪贴板）；读取默认拒绝，可按 pane 加白名单（设计）。写入也限制最大长度并在 UI 提示（待定值）。
- 粘贴一律 bracketed paste；粘贴内容里的 `ESC [ 201 ~` 要剥掉，防止提前结束（设计）。
- 多行粘贴到不支持 bracketed paste 的程序时，外壳先提示（设计）。

**落地（内核在 S4a 计划 4，策略在 S5a 计划 3）**：

- OSC 8：内核记每格属于哪个链接（URI 超过 2048 字节的丢弃），协议把链接带到窗口的镜像。屏幕上写着的 `http(s)://` 也认。
  按着 `Cmd`（macOS）/ `Ctrl` 悬停时加下划线，并在画布底行显示**真正要打开的地址**（非 ASCII 写成百分号编码）；点击时先过
  `berth_ui_model::links::judge`：主机名只有字母、数字、点、短横（或 IPv6，可带端口）的 `http(s)` 才直接打开，其余主机名、带用户名的、
  其他协议先确认；`file:` 确认后只在文件管理器里显示，不打开；盘符、网络共享、反斜杠、控制字符与 `shell:` / `smb:` / `search-ms:` 等拒绝。
  另外，**这个地址要在画面上显示满 0.3 秒、并且主机名显示得全，才会直接打开**：只点一下、没来得及看的，这一下只显示地址。
  那一行不画图片、不被别的提示盖住，颜色写死：程序没法把它藏起来。
- OSC 52：写请求只在「这个 pane 正显示在有焦点的窗口里」时由 daemon 转给那个窗口（`ClipboardWrite`），最多连着 5 次、之后每秒 1 次；
  窗口按用户的设置写、问或不写，写了在右上角提示两秒。重放历史时不再触发。读请求（`?`）在内核里就丢了，永远不应答。
- 粘贴：bracketed paste 的包裹与 `ESC [ 201 ~` 的剥除在 daemon（S1b 起就有）；换行、回车、制表以外的控制字符都去掉
  （S5a 计划 1）：藏在剪贴板里的 ESC、Ctrl+C 操纵不了终端。往没开括号粘贴的程序粘多行时
  先弹确认（S5a 计划 2）。

### 6.1 终端图片（Kitty 图形协议）的安全约束

图片命令由 pane 里的程序发来，全都不可信。落地在 `berthd/src/images.rs` 与 `term-core/src/graphics/`（S4c）：

- **读文件默认关**（`t=f` / `t=t`；负责人 2026-12-15 定）：它让程序——包括沙箱里的 agent——能叫 daemon 去读用户读得到的
  文件并显示出来。关着时答的和读不到一样。配置文件的 `terminal.image_files`（或 `berthd` 的环境变量
  `BERTH_IMAGE_FILES=1`）打开，见 [06](06-shell-nsh.md) 末尾。
- 打开时只读普通文件：要绝对路径；先跟完符号链接再判断；拒绝 `/proc`、`/sys`、`/dev`（`/dev/shm` 除外）；打开前后各核对一次
  是不是普通文件，打开时不跟链接、不阻塞。判断位置、读、删都相对同一个打开着的目录：中途把路径上的一级换成符号链接也指不到
  别处。临时文件读完只有在系统临时目录下、文件名里含 `tty-graphics-protocol` 才删。
- **失败只有一种说法** `EBADF:Failed to read image file`（不存在、没权限、不是普通文件、内容不是图……）：程序不能靠应答
  打听它读不到的文件。真实原因只在 daemon 的日志里。
- 应答里只有编号（数字）与固定的文字，不带程序给的路径、键值。
- 上限：一条命令 1 MiB；单张图解压后 64 MiB、边长 10000；解 zlib 边解边限；每个 pane 256 MiB、4096 张、1024 个放置。
- 一个 pane 没处理的输出最多 256 KiB，再多就不读（解压很贵，不限的话一个 pane 能拖住整个 daemon）；一条连接上排着没写出去的
  图片字节最多 8 MiB，超过就断开。没有全 daemon 的总上限：最多是 256 MiB × pane 数，退出了的 pane 关掉才放。
- daemon 不解码 PNG，只看签名与头；解码在窗口进程里。

## 7. 脱敏（redaction）

**不放在解析热路径上。** 原方案「Aho-Corasick + 正则 + 熵检测，流式打 REDACTED 位」被判存疑（已确认）：密钥会跨读取块、跨折行；熵检测对 git SHA 和各种哈希误报高；热路径上会拖慢吞吐。

改成（设计）：只在 **capture、导出、发给 agent** 时，对已完成的**逻辑行**（折行已合并）扫描：

```rust
pub struct Redactor { literals: AhoCorasick, patterns: Vec<Pattern>, secrets: SecretSet }
pub struct Span { pub start: usize, pub end: usize, pub rule: RuleId }

impl Redactor {
    /// 输入是合并后的逻辑行文本；输出需要打码的区间。
    pub fn scan(&self, line: &str) -> Vec<Span>;
    pub fn apply(&self, text: &str, mode: RedactMode) -> Cow<'_, str>; // Mask / Hash / Remove
}
```

规则层次：① 用户或环境声明的秘密值（精确匹配，来自配置的环境变量名）；② 已知前缀的 token 格式（如 GitHub、AWS 的固定前缀，规则表需要逐条查证再入库，待验证）；③ 熵检测默认关闭，开启时排除 40/64 位十六进制串（git/哈希）。脱敏后的输出标注「已脱敏 N 处」，原始网格不改动。
