# C1 自动更新：实现计划

**Spec:** docs/superpowers/specs/2026-12-23-c1-auto-update-design.md（已批准）

**目标：** 应用里下载、验证、换上新版本，pane 不丢；签名私钥只在负责人本机。

**做法：** 清单 `latest.json` + Ed25519 签名 `latest.json.sig`（GitHub Releases 的 latest/download 下）；客户端用内置公钥验签，
用系统 `curl` 下载（只走 https、断点续传），校验大小与 SHA-256，按平台换上。公钥放在 `release/update-key.pub`（base64），
**没放公钥时自动更新整个关着**（只保留现在的「有新版本」提示），不会拿测试密钥上线。

## 全局约束

- 私钥从不进仓库、不进 CI；`tools/berth-sign` 在本机生成、签名，私钥文件 0600。
- 下载只认 `https://` 地址；清单里的地址是列表，按顺序试（以后加镜像）。
- 不静默安装：用户点「重启并更新」才换；Windows 用 `msiexec /passive`。
- 新依赖只加 `ed25519-dalek`（验签不手写）；SHA-256 用已有的 `sha2`。
- 不跑 release 流程（负责人说发版才跑）。

## 任务

1. **清单与验签**（berth-client `update/manifest.rs`）：`Manifest { version, notes, assets: [Asset { platform, arch, kind, urls, sha256, size }] }`，
   `verify(json, sig, key) -> Result<Manifest>`，`asset_for(platform, arch)`，`public_key() -> Option<[u8; 32]>`。
   测试：好签名、坏签名、换了公钥、改过的清单、没有公钥。
2. **签名工具**（`tools/berth-sign`）：`keygen <私钥文件>`（打印公钥）、`sign <私钥文件> <latest.json>`（写 `.sig`）、
   `manifest <版本> <目录>`（按发布的文件生成 latest.json）。测试：生成、签、验一圈。
3. **查**：`update::check_signed()` 取清单与签名、验签、比版本；有公钥时 `daily` 用它，没有照旧。
4. **下**：`update::download(asset, dir, progress)`：`curl -C -` 到 `.part`，大小、SHA-256 对得上才改名；对不上删掉。测试：校验失败删文件。
5. **换**：`update::install(path)`：macOS 解开 `.app.tar.gz`、（有证书时）`codesign --verify`，退出后由一个等旧进程退出的
   小脚本把旧的挪到 `updates/previous`、新的放上、重新打开；Windows `msiexec /i … /passive`；Linux AppImage 换文件，
   deb / rpm 提示包管理器命令。
6. **界面与命令行**：侧栏的更新提示加「下载更新」→ 进度 →「重启并更新」；`berth update --install`。
7. **回退**：换上后记 `updates/pending.json`；新版本 30 秒内崩溃两次（启动时看到两次没报平安的记录）就换回
   `updates/previous`，并告诉用户。活过 30 秒报平安、删记录。Windows 不回退（MSI 降级要另外设置），说明里写。
8. **发版流程**：release.yml 产出 macOS 的 `berth-<版本>-macos-aarch64.app.tar.gz` 挂在草稿上；清单**在本机**对着核对过的文件生成、
   签名后连同 `.sig` 传上去再发布（docs/12 第 5 节；审查：不签 CI 给的清单）。

## Review Focus

- 签名对、清单里的地址被换成 http / 别的主机：只认 https，校验 SHA-256（签名覆盖哈希，地址换了也下不到假文件）。
- 下载到一半断了、磁盘满：`.part` 留着下次续，校验不过删掉，不动正在用的应用。
- 换的时候应用还开着别的窗口 / daemon 在跑：daemon 由新版本接手（C3 测过），pane 不丢。
- 公钥没配：自动更新不出现，不报错。
- 回退：新版本根本起不来时，旧的回来，数据目录不被新版本弄坏（数据库版本只升不降，C3）。
