# 命令行参考

由 `berth --help` 生成，不要手改（见 crates/berth-cli/tests/cli_reference.rs）。

## `berth`

```text
Berth：终端与 agent 的工作台

Usage: berth <COMMAND>

Commands:
  daemon          管理本机 daemon
  attach          在当前终端里使用一个 pane（连按两次脱离键脱离）
  hook            agent 的 hook 调用：上报事件（从 stdin 或最后一个参数读事件 JSON）；总是成功
  diff            看改动：默认是最近一轮期间工作区的变化（S3a）
  worktree        worktree：新建、列出、设状态、删除、批准仓库命令（S3c）
  repo            Berth 记住的仓库
  review          审查：批注、发给 agent、按块回滚（S3b）
  turns           列出一个 pane 的回合
  feed            Feed：列出与回答 agent 的权限、计划、提问请求
  agent           agent 的状态
  browser         外部浏览器（Chromium 系，专用 profile）：每个 pane 一个标签页，给 agent 打开、看、点、填网页
  issue           从 GitHub issue 开工：列出开着的；建 worktree、起 agent、把 issue 交给它
  pr              Pull request / CI：把分支上最近一次失败的 CI 日志交给 agent 去修
  remote-control  局域网网页远程控制：状态、配对新设备、列出与吊销设备（要先在配置里写 [remote_control] listen）
  try             一题多做：同一个需求交给几个 agent，各在自己的 worktree 里做；比较、检查、采用一份
  prompt          提示词库：全局（配置目录的 prompts/）与仓库（.berth/prompts/）里的 .md
  chat            Chat pane（ACP 卡片流）：起一个 ACP agent（默认 gemini --acp），和它说话、看卡片
  task            编排：把活派给别的 pane 里的 agent，收回执（做完了叫醒派活的 pane）
  layout          布局模板：把一个窗口的分栏和每一栏跑什么存下来，到别的目录一键摆出来
  run             跑一条快捷命令（berth.toml 或 config.toml 的 [[commands]]）：berth run 名字 参数=值…；不写名字就列出来
  update          查 GitHub 上有没有更新的版本（只查，不下载）
  tab             标签：一个工作区里的终端、改动、文件标签（在 pane 里运行时只能动它所在的工作区）
  workspace       工作区：worktree 或普通目录，各有自己的一排标签
  theme           界面主题：列出，或导入别家的主题文件（iTerm2、Ghostty、base16、Warp）
  style           界面风格（布局与造型）：列出、导入、导出风格文件
  events          状态变化的事件流（NDJSON，每行带 seq）：pane.added/removed/state/exited、attention.added、 feed.added/answered、worktree.added/removed。连接断了输出 events_lost 并退出（退出码 5）
  mcp             MCP 服务端（stdio）：让 Claude Desktop、Cursor 这类 MCP 客户端驱动 Berth
  ai              模型供应商与 agent 命令行：状态、模型列表、测试连接、key（都在这台机器上）
  acp-api         内置的 API agent（ACP，stdio）：Chat pane 用 `berth chat new --api` 起它；供应商见 `berth ai status`
  acp-claude      内置的 Claude API agent（等于 `berth acp-api --provider claude`）；凭证用 ANTHROPIC_API_KEY 或 ant auth login
  schema          机器可读的命令说明（JSON）：子命令、参数、默认值；给出路径只看那一个（如 `berth schema pane prompt`）
  doctor          诊断：版本、配置、daemon、skill、窗口的 GPU、崩溃记录、最近的错误（只读，不拉起 daemon）
  skill           给 agent 安装教它使用 berth 的 skill（写 ~/.claude/skills/berth/SKILL.md 等）
  inbox           收件箱：列出（新到旧）；子命令标记已读 / 未读
  notify          往收件箱加一条通知（--pane 缺省取 $BERTH_PANE_ID）
  open            用 Berth 打开链接（pane 里的 BROWSER 指向它）；没有 Berth 窗口时只开 http(s)
  claude-teams    以 agent teams 模式启动 Claude Code：每个 teammate 开成一个 Berth pane（只能在 Berth 的 pane 里运行）
  ls              列出 pane
  pane            管理 pane
  cp              在本机与远端之间复制文件或目录：berth cp ./a dev:~/x，berth cp dev:~/log ./
  forward         把远端的端口转到本机：berth forward dev 3000[:8080]（前台运行，Ctrl-C 结束）
  remote          远端机器（配置里的 [[remote]]）
  help            Print this message or the help of the given subcommand(s)

Options:
  -h, --help     Print help
  -V, --version  Print version
```

## `berth daemon`

```text
管理本机 daemon

Usage: berth daemon <COMMAND>

Commands:
  start   启动（已在运行时什么也不做）
  stop    停止（pane 里的进程继续运行）
  status  运行状态
  stats   运行状况：处理过多少消息、排着多少、最慢的一条、检查点耗时、各 pane 的历史占用
  proxy   把 stdin/stdout 接到本机 daemon（远端用：`ssh host berth daemon proxy --stdio`；没在跑就先拉起）
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth daemon start`

```text
启动（已在运行时什么也不做）

Usage: berth daemon start

Options:
  -h, --help  Print help
```

## `berth daemon stop`

```text
停止（pane 里的进程继续运行）

Usage: berth daemon stop

Options:
  -h, --help  Print help
```

## `berth daemon status`

```text
运行状态

Usage: berth daemon status [OPTIONS]

Options:
      --json  
  -h, --help  Print help
```

## `berth daemon stats`

```text
运行状况：处理过多少消息、排着多少、最慢的一条、检查点耗时、各 pane 的历史占用

Usage: berth daemon stats [OPTIONS]

Options:
      --json  
  -h, --help  Print help
```

## `berth daemon proxy`

```text
把 stdin/stdout 接到本机 daemon（远端用：`ssh host berth daemon proxy --stdio`；没在跑就先拉起）

Usage: berth daemon proxy [OPTIONS] --stdio

Options:
      --stdio     
      --no-start  daemon 没在跑就退出（不替它启动）
  -h, --help      Print help
```

## `berth attach`

```text
在当前终端里使用一个 pane（连按两次脱离键脱离）

Usage: berth attach [OPTIONS] <PANE>

Arguments:
  <PANE>  

Options:
      --force                    接管正在被别人 attach 的 pane
      --detach-key <DETACH_KEY>  脱离键，形如 ^\（默认）或 ^X；1 秒内连按两次脱离 [default: ^\]
      --remote <REMOTE>          别的机器上的 pane：配置里 [[remote]] 的 name
  -h, --help                     Print help
```

