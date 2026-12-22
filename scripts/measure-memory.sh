#!/bin/sh
# 滚动内存的实测（docs/11 第 4、5 节，P3 验收）：一个隔离的 daemon 开 10 个 pane，每个灌 5 万行，
# 量 berthd 与持有进程的 RSS。三种内容各量一次，另量一次空 pane 作基线。窗口进程不在内（要开窗口）。
# 全部用临时目录，不碰这台机器上已有的 Berth。
#
# 用法：scripts/measure-memory.sh [BIN_DIR]   （BIN_DIR 默认 target/release，要有 berth、berthd、berth-pty）
set -eu

bin=$(cd "${1:-target/release}" && pwd)
panes=10
lines=50000

work=$(mktemp -d)
export BERTH_RUN_DIR="$work/run" BERTH_DATA_DIR="$work/data" BERTH_CONFIG="$work/config.toml"
cleanup() {
  "$bin/berth" daemon stop >/dev/null 2>&1 || true
  pkill -f "$work/data/holders" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT

# 各种内容：每行约 110 列，宽 120 的 pane 里不折行。
gen_plain="awk 'BEGIN{for(i=0;i<$lines;i++) printf \"%06d lorem ipsum dolor sit amet consectetur adipiscing elit sed do eiusmod tempor incididunt ut labore et dolore\\n\", i}'"
gen_color="awk 'BEGIN{for(i=0;i<$lines;i++) printf \"\\033[2m12:00:%02d\\033[0m \\033[32mINFO\\033[0m \\033[1mworker-%d\\033[0m request \\033[36m/api/v1/items/%d\\033[0m done in \\033[33m%dms\\033[0m status=200\\n\", i%60, i%8, i, i%500}'"
gen_cjk="awk 'BEGIN{for(i=0;i<$lines;i++) printf \"%06d 这是一行用来测量滚动历史内存占用的中文输出内容，每行大约五十个汉字左右，宽度一百列上下。\\n\", i}'"
gen_empty="true"

rss_kib() {
  # shellcheck disable=SC2086 # 一串 pid
  ps -o rss= -p "$(echo $1 | tr ' ' ',')" 2>/dev/null | awk '{s+=$1} END{print s+0}'
}

measure() {
  name=$1
  gen=$2
  "$bin/berth" daemon start >/dev/null
  ids=""
  i=0
  while [ $i -lt $panes ]; do
    id=$("$bin/berth" pane new --size 120x40 -- sh -c "$gen; echo MEM-DONE; exec sleep 3600")
    ids="$ids $id"
    i=$((i + 1))
  done
  for id in $ids; do
    n=0
    until "$bin/berth" pane capture "$id" | grep -q MEM-DONE; do
      n=$((n + 1))
      [ $n -lt 1200 ] || { echo "$name: pane $id 没跑完" >&2; exit 1; }
      sleep 0.1
    done
  done
  # MEM_SETTLE：多等一会儿再量（比如 35 秒，量上检查点生成之后的样子）。
  sleep "${MEM_SETTLE:-2}"
  daemon=$("$bin/berth" daemon status --json | sed -n 's/.*"pid":\([0-9]*\).*/\1/p')
  holders=$(pgrep -f "$work/data/holders" | tr '\n' ' ')
  d=$(rss_kib "$daemon")
  h=$(rss_kib "$holders")
  printf '%-6s berthd %6.1f MiB   berth-pty x%d %6.1f MiB\n' "$name" "$(echo "$d/1024" | bc -l)" \
    "$(echo "$holders" | wc -w | tr -d ' ')" "$(echo "$h/1024" | bc -l)"
  # macOS：另给 berthd 的 phys_footprint（含被压缩的页；闲置久了 RSS 会被压低，不准）。
  if command -v footprint >/dev/null 2>&1; then
    footprint -p "$daemon" 2>/dev/null | sed -n 's/.*Footprint: *\(.*\)/       berthd footprint \1/p' | head -1
  fi
  for id in $ids; do
    "$bin/berth" pane close "$id" >/dev/null
  done
  "$bin/berth" daemon stop >/dev/null
  sleep 1
}

echo "$panes 个 pane × $lines 行，宽 120（RSS）"
# MEM_ONLY=plain|color|cjk|empty：只量一种。
case "${MEM_ONLY:-}" in
  plain) measure plain "$gen_plain"; exit ;;
  color) measure color "$gen_color"; exit ;;
  cjk) measure cjk "$gen_cjk"; exit ;;
  empty) measure empty "$gen_empty"; exit ;;
esac
measure empty "$gen_empty"
measure plain "$gen_plain"
measure color "$gen_color"
measure cjk "$gen_cjk"
