#!/bin/sh
# 升级测试（C3）：旧版本的 daemon 开着几个 pane，停掉、换新版本的 daemon：pane 还活着、能抓屏幕、有工作区与标签。
# 再换回旧的（降级）：要么照常、要么干净地拒绝（「数据库是更新版本建的」），不能把 pane 弄丢。
# 全部用临时目录，不碰这台机器上已有的 Berth。
#
# 用法：scripts/upgrade-test.sh OLD_BIN_DIR NEW_BIN_DIR   （各要有 berth、berthd、berth-pty）
set -eu

old=$(cd "$1" && pwd)
new=$(cd "$2" && pwd)
work=$(mktemp -d)
export BERTH_RUN_DIR="$work/run" BERTH_DATA_DIR="$work/data" BERTH_CONFIG="$work/config.toml"
cleanup() {
  "$new/berth" daemon stop >/dev/null 2>&1 || true
  "$old/berth" daemon stop >/dev/null 2>&1 || true
  pkill -f "$work/data/holders" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT

use() {
  export BERTHD_EXE="$1/berthd" BERTH_PTY_EXE="$1/berth-pty"
  bin=$1
}

alive_count() {
  "$bin/berth" ls --json | tr ',' '\n' | grep -c '"alive":true' || true
}

echo "== old daemon: open panes"
use "$old"
"$bin/berth" daemon start >/dev/null
# shellcheck disable=SC2016 # 单引号是故意的：给 pane 里的 sh 展开
a=$("$bin/berth" pane new --size 100x30 -- sh -c 'i=0; while :; do echo "old-$i"; i=$((i+1)); sleep 0.2; done')
b=$("$bin/berth" pane new --size 100x30 -- sh -c 'echo keep-me; exec sleep 3600')
sleep 2
before=$(alive_count)
echo "alive before: $before ($a $b)"
"$bin/berth" daemon stop >/dev/null

echo "== new daemon: panes must still be there"
use "$new"
"$bin/berth" daemon start >/dev/null
sleep 2
after=$(alive_count)
echo "alive after: $after"
[ "$after" -ge "$before" ] || { echo "FAIL: upgrade lost panes ($before -> $after)"; exit 1; }
"$bin/berth" pane capture "$b" | grep -q keep-me || { echo "FAIL: screen of $b not kept"; exit 1; }
"$bin/berth" workspace ls --json | grep -q '"id"' || { echo "FAIL: no workspace after upgrade"; exit 1; }
"$bin/berth" daemon stop >/dev/null

echo "== back to the old daemon (downgrade)"
use "$old"
if "$bin/berth" daemon start >"$work/down.log" 2>&1 && [ "$(alive_count)" -ge "$before" ]; then
  echo "downgrade: ok"
elif grep -qi "newer" "$work/down.log" "$work/data/logs/berthd.log" 2>/dev/null; then
  echo "downgrade: refused cleanly (database is newer)"
else
  echo "FAIL: downgrade neither worked nor refused cleanly"
  cat "$work/down.log"
  exit 1
fi
# 降级被拒也不能把 pane 弄丢：再换回新的看一眼。
"$bin/berth" daemon stop >/dev/null 2>&1 || true
use "$new"
"$bin/berth" daemon start >/dev/null
[ "$(alive_count)" -ge "$before" ] || { echo "FAIL: panes lost after the downgrade attempt"; exit 1; }
echo "upgrade-test: ok"