## `berth hook`

```text
agent 的 hook 调用：上报事件（从 stdin 或最后一个参数读事件 JSON）；总是成功

Usage: berth hook [OPTIONS] --agent <AGENT> <EVENT> [PAYLOAD]

Arguments:
  <EVENT>    
  [PAYLOAD]  事件 JSON（Codex 的 notify 这样传）；没有就读 stdin

Options:
      --agent <AGENT>  
      --wait           等 Feed 的回答（权限、计划、提问；最多 140 秒）
  -h, --help           Print help
```

## `berth diff`

```text
看改动：默认是最近一轮期间工作区的变化（S3a）

Usage: berth diff [OPTIONS]

Options:
      --pane <PANE>              
      --dir <DIR>                在这个目录的仓库里找（pane 已关闭、或不经 pane 时）
      --turn <TURN>              第 N 轮
      --since-turn <SINCE_TURN>  从第 N 轮开始到现在
      --uncommitted              仓库 HEAD 对比当前工作区
      --base <BASE>              与这个分支 / 提交的 merge-base 对比当前工作区
      --stat                     只列文件与增删行数
      --json                     
      --worktree <WORKTREE>      看这个 worktree 的（id、路径或分支名；默认看它未提交的改动）
  -h, --help                     Print help
```

## `berth worktree`

```text
worktree：新建、列出、设状态、删除、批准仓库命令（S3c）

Usage: berth worktree <COMMAND>

Commands:
  new      新建：新分支 + 新目录，带上 .worktreeinclude 的本地文件，按 berth.toml 准备；打印路径
  retry    从停下的那一步继续（失败之后、或批准了仓库命令之后）
  ls       列出
  set      设工作区状态与备注
  rm       删除（分支默认保留）
  skip     不运行这次新建剩下的仓库命令（setup、默认 pane），结束新建
  approve  批准仓库 berth.toml 里的命令：先列出来，确认后只批准列出的这几条（agent 不能批准）
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth worktree new`

```text
新建：新分支 + 新目录，带上 .worktreeinclude 的本地文件，按 berth.toml 准备；打印路径

Usage: berth worktree new [OPTIONS] --branch <BRANCH>

Options:
      --branch <BRANCH>  
      --repo <REPO>      仓库里的任意目录（缺省：当前目录）
      --base <BASE>      起点（缺省：仓库默认分支）
      --no-setup         不运行 berth.toml 的 setup
      --wait             等它建完（含 setup）
  -h, --help             Print help
```

## `berth worktree retry`

```text
从停下的那一步继续（失败之后、或批准了仓库命令之后）

Usage: berth worktree retry [OPTIONS] <WORKTREE>

Arguments:
  <WORKTREE>  

Options:
      --wait  
  -h, --help  Print help
```

## `berth worktree ls`

```text
列出

Usage: berth worktree ls [OPTIONS]

Options:
      --repo <REPO>  
      --json         
  -h, --help         Print help
```

## `berth worktree set`

```text
设工作区状态与备注

Usage: berth worktree set [OPTIONS] <WORKTREE>

Arguments:
  <WORKTREE>  

Options:
      --status <STATUS>    todo | in-progress | in-review | completed
      --comment <COMMENT>  
  -h, --help               Print help
```

## `berth worktree rm`

```text
删除（分支默认保留）

Usage: berth worktree rm [OPTIONS] <WORKTREE>

Arguments:
  <WORKTREE>  

Options:
      --force                有未提交的改动、archive 失败或没批准时也删
      --delete-branch        连同分支一起删（未合并时 git 会拒绝）
      --force-delete-branch  连同分支一起删，哪怕没合并
      --discard-local        放弃这个 worktree 里改过 / 新加的本地文件（.env 之类被 git 忽略的）
      --check                只看删除会丢什么（未提交的文件、本地文件、要关的 pane、archive 命令），不删
  -h, --help                 Print help
```

## `berth worktree skip`

```text
不运行这次新建剩下的仓库命令（setup、默认 pane），结束新建

Usage: berth worktree skip <WORKTREE>

Arguments:
  <WORKTREE>  

Options:
  -h, --help  Print help
```

## `berth worktree approve`

```text
批准仓库 berth.toml 里的命令：先列出来，确认后只批准列出的这几条（agent 不能批准）

Usage: berth worktree approve [OPTIONS]

Options:
      --repo <REPO>  
      --list         只列出等批准的命令
      --revoke       撤销这个仓库的全部批准
  -y, --yes          不再问一遍，直接批准列出的命令
  -h, --help         Print help
```

## `berth repo`

```text
Berth 记住的仓库

Usage: berth repo <COMMAND>

Commands:
  add   让 Berth 记住一个仓库
  rm    不再显示（不碰仓库本身）
  ls    
  help  Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth repo add`

```text
让 Berth 记住一个仓库

Usage: berth repo add <PATH>

Arguments:
  <PATH>  

Options:
  -h, --help  Print help
```

## `berth repo rm`

```text
不再显示（不碰仓库本身）

Usage: berth repo rm <PATH>

Arguments:
  <PATH>  

Options:
  -h, --help  Print help
```

## `berth repo ls`

```text
Usage: berth repo ls [OPTIONS]

Options:
      --json  
  -h, --help  Print help
```

## `berth review`

```text
审查：批注、发给 agent、按块回滚（S3b）

Usage: berth review <COMMAND>

Commands:
  blame     一个文件的每一行是哪一轮改的（本轮、第 N 轮，空着 = 回合之外）
  annotate  加一条批注（草稿）
  ls        列出批注与回滚记录
  edit      改一条批注的正文（回到草稿）
  rm        删除一条批注
  resolve   标为已解决（--undo 取消）
  send      把草稿与未解决的批注一次发给 pane 里的 agent（--cancel 取消排队中的发送）
  revert    回滚一个改动块（第 K 块，从 1 开始）
  undo      撤销最近一次回滚
  help      Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth review blame`

