# S6f：发布 设计

- 日期：2026-12-20
- 状态：已批准（2026-12-20，第 7 节四项都按建议）
- 上游：[S6 总规格](2026-12-18-s6-mvp-design.md) 第 2 节、第 6 节决定 4；[docs/07](../../07-input-ime-a11y.md) 第 6 节（无障碍）；[docs/12](../../12-roadmap.md) P3。
- 负责人已定（2026-12-20）：**macOS 先不签名，留好签名口子**——CI 写好签名与公证的步骤，GitHub Secrets 里有证书时自动签，没有就跳过。

## 1. 现状（2026-12-20 核对代码）

- 打包：只有开发用的 `scripts/bundle-macos.sh`，本机 debug/release 构建拼出 `Berth.app`（四个可执行文件 + Info.plist），ad-hoc 签名。没有 .dmg、没有图标、没有发布流程。
- 版本号：18 个 crate 都是 `0.0.0`，`berth --version` 也是 0.0.0。没有 tag、没有 GitHub Release。
- 可执行文件互相按「同目录」找（`berthd`、`berth`、`berth-pty`），装进 .app 的 `Contents/MacOS/` 后不用改。
- 远端（S6e）要求远端机器上装着 `berth`，目前只能自己从源码编。
- 无障碍：macOS 画布报 `AXTextArea`，值只有光标所在的那一行（`AccessibleSnapshot { line }`）；Windows、Linux 的 `set_accessible_text` 是空的。

## 2. 目标

1. 手动触发一次 CI（填版本号），产出：macOS 的 `Berth-<版本>-arm64.dmg`；Linux 远端用的 `berth-<版本>-x86_64-linux.tar.gz`（只有 `berth`、`berthd`、`berth-pty`，静态链接）；挂在一个**草稿** GitHub Release 上，由负责人看过后自己点发布。
2. 证书在 Secrets 里时，同一流程给 .app 签 Developer ID、开 hardened runtime、公证、staple；不在时跳过这些步骤并在日志里写明「未签名」。
3. 版本号统一：工作区一个版本号，发布时 tag、Info.plist、`berth --version` 一致。
4. macOS 基础无障碍：读屏能读可见的几行、当前行与光标位置、选中的文字；新输出合并后播报。

## 3. 不做

- Windows 安装包（MSIX / Authenticode）、Linux 桌面安装包（deb / rpm / AppImage）：等真机（S5b 同理）。
- Windows、Linux 的无障碍：要真机和读屏器验收，和安装包一起做。
- 自动更新、Homebrew cask、Intel Mac（见决定 1）。
- 应用图标：先用系统默认图标（见决定 4）。
- 把 `berth` 放进 PATH 的安装步骤：README 写一行 `ln -s` 的办法，不在应用里做。

## 4. 做法

### 4.1 版本号

- 根 `Cargo.toml` 的 `[workspace.package]` 加 `version = "0.1.0"`，各 crate 改成 `version.workspace = true`（`tools/oracle`、`fuzz` 不在工作区，不动）。
- 发布流程的输入 `version`（如 `0.1.0`）必须等于工作区版本，不等就失败——改版本号走正常提交，流程不改代码。tag 是 `v<版本>`。

### 4.2 macOS 包

- `scripts/bundle-macos.sh` 扩成发布也用：加 `--target <triple>`；Info.plist 加 `NSHumanReadableCopyright`、`LSApplicationCategoryType = public.app-category.developer-tools`。默认行为不变（开发时照旧 ad-hoc）。
- 新 `scripts/package-macos.sh <app> <版本>`：
  - 有签名身份（环境变量 `BERTH_SIGN_IDENTITY`）时，从里到外逐个签：四个可执行文件、再签 .app，`--options runtime --timestamp`，不用 `--deep`；没有时 ad-hoc。
  - `hdiutil create -format UDZO`，盘里放 `Berth.app` 和指向 `/Applications` 的链接。
  - 有公证凭据（`BERTH_NOTARY_KEY`、`BERTH_NOTARY_KEY_ID`、`BERTH_NOTARY_ISSUER`，App Store Connect API key）时：`xcrun notarytool submit --wait`，然后 `xcrun stapler staple` dmg。
  - 最后自检：`codesign --verify --strict` 每个文件；签过名的再跑 `spctl -a -t open --context context:primary-signature`。
- hardened runtime 不需要额外 entitlements：没有 JIT、不加载外部库；`berth-pty` 复制到数据目录后签名跟着文件走（签名嵌在 Mach-O 里）。

### 4.3 Linux 远端包

- 目标 `x86_64-unknown-linux-musl`，静态链接（rusqlite 已经是 bundled），不依赖远端的 glibc 版本。只编 `berth-cli`、`berthd`、`berth-pty`，不碰 GTK。
- CI 在 ubuntu 上装 `musl-tools`，编完在同一台 runner 上跑一次自检：解开 tar，`./berth --version`，再 `BERTH_RUN_DIR=<临时目录> ./berth daemon proxy --stdio` 收发一次握手（复用 S6e 的 proxy 测试思路，用一个小脚本）。

