# Berth 使用指南

Berth 是终端，也是 agent 的工作台：每个 agent 一个 pane（可以各占一个 worktree），侧栏看谁在忙、谁在等你；
会话由后台的 daemon 持有，窗口关了、断线了，pane 里的程序照跑。macOS、Windows、Linux 都能用。

English: [../en/README.md](../en/README.md) · 命令行参考：[cli.md](cli.md)

## 安装

- **macOS**（Apple 芯片）：打开 `Berth-<版本>-arm64.dmg`，把 Berth 拖进「应用程序」。包没有签名时，第一次打开会被系统拦下：到
  「系统设置 → 隐私与安全性」，在底部点「仍要打开」。
  命令行 `berth` 在应用里，要在终端里用：`ln -s /Applications/Berth.app/Contents/MacOS/berth ~/.local/bin/berth`（`~/.local/bin` 要在 PATH 里）。
- **Windows**（x64，Windows 10 1809 及以上）：运行 `Berth-<版本>-x64.msi`。开始菜单里有 Berth，`berth` 命令加进了 PATH（新开的终端才有）。
  卸载在「设置 → 应用」里。
- **Linux**（x64 / arm64）：Debian、Ubuntu 用 `sudo apt install ./berth_<版本>_amd64.deb`，Fedora 等用 `sudo dnf install ./berth-<版本>-1.x86_64.rpm`。
  程序装在 `/usr/lib/berth`，`berth` 命令在 `/usr/bin`，应用菜单里有 Berth。要 GTK 4。

## 第一次打开

1. 打开 Berth。第一次会有欢迎弹层：选语言，可以顺手给 Claude Code 装 berth 的 skill（写 `~/.claude/skills/berth/SKILL.md`，
   agent 就会用 `berth` 开 pane、看改动）；不想装就跳过，以后运行 `berth skill install` 也一样。
2. 按 `Cmd+T`（Windows / Linux：`Ctrl+Shift+T`）新开一个标签，里面是你的 shell。在里面运行 `claude`、`codex` 之类，侧栏就会显示它的状态：
   在干活、在等你批准、做完了。
3. 侧栏的收件箱汇总所有 agent 的提问和权限请求，可以直接在侧栏里答。
4. 关掉窗口 pane 也不会停；再打开 Berth 就接回来。真要停掉某个 pane：`Cmd+Shift+W`（`Ctrl+Shift+K`）。

## 常用快捷键

| 做什么 | macOS | Windows / Linux |
|---|---|---|
| 新标签 | `Cmd+T` | `Ctrl+Shift+T` |
| 关闭标签 | `Cmd+W` | `Ctrl+Shift+W` |
| 下一个 / 上一个标签 | `Cmd+Shift+]` / `Cmd+Shift+[` | `Ctrl+Shift+PageDown` / `Ctrl+Shift+PageUp` |
| 第 1…9 个标签 | `Cmd+1…9` | `Ctrl+Shift+1…9` |
| 打开文件（只看） | `Cmd+O` | `Ctrl+Shift+O` |
| 关闭 pane | `Cmd+Shift+W` | `Ctrl+Shift+K` |
| 新窗口 | `Cmd+N` | `Ctrl+Shift+N` |
| 向右 / 向下分屏 | `Cmd+D` / `Cmd+Shift+D` | `Ctrl+Shift+D` / `Ctrl+Shift+S` |
| 查找 | `Cmd+F` | `Ctrl+Shift+F` |
| 写长消息给 agent | `Cmd+Shift+E` | `Ctrl+Shift+E` |
| 快捷命令 | `Cmd+Shift+P` | `Ctrl+Shift+P` |
| 恢复刚关的 pane | `Cmd+Shift+T` | `Ctrl+Shift+Z` |
| 设置 | `Cmd+,` | `Ctrl+Shift+,` |
| 复制上一条命令的输出 | `Cmd+Shift+C` | `Ctrl+Shift+Y` |

都能在设置的「快捷键」页或 `[keys]` 里改，见下面。macOS 上这些也在菜单栏里。

## 工作区与标签页

- **工作区**：一个 git worktree 一个工作区；不在 worktree 里的 pane 按目录归到工作区（在已有的目录工作区里就归它，否则用当前目录所在仓库的根）。
  侧栏按仓库 → worktree、再按目录工作区列出 pane。