```text
一个文件的每一行是哪一轮改的（本轮、第 N 轮，空着 = 回合之外）

Usage: berth review blame [OPTIONS] <FILE>

Arguments:
  <FILE>  

Options:
      --pane <PANE>  
      --dir <DIR>    
      --turn <TURN>  看第几轮结束时的样子（缺省：现在的文件）
      --json         
  -h, --help         Print help
```

## `berth review annotate`

```text
加一条批注（草稿）

Usage: berth review annotate [OPTIONS] --file <FILE> --text <TEXT>

Options:
      --file <FILE>    
      --line <LINE>    
      --lines <LINES>  起-止，如 3-7
      --whole-file     
      --text <TEXT>    
      --pane <PANE>    
      --dir <DIR>      
      --turn <TURN>    批注针对的基准（决定代码片段从哪里取；默认最近一轮，没有 pane 时是未提交）
      --uncommitted    
      --base <BASE>    
  -h, --help           Print help
```

## `berth review ls`

```text
列出批注与回滚记录

Usage: berth review ls [OPTIONS]

Options:
      --json         
      --pane <PANE>  
      --dir <DIR>    
  -h, --help         Print help
```

## `berth review edit`

```text
改一条批注的正文（回到草稿）

Usage: berth review edit [OPTIONS] --text <TEXT> <ID>

Arguments:
  <ID>  

Options:
      --text <TEXT>  
      --pane <PANE>  
      --dir <DIR>    
  -h, --help         Print help
```

## `berth review rm`

```text
删除一条批注

Usage: berth review rm [OPTIONS] <ID>

Arguments:
  <ID>  

Options:
      --pane <PANE>  
      --dir <DIR>    
  -h, --help         Print help
```

## `berth review resolve`

```text
标为已解决（--undo 取消）

Usage: berth review resolve [OPTIONS] <ID>

Arguments:
  <ID>  

Options:
      --undo         
      --pane <PANE>  
      --dir <DIR>    
  -h, --help         Print help
```

## `berth review send`

```text
把草稿与未解决的批注一次发给 pane 里的 agent（--cancel 取消排队中的发送）

Usage: berth review send [OPTIONS]

Options:
      --no-submit    只粘贴，不回车
      --cancel       
      --pane <PANE>  
  -h, --help         Print help
```

## `berth review revert`

```text
回滚一个改动块（第 K 块，从 1 开始）

Usage: berth review revert [OPTIONS] --file <FILE> --hunk <HUNK>

Options:
      --file <FILE>  
      --hunk <HUNK>  
      --check        只检查能不能干净地回滚
      --pane <PANE>  
      --dir <DIR>    
      --turn <TURN>  
      --uncommitted  
      --base <BASE>  
  -h, --help         Print help
```

## `berth review undo`

```text
撤销最近一次回滚

Usage: berth review undo [OPTIONS]

Options:
      --pane <PANE>  
      --dir <DIR>    
  -h, --help         Print help
```

## `berth turns`

```text
列出一个 pane 的回合

Usage: berth turns [OPTIONS]

Options:
      --pane <PANE>  
      --dir <DIR>    
      --json         
  -h, --help         Print help
```

## `berth feed`

```text
Feed：列出与回答 agent 的权限、计划、提问请求

Usage: berth feed <COMMAND>

Commands:
  ls      列出挂起的请求
  answer  回答：allow（权限、计划批准、提问）、always（总是允许）、deny（拒绝、驳回）
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth feed ls`

```text
列出挂起的请求

Usage: berth feed ls [OPTIONS]

Options:
      --json  
  -h, --help  Print help
```

## `berth feed answer`

```text
回答：allow（权限、计划批准、提问）、always（总是允许）、deny（拒绝、驳回）

Usage: berth feed answer [OPTIONS] <ID> <DECISION>

Arguments:
  <ID>        
  <DECISION>  

Options:
      --message <MESSAGE>  拒绝 / 驳回时给 agent 的话
      --answer <ANSWERS>   提问的回答：'问题=选项[,选项…]'，可重复
  -h, --help               Print help
```

## `berth agent`

```text
agent 的状态

Usage: berth agent <COMMAND>

Commands:
  explain  说明一个 pane 的 agent 状态依据什么、现在能不能往里发文字。不含提示词与命令的内容
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth agent explain`

```text
说明一个 pane 的 agent 状态依据什么、现在能不能往里发文字。不含提示词与命令的内容

Usage: berth agent explain [OPTIONS] [PANE]

Arguments:
  [PANE]  默认是当前 pane

Options:
      --json  
  -h, --help  Print help
```

## `berth browser`

```text
外部浏览器（Chromium 系，专用 profile）：每个 pane 一个标签页，给 agent 打开、看、点、填网页

Usage: berth browser [OPTIONS] <COMMAND>

Commands:
  open        打开地址（http、https、file）
  snapshot    无障碍树：每个能操作的元素带一个 ref（形如 e12），给 click / fill 用
  click       点一个元素
  fill        往输入框里填字（先清空）；密码框要用户批准
  press       按一个键：Enter、Tab、Escape、ArrowDown……或者一个字
  eval        在页面里运行 JavaScript，打印结果（要用户批准）
  console     页面的控制台输出（上次取过之后的）
  screenshot  截图，打印 PNG 的路径
  pick        等你在浏览器里点一个元素，打印它的 HTML 与样式（Design Mode）
  help        Print this message or the help of the given subcommand(s)

Options:
      --pane <PANE>  哪个 pane 的标签页（缺省是运行它的 pane）
      --snapshot     做完附一份新的快照
      --json         
  -h, --help         Print help
```

## `berth browser open`

```text
打开地址（http、https、file）

Usage: berth browser open [OPTIONS] <URL>

Arguments:
  <URL>  

Options:
      --pane <PANE>  哪个 pane 的标签页（缺省是运行它的 pane）
      --snapshot     做完附一份新的快照
      --json         
  -h, --help         Print help
```

## `berth browser snapshot`

```text
无障碍树：每个能操作的元素带一个 ref（形如 e12），给 click / fill 用

Usage: berth browser snapshot [OPTIONS]

Options:
      --pane <PANE>  哪个 pane 的标签页（缺省是运行它的 pane）
      --snapshot     做完附一份新的快照
      --json         
  -h, --help         Print help
```

## `berth browser click`

```text
点一个元素

Usage: berth browser click [OPTIONS] <REF>

Arguments:
  <REF>  

Options:
      --pane <PANE>  哪个 pane 的标签页（缺省是运行它的 pane）
      --snapshot     做完附一份新的快照
      --json         
  -h, --help         Print help
```