### 4.4 发布流程

- 新 `.github/workflows/release.yml`，只 `workflow_dispatch`，输入 `version`。三个 job：`macos`（macos-15）、`linux-remote`（ubuntu-24.04）、`publish`（等前两个，建草稿 Release、上传两个包和 `SHA256SUMS`）。
- 权限：`publish` 才有 `contents: write`，其余 `contents: read`。
- 签名步骤用 `if: env.HAS_CERT == 'true'`（由一个检查 secrets 是否非空的步骤设置）；证书导入到临时 keychain，job 结束删除。
- 需要的 Secrets（现在都不设）：`MACOS_CERT_P12`（base64）、`MACOS_CERT_PASSWORD`、`MACOS_SIGN_IDENTITY`、`MACOS_NOTARY_KEY`（base64 的 .p8）、`MACOS_NOTARY_KEY_ID`、`MACOS_NOTARY_ISSUER`。写进 docs，说明怎么从开发者账号拿。
- 已有同名 tag 或 Release 时失败，不覆盖。

### 4.5 macOS 基础无障碍

- `AccessibleSnapshot` 扩成 docs/07 第 6 节的形状：`rows`（可见行，行尾空白已裁）、`cursor`（行、列）、`selection`（选中的文字，没有为空）、`new_output`（自上次播报以来新增的行）。保留 `line`（光标行）给现有调用方，宿主可以只用它。
- 窗口（`berth-app`）在每次重画后填它：只算焦点 pane；只在内容变化时调宿主；`new_output` 只在主屏、跟着底部时收集（备用屏 vim、htop 整屏重画不播报），最多 20 行。
- macOS 画布：
  - `accessibilityValue` 返回可见行用换行拼起来；`accessibilityNumberOfCharacters`、`accessibilitySelectedTextRange` / `accessibilityInsertionPointLineNumber` 按光标位置算；`accessibilitySelectedText` 返回选中的文字；`accessibilityLineForIndex`、`accessibilityStringForRange`、`accessibilityRangeForLine` 按 `rows` 算（VoiceOver 逐行读靠这几个）。
  - 新输出：合并限流，最多每 500 毫秒一次，`NSAccessibilityPostNotificationWithUserInfo(.., AnnouncementRequested, {Announcement: 文字, Priority: Medium})`；值变化时发 `ValueChanged`。
- Windows、Linux 的宿主继续忽略新字段。

### 4.6 文档

- README 加「安装」一节：下载 dmg、未签名时第一次打开的放行办法（macOS 15 起右键「打开」不够，要到「系统设置 → 隐私与安全性」点「仍要打开」）、把 `berth` 放进 PATH、Linux 远端解压到 `~/.local/bin`。
- docs/12 P3、docs/07 第 6 节写明落地范围；`docs/spike-report.md` 加验收项（下载的 dmg 首次打开、VoiceOver 逐行读、签名流程第一次真签）。

## 5. 测试

- `bundle-macos.sh` / `package-macos.sh` 在 CI 的 release 流程里真跑；普通 ci 流程不跑（慢、出包）。本机可以跑脚本，不打开应用。
- Linux 远端包的自检见 4.3。
- 无障碍：`berth-app` 里「从画面算 `AccessibleSnapshot`」写成纯函数，单元测试覆盖可见行、选区、主屏新输出、备用屏不播报、限 20 行；macOS 画布的行、范围换算写成纯函数测试。VoiceOver 的实际效果进验收清单。
- 签名分支没有证书就测不到：脚本里用 `bash -n` 和 shellcheck（CI 里装）把住语法，第一次真签进验收清单。

## 6. 风险

- 第一次带证书跑签名公证多半要改几处（keychain、notarytool 报错）；之前一直是「跳过」分支。
- macOS 新版本对未签名应用越来越严；如果某天下载的未签名包完全打不开，只能签名。
- musl 静态版的 `berthd` 在远端拉 shell、hook 等都走普通路径，理论上和 glibc 版一样；DNS 之类不涉及。

## 7. 待负责人决定

1. **macOS 只出 Apple 芯片（arm64）版**（建议）。Intel 版要么出两个包、要么合成 universal；本机和 CI 都测不到 Intel 的实际运行，macOS 27 也不再支持 Intel。
2. **Linux 远端包只出 x86_64 musl 静态版**（建议）。aarch64（ARM 云主机）以后加一个 runner 即可；glibc 版会挑远端系统版本。
3. **发布流程只建草稿 Release，由你点发布**（建议）。另一种是直接发布，少一步，但公开仓库里发出去就收不回。
4. **图标先不做**（建议），用系统默认图标；你有图了再放进 `assets/`。另一种是我画一个简单的几何图标先用着。
