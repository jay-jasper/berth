# gen-unicode

从锁定版本的 UCD 生成 term-core 的 Unicode 表（`crates/term-core/src/unicode/tables.rs`）。
版本与理由见 [ADR-0017](../../docs/decisions/ADR-0017-unicode-version.md)。

```sh
sh tools/gen-unicode/fetch.sh target/ucd          # 取 UCD（核对 SHA-256；已有且对的不重下）
cargo run -p gen-unicode -- target/ucd            # 重新生成表
cargo run -p gen-unicode -- --check target/ucd    # 只核对：入库的表 = 生成器的输出（CI 的 conformance 任务跑这一步）
```

- 生成器没有依赖，不联网；联网的只有 `fetch.sh`。普通的 `cargo test` 两样都不需要。
- 表不要手改。规则（哪些码点零宽、哪些占两格）写在 `src/main.rs` 的 `zero_width` / `wide` 里，改规则 = 改那里再重新生成。
- 换 Unicode 版本：改 `fetch.sh` 的 `VERSION` 与七个校验和、`src/main.rs` 的 `VERSION`，重新生成，
  把 `GraphemeBreakTest.txt` 拷到 `crates/term-core/tests/data/`，更新 ADR-0017，跑 `cargo test -p term-core`。