## `berth browser fill`

```text
往输入框里填字（先清空）；密码框要用户批准

Usage: berth browser fill [OPTIONS] <REF> <TEXT>

Arguments:
  <REF>   
  <TEXT>  

Options:
      --pane <PANE>  哪个 pane 的标签页（缺省是运行它的 pane）
      --snapshot     做完附一份新的快照
      --json         
  -h, --help         Print help
```

## `berth browser press`

```text
按一个键：Enter、Tab、Escape、ArrowDown……或者一个字

Usage: berth browser press [OPTIONS] <KEY>

Arguments:
  <KEY>  

Options:
      --pane <PANE>  哪个 pane 的标签页（缺省是运行它的 pane）
      --snapshot     做完附一份新的快照
      --json         
  -h, --help         Print help
```

## `berth browser eval`

```text
在页面里运行 JavaScript，打印结果（要用户批准）

Usage: berth browser eval [OPTIONS] <JS>

Arguments:
  <JS>  

Options:
      --pane <PANE>  哪个 pane 的标签页（缺省是运行它的 pane）
      --snapshot     做完附一份新的快照
      --json         
  -h, --help         Print help
```

## `berth browser console`

```text
页面的控制台输出（上次取过之后的）

Usage: berth browser console [OPTIONS]

Options:
      --pane <PANE>  哪个 pane 的标签页（缺省是运行它的 pane）
      --snapshot     做完附一份新的快照
      --json         
  -h, --help         Print help
```

## `berth browser screenshot`

```text
截图，打印 PNG 的路径

Usage: berth browser screenshot [OPTIONS]

Options:
      --out <OUT>    
      --pane <PANE>  哪个 pane 的标签页（缺省是运行它的 pane）
      --snapshot     做完附一份新的快照
      --json         
  -h, --help         Print help
```

## `berth browser pick`

```text
等你在浏览器里点一个元素，打印它的 HTML 与样式（Design Mode）

Usage: berth browser pick [OPTIONS]

Options:
      --pane <PANE>  哪个 pane 的标签页（缺省是运行它的 pane）
      --snapshot     做完附一份新的快照
      --json         
  -h, --help         Print help
```

## `berth issue`

```text
从 GitHub issue 开工：列出开着的；建 worktree、起 agent、把 issue 交给它

Usage: berth issue <COMMAND>

Commands:
  ls     列出开着的 issue（用这台机器上的 gh）
  start  建 worktree（分支 issue-<编号>-…）、在里面起 agent（-- 后面的命令，缺省 claude），等它空闲把 issue 交给它；打印路径与 pane
  help   Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth issue ls`

```text
列出开着的 issue（用这台机器上的 gh）

Usage: berth issue ls [OPTIONS]

Options:
      --repo <REPO>  仓库里的任意目录（缺省：当前目录）
  -h, --help         Print help
```

## `berth issue start`

```text
建 worktree（分支 issue-<编号>-…）、在里面起 agent（-- 后面的命令，缺省 claude），等它空闲把 issue 交给它；打印路径与 pane

Usage: berth issue start [OPTIONS] <NUMBER> [-- <ARGV>...]

Arguments:
  <NUMBER>   
  [ARGV]...  

Options:
      --repo <REPO>  
  -h, --help         Print help
```

## `berth pr`

```text
Pull request / CI：把分支上最近一次失败的 CI 日志交给 agent 去修

Usage: berth pr <COMMAND>

Commands:
  fix   这个 pane 所在分支最近一次失败的 CI：取失败日志的末尾交给 pane 里的 agent（用本机的 gh）
  help  Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth pr fix`

```text
这个 pane 所在分支最近一次失败的 CI：取失败日志的末尾交给 pane 里的 agent（用本机的 gh）

Usage: berth pr fix [OPTIONS] <PANE>

Arguments:
  <PANE>  

Options:
      --wait  等 agent 做完这一轮
  -h, --help  Print help
```

## `berth remote-control`

```text
局域网网页远程控制：状态、配对新设备、列出与吊销设备（要先在配置里写 [remote_control] listen）

Usage: berth remote-control <COMMAND>

Commands:
  status   地址与证书指纹
  pair     打印一个 6 位配对码（5 分钟、一次有效）
  devices  列出配过对的设备
  revoke   吊销一台设备
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth remote-control status`

```text
地址与证书指纹

Usage: berth remote-control status

Options:
  -h, --help  Print help
```

## `berth remote-control pair`

```text
打印一个 6 位配对码（5 分钟、一次有效）

Usage: berth remote-control pair

Options:
  -h, --help  Print help
```

## `berth remote-control devices`

```text
列出配过对的设备

Usage: berth remote-control devices

Options:
  -h, --help  Print help
```

## `berth remote-control revoke`

```text
吊销一台设备

Usage: berth remote-control revoke <ID>

Arguments:
  <ID>  

Options:
  -h, --help  Print help
```

## `berth try`

```text
一题多做：同一个需求交给几个 agent，各在自己的 worktree 里做；比较、检查、采用一份

Usage: berth try <COMMAND>

Commands:
  start  开始：每个 agent 一个 worktree（分支 try-<名字>-<agent>），同一个需求派给每个；打印 agent、路径、pane
  ls     比较：每份的派活状态、改了几个文件、加减几行
  check  在每份里跑同一个检查命令（-- 后面），打印每份的结果
  adopt  采用一份：别的 worktree 连同分支删掉（有没提交的改动就停下，--force 照删）；打印留下的分支与合并的命令
  help   Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth try start`

```text
开始：每个 agent 一个 worktree（分支 try-<名字>-<agent>），同一个需求派给每个；打印 agent、路径、pane

Usage: berth try start [OPTIONS] --text <TEXT> <NAME>

Arguments:
  <NAME>  

Options:
      --text <TEXT>     
      --agent <AGENTS>  agent 的命令（可重复；一串参数用 JSON 写，如 '["codex","--full-auto"]'）；不写用配置的 [try] agents
      --repo <REPO>     
  -h, --help            Print help
```

## `berth try ls`

```text
比较：每份的派活状态、改了几个文件、加减几行

Usage: berth try ls [OPTIONS] <NAME>

Arguments:
  <NAME>  

Options:
      --repo <REPO>  
  -h, --help         Print help
```