- **标签**：每个工作区一排标签，在内容区顶上。三种：终端（里面可以分屏）、改动（看一个 pane 的改动）、文件（只看）。
  窗口看哪个工作区的哪个标签各窗口自己记；标签与分屏存在 daemon 里，重开 Berth、重启 daemon 都在。
- pane 退出了还留在它的标签里；关掉 pane（`Cmd+Shift+W`、侧栏的 ×、`berth pane close`）才从标签里拿掉，标签空了就关掉。
- 分屏新开的 pane 进当前标签；「收起这一栏」把那个 pane 挪到一个新标签。侧栏点别的标签里的 pane 会切过去。
- 「看改动」开到 pane 所在工作区的改动标签（已有就切过去），不再单独开窗口；里面每个文件可以「打开」成文件标签。
- 标签右键：左移 / 右移、改名、关闭、关闭其他、复制路径（文件标签）。
- 命令行：`berth tab ls / new / open / select / close / rename`、`berth workspace ls`、`berth pane new --tab <标签>`。
  在 pane 里运行时（有 `BERTH_PANE_ID`）只能动它自己所在工作区的标签。

## 文件标签

- 打开：`Cmd+O`（`Ctrl+Shift+O`）选文件、终端里点本机文件路径、`berth tab open <文件>[:<行>]`。
- 只看：带行号、按主题的颜色高亮（Rust、TS/JS、Python、Go、Shell、TOML、JSON、YAML、Markdown、C、Swift），打开时可以跳到指定行。
- 超过 20 MB 的不开；二进制的（有 NUL，或乱码超过 1%）不显示；一行超过 2000 字截断并说明；超过 2 MB 的不着色。
- 标题栏的输入框：回车找下一处（不分大小写），`:120` 跳到第 120 行。
- 窗口重新得到焦点时文件改过就重读。

## 设置与配置文件

- **设置**：`Cmd+,`（`Ctrl+Shift+,`）打开单独的设置窗口，上面一排分页：通用（语言、字体、字号、图标、滚动历史、剪贴板、自动休眠、Chat 的 agent 等）、
  外观、快捷键（每个动作一个框，点一下再按想要的组合键，Backspace 回到默认；撞了当场说；「恢复默认」删掉写过的）、远端（列出 `[[remote]]`）。
  开关、选项改了马上存，输入框回车或点「保存」再存；只改动到的那几行，`config.toml` 里自己写的注释和别的项原样留着；值不合规就不写、说出原因。
  配色、快捷命令、远端还是在文件里写（设置里有「打开配置文件」）。
- **界面语言**：中文、英文，默认跟系统；设置里选，或 `config.toml` 写 `[app]` `language = "en"`，或环境变量 `BERTH_LANG=en`。命令行的 `--help` 也跟着换。
- **改快捷键**：`config.toml` 写 `[keys]`，如 `new_tab = "mod+shift+u"`（`mod` 是 macOS 的 Cmd、别的平台的 Ctrl+Shift；
  也可写 cmd、ctrl、shift、alt 加一个键，或 enter、tab、f1–f12、方向键）。能改的：new_tab（旧名字 new_pane 照旧认）、close_tab、next_tab、prev_tab、tab_1…tab_9、open_file、close_pane、new_window、copy、paste、
  find、copy_output、undo_close、compose、hand_off、remote、rename、split_right、split_down、collapse、bookmark、commands、
  maximize、settings。改了的原来那个组合键就空出来；和别的撞了、写错了，状态行会说。重启 Berth 后生效。
- **配置文件在哪**：macOS、Linux 是 `~/.config/berth/config.toml`（设了 `XDG_CONFIG_HOME` 就在它下面），Windows 是
  `%APPDATA%\berth\config.toml`；环境变量 `BERTH_CONFIG` 可以指到别处。改了不用重启，窗口下次得到焦点时重读；写错的地方状态行会说。
- **数据与日志**：macOS `~/Library/Application Support/Berth`，Windows `%LOCALAPPDATA%\Berth`，Linux `~/.local/share/berth`。
  daemon 的日志是里面的 `logs/berthd.log`。

## 外观：风格与配色

> 界面布局换新了：标题栏就是标签栏，侧栏任务行带彩条，多了右栏。想回到旧的样子：设置 → 外观 →「标签」选「独立一条」、关掉「右栏」。

外观分两样，可以任意搭配：**风格**管布局与造型，**配色**管颜色。设置（`Cmd+,` / `Ctrl+Shift+,`）→「外观」，点一下立刻换。

