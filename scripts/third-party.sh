#!/bin/sh
# 生成第三方许可声明（HTML），随安装包分发。要装 cargo-about（`cargo install --locked cargo-about --features cli`）。
# 用法：scripts/third-party.sh OUT.html
set -eu
out=${1:?用法：scripts/third-party.sh OUT.html}
here=$(cd "$(dirname "$0")/.." && pwd)
cd "$here"
if ! command -v cargo-about >/dev/null 2>&1; then
    echo "third-party.sh: 没有 cargo-about（cargo install --locked cargo-about --features cli）" >&2
    exit 2
fi
cargo about generate --fail packaging/about/about.hbs -o "$out"