## `berth try check`

```text
在每份里跑同一个检查命令（-- 后面），打印每份的结果

Usage: berth try check [OPTIONS] <NAME> -- <ARGV>...

Arguments:
  <NAME>     
  <ARGV>...  

Options:
      --repo <REPO>        
      --timeout <TIMEOUT>  最多等多少秒 [default: 600]
  -h, --help               Print help
```

## `berth try adopt`

```text
采用一份：别的 worktree 连同分支删掉（有没提交的改动就停下，--force 照删）；打印留下的分支与合并的命令

Usage: berth try adopt [OPTIONS] <NAME> <AGENT>

Arguments:
  <NAME>   
  <AGENT>  

Options:
      --force        
      --repo <REPO>  
  -h, --help         Print help
```

## `berth prompt`

```text
提示词库：全局（配置目录的 prompts/）与仓库（.berth/prompts/）里的 .md

Usage: berth prompt <COMMAND>

Commands:
  ls    列出（带 --pane 时加上那个 pane 所在仓库的）
  show  打印一个提示词的正文；--set 名字=值 填参数
  send  填好参数，交给 pane 里的 agent（参数没填完不送）
  help  Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth prompt ls`

```text
列出（带 --pane 时加上那个 pane 所在仓库的）

Usage: berth prompt ls [OPTIONS]

Options:
      --pane <PANE>  
  -h, --help         Print help
```

## `berth prompt show`

```text
打印一个提示词的正文；--set 名字=值 填参数

Usage: berth prompt show [OPTIONS] <NAME>

Arguments:
  <NAME>  

Options:
      --pane <PANE>  
      --set <SET>    
  -h, --help         Print help
```

## `berth prompt send`

```text
填好参数，交给 pane 里的 agent（参数没填完不送）

Usage: berth prompt send [OPTIONS] --pane <PANE> <NAME>

Arguments:
  <NAME>  

Options:
      --pane <PANE>  
      --set <SET>    
  -h, --help         Print help
```

## `berth chat`

```text
Chat pane（ACP 卡片流）：起一个 ACP agent（默认 gemini --acp），和它说话、看卡片

Usage: berth chat <COMMAND>

Commands:
  new       开一个 Chat pane，打印它的编号；命令不写就用 config.toml 的 [chat] agent
  continue  在终端里接着这个 Chat 的会话（agent 要支持 session/load），打印新的终端 pane；Chat 关掉
  send      说一句话（这一轮还在进行就排着）
  read      打印卡片
  cancel    取消这一轮
  help      Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth chat new`

```text
开一个 Chat pane，打印它的编号；命令不写就用 config.toml 的 [chat] agent

Usage: berth chat new [OPTIONS] [-- <ARGV>...]

Arguments:
  [ARGV]...  

Options:
      --cwd <CWD>      
      --title <TITLE>  
      --from <FROM>    接着这个终端 pane 里 agent 的会话（agent 要支持 session/load），接上了把它关掉
      --api            用内置的 API agent（设置里给 Chat 选的那家，没选就是 Claude），不用 config.toml 里的其它 agent
  -h, --help           Print help
```

## `berth chat continue`

```text
在终端里接着这个 Chat 的会话（agent 要支持 session/load），打印新的终端 pane；Chat 关掉

Usage: berth chat continue <PANE>

Arguments:
  <PANE>  

Options:
  -h, --help  Print help
```

## `berth chat send`

```text
说一句话（这一轮还在进行就排着）

Usage: berth chat send [OPTIONS] --text <TEXT> <PANE>

Arguments:
  <PANE>  

Options:
      --text <TEXT>  
      --wait         等这一轮结束，打印这期间的卡片
  -h, --help         Print help
```

## `berth chat read`

```text
打印卡片

Usage: berth chat read [OPTIONS] <PANE>

Arguments:
  <PANE>  

Options:
      --after <AFTER>  只要序号大于它的 [default: 0]
      --follow         一直看着，有新的就打印（Ctrl-C 结束）
      --json           
  -h, --help           Print help
```

## `berth chat cancel`

```text
取消这一轮

Usage: berth chat cancel <PANE>

Arguments:
  <PANE>  

Options:
  -h, --help  Print help
```

## `berth task`

```text
编排：把活派给别的 pane 里的 agent，收回执（做完了叫醒派活的 pane）

Usage: berth task <COMMAND>

Commands:
  new   开一件活，打印 task 编号。在 pane 里运行时，这个 pane 是协调者：回执到了往它里面送一行
  send  把活交给一个 pane（等它的 agent 空闲再送），打印 dispatch 编号
  done  交回执（只能在收这件活的 pane 里运行）
  wait  等这几件活有结果（交了回执、这一轮结束了没交、或者失败了）
  ls    列出
  help  Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth task new`

```text
开一件活，打印 task 编号。在 pane 里运行时，这个 pane 是协调者：回执到了往它里面送一行

Usage: berth task new [OPTIONS] --text <TEXT>

Options:
      --text <TEXT>  
      --run <RUN>    归到哪一次编排（缺省是协调者 pane 的编号）
      --quiet        回执到了不往协调者里送
  -h, --help         Print help
```

## `berth task send`

```text
把活交给一个 pane（等它的 agent 空闲再送），打印 dispatch 编号

Usage: berth task send --to <TO> <TASK>

Arguments:
  <TASK>  

Options:
      --to <TO>  
  -h, --help     Print help
```

## `berth task done`

```text
交回执（只能在收这件活的 pane 里运行）

Usage: berth task done [OPTIONS] <DISPATCH>

Arguments:
  <DISPATCH>  

Options:
      --result <RESULT>            
      --result-file <RESULT_FILE>  
  -h, --help                       Print help
```

## `berth task wait`

```text
等这几件活有结果（交了回执、这一轮结束了没交、或者失败了）

Usage: berth task wait [OPTIONS] [TASKS]...

Arguments:
  [TASKS]...  

Options:
      --any                有一件就返回
      --timeout <TIMEOUT>  最多等几秒
      --json               
  -h, --help               Print help
```

## `berth task ls`

```text
列出

Usage: berth task ls [OPTIONS]

Options:
      --run <RUN>  
      --json       
  -h, --help       Print help
```

## `berth layout`

