#!/bin/sh
# 重新录制语料：对每个 scripts/<app>/<name>.script 录一段 corpus/<app>/<name>.berthrec。
# 用法：record.sh [APP]（不给就全部重录）。需要先 `cargo build -p berth-rec`。
# 录完用 `BERTH_UPDATE_CORPUS=1 cargo test -p berth-rec --test corpus` 重写期望快照，
# 并按 corpus/README.md 做一遍隐私检查。
set -eu
here=$(cd "$(dirname "$0")" && pwd)
corpus=$(dirname "$here")
bin=${BERTH_REC:-$corpus/../target/debug/berth-rec}
work=/tmp/berth-corpus
only=${1:-}
failed=0

for script in "$here"/*/*.script; do
    app=$(basename "$(dirname "$script")")
    name=$(basename "$script" .script)
    [ -n "$only" ] && [ "$only" != "$app" ] && continue
    cmd=$(sed -n 's/^#! cmd: //p' "$script")
    size=$(sed -n 's/^#! size: //p' "$script")
    # 每一段都从同样的输入开始（编辑器会改文件、留下状态）。
    sh "$here/fixtures.sh" "$work"
    mkdir -p "$corpus/$app"
    # shellcheck disable=SC2086
    "$bin" script --app "$app" --out "$corpus/$app/$name.berthrec" --script "$script" \
        --size "$size" --cwd "$work" \
        --env GIT_CONFIG_GLOBAL=/dev/null --env GIT_CONFIG_NOSYSTEM=1 \
        --env LESSHISTFILE=- --env GIT_PAGER=less --env LESS=R \
        -- $cmd >/dev/null || { echo "FAILED: ${app}/${name}（录制没有换上去，原来的文件还在）" >&2; failed=1; continue; }
    echo "recorded $app/$name"
done
[ -f "$work/.berth-corpus-fixtures" ] && rm -rf "$work"
exit "$failed"
