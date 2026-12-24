# F6 局域网网页远程控制：实现计划

**Spec:** docs/superpowers/specs/2026-12-24-ade-next-design.md（F6，方案 a：局域网 / 私网里的网页，已批准）

## 安全底线（每一步都要满足）

- **默认关**；打开要在配置里写明监听地址（`[remote_control] listen = "192.168.1.5:7420"`），不默认监听所有网卡。
- 只走 **https**：第一次启动生成自签证书（数据目录 `webctl/`，私钥只给自己读写），窗口与 `berth remote-control status` 显示证书指纹，手机第一次打开时核对。
- **配对**：`berth remote-control pair`（或设置页的按钮）给一个 6 位数字、5 分钟内有效、只能用一次；手机在网页上输入后拿到设备令牌
  （32 字节随机数；daemon 只存它的 SHA-256），放在 `HttpOnly; Secure; SameSite=Strict` 的 cookie 里。配对码输错 5 次作废。
- 每个改东西的请求要带 `X-Berth: 1` 头（跨站表单发不出这个头）、请求体最多 64 KiB、只收 JSON。
- 能做的只有人在电脑前也能做、并且不放宽权限的事：看 pane 状态与最近的输出、回答 Feed 请求、给 agent 补一句话。不能新建 pane、跑命令、改档位、改配置。
- 设备随时吊销（`berth remote-control devices | revoke <id>`）；每次远程操作记日志，桌面上弹一条通知。

## 任务

1. **依赖与证书**：rustls（ring）、tokio-rustls、rcgen、hyper + hyper-util；`webctl::cert(data_dir)` 生成 / 读取证书，返回指纹。测试：生成一次、再读出同一个指纹、私钥 0600。
2. **配对与令牌**（`webctl/devices.json`）：`pair_code()`、`redeem(code, name) -> token`、`check(token)`、`revoke(id)`；测试：过期、用过、输错 5 次、吊销后不认、只存哈希。
3. **服务器**：daemon 读到 `[remote_control] listen` 才起；路由 `GET /`（一页静态 HTML+JS）、`POST /pair`、`GET /api/state`、`GET /api/pane/<id>/tail`、
   `POST /api/feed/<id>`、`POST /api/pane/<id>/say`；查令牌、查 `X-Berth`、限大小。经 `ToDaemon::Continue` 在 daemon 线程里做事。测试：用系统 curl（`-k`）打本机：没令牌 401、配对后能看、能答 Feed、跨站头缺失被拒、吊销后 401。
4. **命令行**：`berth remote-control status | pair | devices | revoke`（status 显示地址与指纹）。
5. **窗口**：设置的「远程控制」页：开关说明、地址、指纹、「配对新设备」显示配对码、设备列表与吊销。

Ruling：不做二维码 —— 手机上输入地址与 6 位码 —— 少一个依赖；以后可加。
Ruling：不做穿透与中转（spec 定的）。