```text
布局模板：把一个窗口的分栏和每一栏跑什么存下来，到别的目录一键摆出来

Usage: berth layout <COMMAND>

Commands:
  save  存下现在的窗口（在 pane 里运行时是它所在的窗口）；目录在 --dir（缺省当前目录）底下的存成相对的
  open  按模板开一个新窗口，每一栏新开一个 pane；相对的目录以 --dir（缺省当前目录）为准
  ls    
  rm    
  help  Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth layout save`

```text
存下现在的窗口（在 pane 里运行时是它所在的窗口）；目录在 --dir（缺省当前目录）底下的存成相对的

Usage: berth layout save [OPTIONS] <NAME>

Arguments:
  <NAME>  

Options:
      --dir <DIR>  
  -h, --help       Print help
```

## `berth layout open`

```text
按模板开一个新窗口，每一栏新开一个 pane；相对的目录以 --dir（缺省当前目录）为准

Usage: berth layout open [OPTIONS] <NAME>

Arguments:
  <NAME>  

Options:
      --dir <DIR>  
  -h, --help       Print help
```

## `berth layout ls`

```text
Usage: berth layout ls

Options:
  -h, --help  Print help
```

## `berth layout rm`

```text
Usage: berth layout rm <NAME>

Arguments:
  <NAME>  

Options:
  -h, --help  Print help
```

## `berth run`

```text
跑一条快捷命令（berth.toml 或 config.toml 的 [[commands]]）：berth run 名字 参数=值…；不写名字就列出来

Usage: berth run [OPTIONS] [NAME [ARG=VALUE]]...

Arguments:
  [NAME [ARG=VALUE]]...  

Options:
      --list       只列出来
      --dir <DIR>  在哪个目录（缺省：当前目录）
      --yes        看过了，直接批准仓库的命令
      --json       
  -h, --help       Print help
```

## `berth update`

```text
查 GitHub 上有没有更新的版本（只查，不下载）

Usage: berth update

Options:
  -h, --help  Print help
```

## `berth tab`

```text
标签：一个工作区里的终端、改动、文件标签（在 pane 里运行时只能动它所在的工作区）

Usage: berth tab <COMMAND>

Commands:
  ls      列出一个工作区的标签（* 是当前的）
  new     新开一个终端标签（不给命令就是 shell），或 --review 开一个改动标签；打印标签 id 与 pane id
  open    开一个只看的文件标签：路径，可以带 :行号
  select  切到这个标签
  close   关掉这个标签（终端标签里的 pane 一起关，能撤销）
  rename  给标签起名字（"" 清掉，回到自动的名字）
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth tab ls`

```text
列出一个工作区的标签（* 是当前的）

Usage: berth tab ls [OPTIONS]

Options:
      --workspace <WORKSPACE>  哪个工作区（缺省：在 pane 里是它的工作区，否则按当前目录找）
      --json                   
  -h, --help                   Print help
```

## `berth tab new`

```text
新开一个终端标签（不给命令就是 shell），或 --review 开一个改动标签；打印标签 id 与 pane id

Usage: berth tab new [OPTIONS] [-- <CMD>...]

Arguments:
  [CMD]...  

Options:
      --workspace <WORKSPACE>  
      --review <REVIEW>        开一个看这个 pane 改动的标签
  -h, --help                   Print help
```

## `berth tab open`

```text
开一个只看的文件标签：路径，可以带 :行号

Usage: berth tab open [OPTIONS] <FILE>

Arguments:
  <FILE>  

Options:
      --workspace <WORKSPACE>  
  -h, --help                   Print help
```

## `berth tab select`

```text
切到这个标签

Usage: berth tab select <TAB>

Arguments:
  <TAB>  

Options:
  -h, --help  Print help
```

## `berth tab close`

```text
关掉这个标签（终端标签里的 pane 一起关，能撤销）

Usage: berth tab close <TAB>

Arguments:
  <TAB>  

Options:
  -h, --help  Print help
```

## `berth tab rename`

```text
给标签起名字（"" 清掉，回到自动的名字）

Usage: berth tab rename <TAB> <TITLE>

Arguments:
  <TAB>    
  <TITLE>  

Options:
  -h, --help  Print help
```

## `berth workspace`

```text
工作区：worktree 或普通目录，各有自己的一排标签

Usage: berth workspace <COMMAND>

Commands:
  ls     列出全部工作区
  level  改放手程度：careful（谨慎，缺省）、normal（常规：Chat 写文件不再问）、free（放手：开终端也不问、仓库命令不等批准）。pane 里不能改
  help   Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth workspace ls`

```text
列出全部工作区

Usage: berth workspace ls [OPTIONS]

Options:
      --json  
  -h, --help  Print help
```

## `berth workspace level`

```text
改放手程度：careful（谨慎，缺省）、normal（常规：Chat 写文件不再问）、free（放手：开终端也不问、仓库命令不等批准）。pane 里不能改

Usage: berth workspace level <WORKSPACE> <LEVEL>

Arguments:
  <WORKSPACE>  
  <LEVEL>      

Options:
  -h, --help  Print help
```

## `berth theme`

```text
界面主题：列出，或导入别家的主题文件（iTerm2、Ghostty、base16、Warp）

Usage: berth theme <COMMAND>

Commands:
  ls      列出全部主题（* 是正在用的）
  import  导入一个主题文件到配置目录的 themes/（按内容判断格式）
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth theme ls`

```text
列出全部主题（* 是正在用的）

Usage: berth theme ls

Options:
  -h, --help  Print help
```

## `berth theme import`

```text
导入一个主题文件到配置目录的 themes/（按内容判断格式）

Usage: berth theme import <FILE>

Arguments:
  <FILE>  主题文件

Options:
  -h, --help  Print help
```

## `berth style`

```text
界面风格（布局与造型）：列出、导入、导出风格文件

Usage: berth style <COMMAND>

Commands:
  ls      列出全部风格（* 是正在用的）
  import  导入一个风格文件到配置目录的 styles/
  export  把一个风格（内置的也行）存成文件；不给文件名就打到标准输出
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth style ls`

```text
列出全部风格（* 是正在用的）

Usage: berth style ls

Options:
  -h, --help  Print help
```

## `berth style import`

```text
导入一个风格文件到配置目录的 styles/

Usage: berth style import <FILE>

Arguments:
  <FILE>  风格文件（.toml）

Options:
  -h, --help  Print help
```

## `berth style export`