- **风格**：内置四套新的——**玻璃**（默认，像 macOS 自带应用：毛玻璃侧栏、细线）、**圆润**（大圆角、胶囊标签、浮起卡片、
  个性标题字体）、**锐利**（零圆角、粗线、高对比）、**水墨**（半透明宣纸、程序生成的水墨晕染背景、宋体标题、「泊」印章）；
  另有原来的扁平、浮起、纸面、锐角、紧凑。卡片下面「用这个风格推荐的配色」一键换成搭它的配色。
  换风格只换风格：你单独改过的布局项会清掉，页上出「撤销」，点了原样回来；配色不动。
- **配色**：按家族分组——Berth 原创（暮色、晚霞、纸面……、陶）、**中国风**（香橙·暮紫、夜青·褪绯、秋金·墨紫、靛青·海棠、星夜，
  用中国传统色）、经典（Nord、Solarized、Dracula、Catppuccin、Gruvbox、Tokyo Night）、导入的。
  毛玻璃在任何配色下都按那个配色染色。
- **自定义**（分组）：窗口与背景（标题栏、面板、毛玻璃、背景：跟配色 / 纯色 / 渐变 / 水墨晕染 / 图片、面板不透明度）、
  造型（圆角、密度、阴影、分隔线、界面与标题字体、字号、动效、印章）、标签（标题栏里 / 独立一条 / 侧栏里 / 不显示；平贴 / 胶囊 / 下划线）、
  侧栏（左右、宽度、任务行：彩条 / 填色 / 无、每行显示什么、最多几行）、右栏（开关、图标放哪、宽度、哪几个面板）、
  输入框（贴边 / 浮起卡片 / 无框、胶囊、按键提示）、命令块（边条 / 卡片 / 只有分隔线、用时悬停写还是总是写、agent 写的命令带 ✦）、
  终端（留白、行高、光标、闪烁、没选中的栏变暗）。和风格不同的项后面有「↺」回到风格的值。
- **我的风格**：起个名字「存为我的风格」（可勾「连配色一起存」），放进配置目录的 `styles/`；「导出成文件…」存到别处分享；
  色板的「＋ 导入…」认得风格文件。命令行：`berth style ls`、`berth style import <文件>`、`berth style export <名字> [文件]`。
- **右栏**：标题栏右边四个图标——改动（这个 pane 改了哪些文件、增删几行，点了开审查）、文件（当前目录，点目录进去、点文件开文件标签）、
  端口、会话（这个窗口的 agent，点了跳过去）。再点一次收起。
- **写在配置里**：

  ```toml
  [appearance]
  style = "水墨"            # 风格：中文名、英文名或 styles/ 里的文件名（旧的 form = "floating" 照旧能用）
  theme = "靛青·海棠"        # 配色
  icon_follows_theme = true
  # 逐项改，键名就是风格文件里的「节.键」（要加引号）：
  "tabs.place" = "bar"      # title | bar | sidebar | hidden
  "shape.radius" = 10       # 0–20
  "sidebar.rows" = ["agent", "latest", "dir"]
  "composer.style" = "card" # warp（贴边一条线，默认）| card | outline | shadow | bare
  "composer.size" = "compact" # compact | regular | large
  "composer.tools" = ["mode", "file", "commands", "send"]
  ```

  旧的平铺写法（`radius = 12`、`tab_bar = "bar"`、`sidebar_rows = [...]`）照旧有效。超出范围的按边界值用，写错的不用；
  配置有问题时侧栏底部出「⚠ 配置 N」，点了看每一条。`[colors]` 照旧可以单独改终端的几种颜色，优先于配色。
- **自己写风格**：`styles/我的.toml`，只写和玻璃不一样的：

  ```toml
  name = "我的"
  pairs_with = "墨"
  [shape]
  radius = 4
  separators = "rule"
  [tabs]
  shape = "underline"
  ```

- **自己写主题**：`themes/我的主题.toml`，最少三种颜色：

  ```toml
  name = "我的主题"
  [seeds]
  background = "#1b1b1f"
  text = "#e6e6e6"
  accent = "#ff8a3d"
  ```

  侧栏、按钮、边框、16 色都从这三种推出来；也可以写 `[terminal]`（16 色）、`[backdrop]`（渐变、光晕、背景图）、`[overrides]`（单改某个界面颜色）。

## 功能

