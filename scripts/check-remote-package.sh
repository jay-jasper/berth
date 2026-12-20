#!/bin/sh
# 发布用（S6f）：检查 Linux 远端包能用。解开、看版本、经 proxy 拉起 daemon、开一个 pane 跑命令、
# 停掉 daemon。全部用临时目录，不碰这台机器上已有的 Berth。
#
# 用法：scripts/check-remote-package.sh <berth-版本-架构-linux.tar.gz> <版本>   （在同架构的 Linux 上跑）
set -eu

if [ $# -ne 2 ]; then
  echo "用法：$0 <tar.gz> <版本>" >&2
  exit 2
fi
tarball=$1
version=$2

work=$(mktemp -d)
export BERTH_RUN_DIR="$work/run" BERTH_DATA_DIR="$work/data" BERTH_CONFIG="$work/config.toml"
cleanup() {
  "$bin/berth" daemon stop >/dev/null 2>&1 || true
  rm -rf "$work"
}
bin="$work/$(basename "$tarball" .tar.gz)"
trap cleanup EXIT
tar -xzf "$tarball" -C "$work"

for exe in berth berthd berth-pty; do
  [ -x "$bin/$exe" ] || { echo "缺 $exe" >&2; exit 1; }
  # 静态链接：不依赖远端的 glibc 版本。
  if file "$bin/$exe" | grep -q 'dynamically linked'; then
    echo "$exe 不是静态链接" >&2
    exit 1
  fi
done

got=$("$bin/berth" --version)
[ "$got" = "berth $version" ] || { echo "版本不对：$got" >&2; exit 1; }

# 远端的用法：stdin 立即结束，proxy 仍要先把 daemon 拉起来、正常退出。
"$bin/berth" daemon proxy --stdio </dev/null
"$bin/berth" daemon status

pane=$("$bin/berth" pane new --size 80x24 -- sh -c 'echo remote-ok; sleep 30')
i=0
until "$bin/berth" pane capture "$pane" | grep -q remote-ok; do
  i=$((i + 1))
  [ $i -lt 50 ] || { echo "pane 里没看到输出" >&2; exit 1; }
  sleep 0.1
done
"$bin/berth" pane close "$pane"
echo "check-remote-package.sh: ok"
