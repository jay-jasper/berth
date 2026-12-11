# ADR-0007 Last-Turn baseline 存影子仓库并用 ref 钉住

- 状态：已采纳
- 日期：2026-12-06（迪拜时间）
- 决策人：设计评审（原方案被纠正后的修正决定）

## 背景

原方案把「游离 tree」写进用户的 `.git/objects`，指望过期后被 `git gc` 自动回收，称之为零侵入。核对结果（已确认）：`gc.pruneExpire` 默认 `2.weeks.ago`，没被引用的对象两周后被删，baseline 悬空；用户手动 `git gc --prune=now` 会立刻删掉；把整个工作区写成 blob 会把未跟踪的 `.env`、大文件写进用户的 `.git/objects`。

## 决定

baseline 保存在 Berth 自己的**影子 bare 仓库**里，`objects/info/alternates` 指向用户仓库的对象库以去重；每个 baseline 用 `refs/berth/turns/<turn-id>` 钉住，由 Berth 自己管理过期。用户仓库里不创建 ref、不改配置。捕获集排除 `.gitignore` 里的文件、密钥类文件和超大文件。

## 理由

不污染用户仓库、不被 gc 误回收、密钥和大文件不进用户的对象库。

## 后果（含代价）

- 额外的磁盘占用（影子仓库里的未提交修改与未跟踪文件）。
- 经 alternates 引用的、用户库里可达的对象，若用户改写历史并 gc 可能消失：算 diff 时检查对象存在并明确提示失效；是否把所有被引用 blob 复制进影子仓库待 spike 评估（[04](../04-git-engine.md) 第 3.1 节）。
- 读路径用 gix，写路径用 git CLI（gitoxide 没有 apply/stash/rebase，已确认）。
- S3a 的修订（2026-12-11）：读路径也先用 git CLI（负责人选定），ref 的形态是 `refs/berth/turns/<pane>/<n>/base|head`；实测慢了再换 gix。

## 考虑过的备选

- 在用户仓库里用 `refs/<app>/turns/<id>` 钉住：也能防 gc，但会把未跟踪内容写进用户的对象库，仍有泄密面；可作为「仅已跟踪文件」模式的选项。
- 不存 baseline，只用 `git stash create`：依赖用户仓库状态，且未跟踪文件处理麻烦。

相关：[04](../04-git-engine.md)