- **pane 的名字**：侧栏显示程序设的终端标题（Claude Code 会设成任务摘要）；`Cmd+Shift+L` 或 `berth pane rename <pane> <名字>`
  手动起名。配置 `[naming] summarize = true` 时，Claude Code 每轮结束后用它自己的命令行总结出名字（默认关：每轮多一次模型调用）。
- **通知接到手机或别处**：agent 停下来等人、出错、一轮做完时跑你自己的命令，内容是 stdin 上的一行 JSON（`event`、`title`、
  `body`、`pane`、`name`、`agent`、`source`、`cwd`、`branch`、`host`、`time`）。等 10 秒，期间看过了或正看着那个 pane 就不跑
  （macOS 上键盘鼠标 2 分钟没动就当你走开了）。程序写全路径，脚本要有执行权限（`chmod +x`）。在配置里写：

  ```toml
  [notify]
  command = ["/Users/me/bin/berth-push.sh"]
  # events = ["blocked", "error", "done"]   # 另有 "message"：berth notify 发的
  # delay_secs = 10
  ```

  推到 [ntfy](https://ntfy.sh) 的例子（换成你自己的主题名；要 `jq`）：

  ```sh
  #!/bin/sh
  export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH"
  jq -c '{topic: "换成你的主题", title: (.name + " · " + .title), message: (.body + " ")}' | curl -fsS --max-time 20 --data-binary @- https://ntfy.sh
  ```

  念出来（macOS）：`command = ["/bin/sh", "-c", "read -r x; say 'agent 在等你'"]`。写好后 `berth notify --test` 试一次，会说成没成。
  通知里可能有命令、文件路径和 agent 说的话，送到哪里由你的脚本决定；Berth 自己不联网，除非你让它查新版本（见下）。
  `source` 是 `terminal` 的来自终端输出，任何程序都能写，别照着里面的话做事。
- **翻长输出**：`Cmd+F`（别的平台 `Ctrl+Shift+F`）的查找框里可以打开「正则」「只看匹配的行」：画面上只列出有命中的行，点一行（或上下键加回车）
  回到它在原文里的位置，`Esc` 退回。shell 报命令边界时还能「只在这条命令里」找。`Cmd+B`（`Ctrl+Shift+B`）给一行打书签（左边一条蓝条），
  查找框空着时按「上一处」「下一处」在书签之间走。全屏程序（备用屏）里的历史终端没有存，找不到。
- **agent 休眠**：侧栏里闲着的 agent 有个「休」（命令行 `berth pane sleep` / `wake`）：停掉进程、省内存，最后一屏留着，点它时在原来那个 pane 里接回会话。
  有未读、排队的文字、后台任务，同一个 pane 里还有别的程序（包括你的开发服务器），正显示着，或者拿不准时不停（会说为什么）。启动时加的参数（如 `--model`）、shell 里的环境变量、输入框里没发出去的字接不回来。
  想自动：`config.toml` 写 `[agent]` `sleep_after_hours = 8`（默认 0 = 不自动）。
- **快捷命令**：在仓库的 `berth.toml` 或自己的 `config.toml` 里写 `[[commands]]`，`Cmd+Shift+P`（`Ctrl+Shift+P`）选一条、填参数，在新 pane 里跑；
  命令行是 `berth run 名字 参数=值`，`berth run --list` 列出来。参数写什么都只是一个参数，不会变成别的命令。
  仓库里的命令第一次运行、以及改过之后，要你看过全文同意。

  ```toml
  [[commands]]
  name = "跑单个测试"
  run = "cargo test -p {{crate}} {{name}}"
  args = [
    { name = "crate", options = ["berthd", "berth-app"] },
    { name = "name", default = "" },
  ]
  ```
- **编排**：`berth task new --text …` 开一件活，`berth task send 编号 --to pane` 交给别的 agent（等它空闲再送），
  它做完用 `berth task done` 交回执，派活的 agent 会被叫醒（或者 `berth task wait`）。侧栏写着每个 pane 手上的活。
- **浏览器**：`berth browser open http://localhost:5173` 给这个 pane 开一个标签页（用你装的 Chrome / Edge / Chromium / Brave，
  Berth 专用的 profile，要在里面重新登录）；agent 用 `snapshot`、`click`、`fill`、`press`、`console`、`screenshot` 看和操作网页，
  `eval` 要你批准。侧栏里点「拾取」，到浏览器里点一个元素，它的 HTML、样式和截图就放进这个 agent 的输入框。
- **Chat**：`berth chat new` 开一个 Chat pane，里面跑一个 ACP agent（默认 `gemini --acp`，`[chat] agent` 可换）。
  它就是一个普通的 pane：上面是对话的记录（工具调用、计划、权限请求都画出来），最下面是输入框，Enter 发送、Ctrl-C 取消；
  要批准时按 y / n，或者在收件箱里答。agent 读写文件只许在 Chat 的目录里。
- **布局模板**：`berth layout save 名字` 把当前窗口的分栏和每一栏跑什么（agent 只记名字，shell 不记）存成 `~/…/layouts/名字.toml`，
  `berth layout open 名字 --dir 别的worktree` 照样开一个新窗口、每栏新开 pane。模板能手改。
- **图标**：默认夕阳；还有 harbor、mint、ocean、grape、paper、ink、sakura 七套，在设置里选（或 `config.toml` 写 `[app]` `icon = "harbor"`），程序坞里就换了
  （只换程序坞里正在运行的那个；访达、启动台里还是默认的——改安装好的 App 会弄坏签名）。
- **新版本**：`berth update` 查 GitHub 上最新发布的版本，只告诉你有没有、去哪下。想让窗口每天查一次：`config.toml` 写
  `[update]` `check = true`（默认关）。请求由系统的 `curl` 发，我们不加任何个人信息；GitHub 会看到你的 IP（你在 `~/.curlrc` 或环境变量里配了代理的话，照用）。
- **分屏**：`Cmd+D` 向右分、`Cmd+Shift+D` 向下分（别的平台 `Ctrl+Shift+D` / `Ctrl+Shift+S`），可以嵌套，分隔条能拖；
  `Cmd+Option+方向键`（`Ctrl+Shift+Alt+方向键`）换栏，`Cmd+Shift+X`（`Ctrl+Shift+X`）收起一栏、pane 继续跑；
  `Cmd+Shift+回车`（`Ctrl+Shift+回车`）让一栏临时占满窗口，再按还原；`Cmd+Option+Shift+方向键` 和旁边的栏换位置（只有 macOS）；
  侧栏 pane 行的「并」把已有的 pane 放到右边。布局存在 daemon 里，退出再打开还在。
- **Claude Code agent teams**：在 Berth 的 pane 里用 `berth claude-teams [claude 的参数]` 代替 `claude`，每个 teammate
  开成一个 Berth pane（侧栏显示它的状态）。做法是给 Claude 一个假的 tmux，只认 agent teams 用到的命令；
  不认的命令记在 `logs/tmux-shim.log`。macOS / Linux。

## AI 设置与供应商

设置 → **AI** 一页管所有 AI 相关的：

- **模型 API**：Claude、OpenAI、Google Gemini、DeepSeek、Moonshot（Kimi）、阿里云百炼（Qwen）、智谱（Z.ai）、火山方舟（豆包）、xAI、Mistral、Groq、OpenRouter，本机的 Ollama、LM Studio，以及配置里 `[[ai.custom]]` 自己加的 OpenAI 兼容接口。Claude 走 Anthropic 官方 SDK，其余走 OpenAI 兼容接口。Claude on Bedrock / Vertex / Foundry 已列出，内置 agent 即将支持。
- **agent 命令行**：Claude Code、Codex、Gemini CLI、OpenCode、Qwen Code、Kimi Code、Goose、Cursor CLI、GitHub Copilot CLI、Amp、Aider、Crush、Auggie。自动检测装没装、版本；支持 ACP 的能进 Chat。

每家一行，点开看详情：

- **凭证**：Claude 在终端里运行 `ant auth login`（浏览器登录 Claude Console，不用建 key），或者给 daemon 设 `ANTHROPIC_API_KEY`。别家粘贴 key（打字不显示），存在 daemon 那台机器的**系统钥匙串**里，不进配置文件；环境变量（如 `OPENAI_API_KEY`）优先。页面只显示 key 的末 4 位。
- **默认模型**：点「测试连接」从它的列模型接口拉列表（这个接口不收费），也可以手填。Claude 默认 `claude-opus-5-6`（需要组织开 30 天数据保留；零数据保留的组织改用 `claude-opus-5-5`），还能选想多深（effort）。
- **接口地址**：代理、私有部署时改。

「用途」一处选：新开的 Chat 用谁（内置 API agent 或支持 ACP 的 agent 命令行）、从 issue 开工用哪个 agent、输入框 `#` 写命令用谁、一题多做交给哪几个。原来手写命令的那几项在「高级」里，照样能写任意命令。

远程窗口里，这一页的状态、key、测试都在 daemon 那台机器上。命令行也能做：`berth ai status`、`berth ai models <供应商>`、`berth ai test <供应商>`、`echo <key> | berth ai key set <供应商>`。

内置 API agent：`berth chat new --api` 开一个 Chat（用「用途 → Chat」选的那家，没选就是 Claude）。它能读文件、列目录、搜文字（限在 Chat 的目录里）；写文件、改文件、跑命令照工作区的放手程度先在 Feed 里问你：careful 都问，normal 只问跑命令，free 都不问。命令在看得见的 pane 里跑；每轮结束在想法里显示 token 用量。费用记在你自己的账户上。

图标：各家用带色方块加字母表示，不用官方标志（筛查记录见 `crates/berth-shell/icons/brands/SOURCES.md`）。

## 让别的 agent 驱动 Berth（MCP）

`berth mcp` 是一个 MCP 服务端（stdio）。在 Claude Desktop、Cursor、Claude Code 这类 MCP 客户端的配置里加上：

```json
{ "mcpServers": { "berth": { "command": "berth", "args": ["mcp"] } } }
```

它就能列 pane、开 pane、读屏幕、往 pane 里打字、把活交给 pane 里的 agent（可以等这一轮做完）、看改动、看收件箱、发通知。
回答 Feed、批准仓库命令这类「批权限」的操作不暴露：外部 agent 不能替自己批。agent 停着等你确认时，往那个 pane 打字、发话都会被拒绝；也不能用它起 `berth` 自己。不过它能开 shell、在 shell 里打字，所以这条界线是尽力而为：只接你信得过的 MCP 客户端。

## 远端机器

- **远端 Linux 机器**（配合配置文件里的 `[[remote]]`）：用 `ssh = "…"` 配的远端，在 Mac 上跑
  `berth remote install <name>`，它把 app 里带的同版本远端包（x86_64 或 aarch64，静态链接，不挑发行版）经 SSH 装到远端的
  `~/.local/share/berth/bin/<版本>/`，以后连它时优先用这份。用 `command = [...]` 配的远端要手动装：解开
  `berth-<版本>-<架构>-linux.tar.gz`，把 `berth`、`berthd`、`berth-pty` 放进同一个在 PATH 上的目录，例如 `~/.local/bin`；
  远端和本机要同一个主版本。
- **和远端之间拷文件、转端口**（只支持 `ssh` 配的远端）：`berth cp ./a dev:~/x`、`berth cp dev:~/logs ./`（文件与目录都行，
  先写到临时位置再改名）；`berth forward dev 3000[:8080]` 把远端的端口转到本机 127.0.0.1（Ctrl-C 结束）。
  远端窗口里点侧栏的端口会自动转发并在本机浏览器打开。

## 常见问题

- **关了窗口，agent 还在跑吗？** 在。pane 由后台的 daemon 和每个 pane 一个的持有进程管着，窗口只是连上去看。`berth daemon stop` 只停 daemon，pane 里的进程继续跑，下次连上时接回；要停某个 pane 用 `berth pane close`。
- **升级 Berth 会丢 pane 吗？** 按设计不会：pane 的进程挂在独立的持有进程下，换 daemon 不杀它们。
- **侧栏不显示 agent 的状态？** Claude Code、Codex 等在 Berth 的 pane 里启动时自动接上（不改你的配置文件）。
  `berth agent explain <pane>` 说明状态依据什么。
- **快捷键按了没反应？** 可能和别的设置撞了，状态行会说；在 `[keys]` 里换一个。输入法正在拼字时快捷键让给输入法。
- **在自己的终端里看 pane？** `berth attach <pane>`；连按两次 `Ctrl+\` 脱离。
- **Berth 会联网吗？** 不会，除非你打开「每天查一次新版本」（查 GitHub）、或配置了通知命令、远端、浏览器。
- **出了问题怎么查、怎么报？** `berth doctor` 汇总版本、配置的问题、daemon、窗口的 GPU、崩溃记录和最近的错误（只读）。
  要报问题：`berth doctor --save 诊断.txt` 把这些连同几份日志的末尾写进一个文件，主目录和用户名会换掉；发之前打开看一眼。
  窗口、daemon、持有进程崩溃时写在数据目录的 `logs/crash-*.log`。