```text
把一个风格（内置的也行）存成文件；不给文件名就打到标准输出

Usage: berth style export <NAME> [FILE]

Arguments:
  <NAME>  风格的名字
  [FILE]  写到这个文件

Options:
  -h, --help  Print help
```

## `berth events`

```text
状态变化的事件流（NDJSON，每行带 seq）：pane.added/removed/state/exited、attention.added、 feed.added/answered、worktree.added/removed。连接断了输出 events_lost 并退出（退出码 5）

Usage: berth events [OPTIONS]

Options:
      --filter <FILTER>  只要这些类型（逗号分隔；`pane.*` 要一类）
  -h, --help             Print help
```

## `berth mcp`

```text
MCP 服务端（stdio）：让 Claude Desktop、Cursor 这类 MCP 客户端驱动 Berth

Usage: berth mcp

Options:
  -h, --help  Print help
```

## `berth ai`

```text
模型供应商与 agent 命令行：状态、模型列表、测试连接、key（都在这台机器上）

Usage: berth ai <COMMAND>

Commands:
  status  每家的状态：装没装、版本、有没有凭证（不显示 key，只显示末 4 位）
  models  列出这家能用的模型（调它免费的列模型接口）
  test    测试连接（只调列模型接口，不花钱）
  key     存、删 key（存在系统钥匙串）
  help    Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth ai status`

```text
每家的状态：装没装、版本、有没有凭证（不显示 key，只显示末 4 位）

Usage: berth ai status [OPTIONS]

Options:
      --json  
  -h, --help  Print help
```

## `berth ai models`

```text
列出这家能用的模型（调它免费的列模型接口）

Usage: berth ai models [OPTIONS] <PROVIDER>

Arguments:
  <PROVIDER>  

Options:
      --base-url <BASE_URL>  改接口地址（代理、私有部署）
      --json                 
  -h, --help                 Print help
```

## `berth ai test`

```text
测试连接（只调列模型接口，不花钱）

Usage: berth ai test [OPTIONS] <PROVIDER>

Arguments:
  <PROVIDER>  

Options:
      --base-url <BASE_URL>  改接口地址（代理、私有部署）
      --json                 
  -h, --help                 Print help
```

## `berth ai key`

```text
存、删 key（存在系统钥匙串）

Usage: berth ai key <COMMAND>

Commands:
  set   存 key：从标准输入读一行（不接受命令行参数里的 key）；空行等于删除
  rm    删掉存着的 key
  help  Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth ai key set`

```text
存 key：从标准输入读一行（不接受命令行参数里的 key）；空行等于删除

Usage: berth ai key set <PROVIDER>

Arguments:
  <PROVIDER>  

Options:
  -h, --help  Print help
```

## `berth ai key rm`

```text
删掉存着的 key

Usage: berth ai key rm <PROVIDER>

Arguments:
  <PROVIDER>  

Options:
  -h, --help  Print help
```

## `berth acp-api`

```text
内置的 API agent（ACP，stdio）：Chat pane 用 `berth chat new --api` 起它；供应商见 `berth ai status`

Usage: berth acp-api [OPTIONS] --provider <PROVIDER>

Options:
      --provider <PROVIDER>  供应商（如 claude、openai、deepseek、ollama）
      --model <MODEL>        
      --effort <EFFORT>      想多深：low / medium / high / xhigh / max [default: medium]
      --base-url <BASE_URL>  改接口地址（代理、私有部署）
  -h, --help                 Print help
```

## `berth acp-claude`

```text
内置的 Claude API agent（等于 `berth acp-api --provider claude`）；凭证用 ANTHROPIC_API_KEY 或 ant auth login

Usage: berth acp-claude [OPTIONS]

Options:
      --model <MODEL>    [default: claude-opus-5-6]
      --effort <EFFORT>  想多深：low / medium / high / xhigh / max [default: medium]
  -h, --help             Print help
```

## `berth schema`

```text
机器可读的命令说明（JSON）：子命令、参数、默认值；给出路径只看那一个（如 `berth schema pane prompt`）

Usage: berth schema [PATH]...

Arguments:
  [PATH]...  

Options:
  -h, --help  Print help
```

## `berth doctor`

```text
诊断：版本、配置、daemon、skill、窗口的 GPU、崩溃记录、最近的错误（只读，不拉起 daemon）

Usage: berth doctor [OPTIONS]

Options:
      --save <SAVE>  另外把几份日志的末尾一起写进这个文件（主目录、用户名换掉），发不发由你
  -h, --help         Print help
```

## `berth skill`

```text
给 agent 安装教它使用 berth 的 skill（写 ~/.claude/skills/berth/SKILL.md 等）

Usage: berth skill <COMMAND>

Commands:
  install  安装（默认 claude，以及已配置的 codex）
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth skill install`

```text
安装（默认 claude，以及已配置的 codex）

Usage: berth skill install [OPTIONS]

Options:
      --agent <AGENT>  
  -h, --help           Print help
```

## `berth inbox`

```text
收件箱：列出（新到旧）；子命令标记已读 / 未读

Usage: berth inbox [OPTIONS] [COMMAND]

Commands:
  read    标为已读
  unread  标为未读（回退一轮）
  help    Print this message or the help of the given subcommand(s)

Options:
      --unread  只列未读
      --json    
      --follow  列完之后继续打印新到的条目
  -h, --help    Print help
```

## `berth inbox read`

```text
标为已读

Usage: berth inbox read <PANE>

Arguments:
  <PANE>  

Options:
  -h, --help  Print help
```

## `berth inbox unread`

```text
标为未读（回退一轮）

Usage: berth inbox unread <PANE>

Arguments:
  <PANE>  

Options:
  -h, --help  Print help
```

## `berth notify`

```text
往收件箱加一条通知（--pane 缺省取 $BERTH_PANE_ID）

Usage: berth notify [OPTIONS] [TITLE] [BODY]

Arguments:
  [TITLE]  
  [BODY]   

Options:
      --pane <PANE>  
      --test         不发通知：立刻用一条假通知跑一次配置里的 `[notify] command`，说明成没成
  -h, --help         Print help
```

## `berth open`

```text
用 Berth 打开链接（pane 里的 BROWSER 指向它）；没有 Berth 窗口时只开 http(s)

Usage: berth open <URLS>...

Arguments:
  <URLS>...  

Options:
  -h, --help  Print help
```

