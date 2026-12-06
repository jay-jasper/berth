# ADR-0010 协议载荷用 prost（protobuf），不用 postcard

- 状态：已采纳
- 日期：2026-12-06（迪拜时间）
- 决策人：项目负责人（设计评审，见 [reviews/2026-12-06](../reviews/2026-12-06-design-review.md)）

## 背景

初稿选了 postcard，并规定「变体只追加、新增字段放末尾并带 `#[serde(default)]`」。postcard 不是自描述格式，字段按位置排列：新版解码旧消息时缺失的末尾字段无法用 `serde(default)` 补上；旧版收到新增的枚举变体会整帧解码失败。而远端 daemon 与本机客户端版本可以不同（[08](../08-protocol-transport.md)），这条规则做不到。

## 决定

- `term-proto` 的所有消息直接在 Rust 类型上 `#[derive(prost::Message)]` / `#[derive(prost::Oneof)]`，用 `#[prost(tag = "N")]` 标字段；**不写 `.proto`、不做代码生成**，三平台 CI 不需要 `protoc`。
- 演进规则：标签号只增不减、永不复用；删除字段时把标签号记为 reserved。
- 未知内容的处理：`Command` 的 oneof 解成 `None` 时回 `Rejected { reason: Unsupported }`；未知 `StateOp` 跳过并记日志；未知 `DeltaOp` 时客户端请求一次 `ScreenSnapshot`。
- 帧头、`proto_version` 主版本与 `caps` 协商保留；主版本只在确实不兼容时升。

## 理由

- 字段标签让「旧读新、新读旧」都有定义好的行为；
- 编码紧凑，`ScreenDelta` 每帧约 10 KB 的量级没有压力；
- 客户端、daemon、将来的 iOS 伴侣端都是 Rust，不需要跨语言的 `.proto`。

## 后果（含代价）

- 带数据的枚举要写成 oneof，API 不如原生 enum 顺手；需要一层领域类型 ↔ 线上类型的转换。
- 兼容性靠两道测试守住：schema 快照测试（导出全部消息的标签表与仓库基准比对，只允许新增）和黄金字节样本测试（旧版本编码的样本新版必须能解），见 [11](../11-testing-perf.md)。

## 考虑过的备选

- CBOR / MessagePack（serde）：字段可选，但未知的带数据枚举变体仍会报错，枚举演进还得自己包一层。
- postcard + 自定义 TLV 扩展区：等于重新发明 protobuf。

相关：[08](../08-protocol-transport.md)