## `berth claude-teams`

```text
以 agent teams 模式启动 Claude Code：每个 teammate 开成一个 Berth pane（只能在 Berth 的 pane 里运行）

Usage: berth claude-teams [ARGS]...

Arguments:
  [ARGS]...  原样交给 claude 的参数

Options:
  -h, --help  Print help
```

## `berth ls`

```text
列出 pane

Usage: berth ls [OPTIONS]

Options:
      --json                 
      --worktree <WORKTREE>  只列这个 worktree 的（id、路径或分支名）
  -h, --help                 Print help
```

## `berth pane`

```text
管理 pane

Usage: berth pane <COMMAND>

Commands:
  new         新建 pane（默认运行 $SHELL / %COMSPEC%），打印 PaneId
  close       关闭 pane（结束其进程树）
  undo-close  恢复刚关掉的 pane（在窗口里关的、`close --undo` 关的）；不写是哪个就恢复最近的
  sleep       让闲着的 agent 休眠：停掉进程、省内存，画面留着；唤醒时接回会话。 有未读、排队的文字、监听的端口、窗口正显示着它时拒绝
  wake        唤醒休眠的 pane
  rename      给 pane 起名字（侧栏里显示它，优先于程序设的标题）；名字给 "" 时清掉
  send        向 pane 输入
  prompt      把一段话交给 pane 里的 agent（粘贴并回车）；--wait 等这一轮做完才返回（回合号、状态、最后几行）
  capture     当前屏幕文本
  resize      改变 pane 尺寸
  help        Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth pane new`

```text
新建 pane（默认运行 $SHELL / %COMSPEC%），打印 PaneId

Usage: berth pane new [OPTIONS] [-- <CMD>...]

Arguments:
  [CMD]...  

Options:
      --cwd <CWD>            
      --worktree <WORKTREE>  在这个 worktree 里开（id、路径或分支名）
      --size <SIZE>          COLSxROWS；缺省取当前终端尺寸
      --tab <TAB>            放进这个终端标签（在它当前栏右边分）；不给就新开一个标签
  -h, --help                 Print help
```

## `berth pane close`

```text
关闭 pane（结束其进程树）

Usage: berth pane close [OPTIONS] <PANE>

Arguments:
  <PANE>  

Options:
      --grace <GRACE>  宽限时间，如 500ms、2s [default: 2s]
      --undo           先留一阵（配置 [pane] undo_close_secs），期间可以用 `berth pane undo-close` 恢复
  -h, --help           Print help
```

## `berth pane undo-close`

```text
恢复刚关掉的 pane（在窗口里关的、`close --undo` 关的）；不写是哪个就恢复最近的

Usage: berth pane undo-close [PANE]

Arguments:
  [PANE]  

Options:
  -h, --help  Print help
```

## `berth pane sleep`

```text
让闲着的 agent 休眠：停掉进程、省内存，画面留着；唤醒时接回会话。 有未读、排队的文字、监听的端口、窗口正显示着它时拒绝

Usage: berth pane sleep <PANE>

Arguments:
  <PANE>  

Options:
  -h, --help  Print help
```

## `berth pane wake`

```text
唤醒休眠的 pane

Usage: berth pane wake <PANE>

Arguments:
  <PANE>  

Options:
  -h, --help  Print help
```

## `berth pane rename`

```text
给 pane 起名字（侧栏里显示它，优先于程序设的标题）；名字给 "" 时清掉

Usage: berth pane rename <PANE> <NAME>

Arguments:
  <PANE>  
  <NAME>  

Options:
  -h, --help  Print help
```

## `berth pane send`

```text
向 pane 输入

Usage: berth pane send [OPTIONS] <PANE>

Arguments:
  <PANE>  

Options:
      --text <TEXT>  
      --stdin        读完标准输入后发送
      --raw <RAW>    十六进制字节
      --enter        末尾追加回车
  -h, --help         Print help
```

## `berth pane prompt`

```text
把一段话交给 pane 里的 agent（粘贴并回车）；--wait 等这一轮做完才返回（回合号、状态、最后几行）

Usage: berth pane prompt [OPTIONS] <PANE>

Arguments:
  <PANE>  

Options:
      --text <TEXT>        
      --stdin              读完标准输入后发送
      --wait               等 agent 做完这一轮（完成、出错或停下来等确认）
      --timeout <TIMEOUT>  最多等多少秒（默认 600） [default: 600]
      --json               
  -h, --help               Print help
```

## `berth pane capture`

```text
当前屏幕文本

Usage: berth pane capture [OPTIONS] <PANE>

Arguments:
  <PANE>  

Options:
      --lines <LINES>  只取最后 N 行（0 = 整屏） [default: 0]
  -h, --help           Print help
```

## `berth pane resize`

```text
改变 pane 尺寸

Usage: berth pane resize <PANE> <SIZE>

Arguments:
  <PANE>  
  <SIZE>  

Options:
  -h, --help  Print help
```

## `berth cp`

```text
在本机与远端之间复制文件或目录：berth cp ./a dev:~/x，berth cp dev:~/log ./

Usage: berth cp <ARGS> <ARGS>...

Arguments:
  <ARGS> <ARGS>...  源…… 目标；远端的写成 <远端名>:<路径>（相对远端的 HOME）

Options:
  -h, --help  Print help
```

## `berth forward`

```text
把远端的端口转到本机：berth forward dev 3000[:8080]（前台运行，Ctrl-C 结束）

Usage: berth forward <NAME> <PORT>

Arguments:
  <NAME>  配置里 [[remote]] 的 name
  <PORT>  <远端端口>[:<本机端口>]

Options:
  -h, --help  Print help
```

## `berth remote`

```text
远端机器（配置里的 [[remote]]）

Usage: berth remote <COMMAND>

Commands:
  install  经 SSH 把同版本的 Berth 装到远端（~/.local/share/berth/bin/<版本>/）
  help     Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## `berth remote install`

```text
经 SSH 把同版本的 Berth 装到远端（~/.local/share/berth/bin/<版本>/）

Usage: berth remote install [OPTIONS] <NAME>

Arguments:
  <NAME>  配置里 [[remote]] 的 name

Options:
      --from <FROM>  远端包（berth-<版本>-<架构>-linux.tar.gz）；缺省用 app 里带的
  -h, --help         Print help
```
