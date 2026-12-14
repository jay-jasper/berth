#!/bin/sh
# 对着 term-core 跑 esctest2（S4a 规格 6.1）。
#
#   run.sh                 跑全部用例，与 baseline.txt 比：基线里的用例有没通过的就失败
#   run.sh --update        同上，并把新通过的用例写进基线（基线只增不减）
#   run.sh --include RE    只跑名字匹配的用例，只报告结果，不和基线比
#   ESCTEST_LOG=日志 [ESCTEST_BASELINE=基线] run.sh   只评判一份已有的日志
#
# esctest2 不入库：按固定的提交拉到 target/esctest2。「终端」是 `berth-rec serve`——
# 程序的输出喂给 term-core，term-core 的应答写回去，工具自己不替它回答任何查询。
set -eu

PIN=82893b9fcf97cedc5c856d70dc2fbfde8a3bc6bb
# 以哪个版本的 xterm 为准。它决定几处期望：矩形校验和的算法（334 起空格与没写过的格都算空格、不取负）、
# 反向折行用哪个模式（383 起）、边距相关的光标规则（413 起）。不写的话 esctest2 按很老的 xterm 判。
# 改这个数等于换了一套题：基线要重新看一遍，不能只是 --update。
XTERM_VERSION=413
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
src=$root/target/esctest2
work=$root/target/esctest
baseline=$here/baseline.txt

update=0
include=
while [ $# -gt 0 ]; do
    case $1 in
        --update) update=1 ;;
        --include)
            [ $# -ge 2 ] || { echo "run.sh: --include 后面要跟一个正则" >&2; exit 2; }
            shift; include=$1 ;;
        *) echo "usage: run.sh [--update] [--include REGEX]" >&2; exit 2 ;;
    esac
    shift
done

log=$work/log.txt
if [ -n "${ESCTEST_LOG:-}" ]; then
    # 只评判一份已有的日志（不拉取、不运行）；ESCTEST_BASELINE 换一份基线。测这个脚本自己时用。
    mkdir -p "$work"
    log=$ESCTEST_LOG
    baseline=${ESCTEST_BASELINE:-$baseline}
else
    # target/ 下的这份检出可能是残缺的（CI 的缓存恢复 target/ 时会清掉它不认识的文件）：
    # 不是「固定的那个提交、工作区完整干净」就整个删掉重新拉。
    intact() {
        [ -f "$src/esctest/esctest.py" ] &&
            [ "$(git -C "$src" rev-parse HEAD 2>/dev/null)" = "$PIN" ] &&
            git -C "$src" diff --quiet HEAD -- 2>/dev/null
    }
    if ! intact; then
        rm -rf "$src"
        git clone -q https://github.com/ThomasDickey/esctest2 "$src"
        git -C "$src" checkout -q "$PIN"
    fi

    bin=${BERTH_REC:-$root/target/debug/berth-rec}
    if [ -z "${BERTH_REC:-}" ]; then
        (cd "$root" && cargo build -q -p berth-rec)
    fi

    rm -rf "$work"
    mkdir -p "$work"
    # 等应答的超时：term-core 的应答是立刻写回的，等不到就是不会答。慢的机器（CI）用 ESCTEST_TIMEOUT 放宽。
    set -- --expected-terminal=xterm --xterm-version="$XTERM_VERSION" --logfile "$work/log.txt" \
        --timeout "${ESCTEST_TIMEOUT:-0.2}" --no-print-logs
    [ -n "$include" ] && set -- "$@" --include "$include"
    # 整轮的时限（秒）：超过了 serve 结束程序，日志里没有总结行，下面按「没有跑完」处理。
    "$bin" serve --size 80x25 --limit "${ESCTEST_LIMIT:-1500}" --cwd "$work" -- \
        python3 "$src/esctest/esctest.py" "$@" >/dev/null || true

    if [ ! -s "$work/log.txt" ]; then
        echo "esctest2 没有产生日志（python3 在不在？）" >&2
        exit 2
    fi
fi

# 日志里每个用例一段：`Run test: 名字`，之后是 `Passed.` / `Fails as expected` / `Skipped because` / 失败的回溯。
rm -f "$work/passed.unsorted"
awk '
    /^Run test: /            { name = substr($0, 11); total++ }
    /^Passed\./              { print name > passed; npass++ }
    /^Fails as expected/     { known++ }
    /^Skipped because/       { skipped++ }
    END {
        failed = total - npass - known - skipped
        rate = total ? npass * 100 / total : 0
        printf "esctest2：%d 个用例，通过 %d（%.1f%%），失败 %d，xterm 自己也不过的 %d，跳过 %d\n", \
            total, npass, rate, failed, known, skipped
    }
' passed="$work/passed.unsorted" "$log"
touch "$work/passed.unsorted"
LC_ALL=C sort -u "$work/passed.unsorted" > "$work/passed.txt"

# esctest2 跑完会写一行总结；没有它就是中途断了（崩溃、超过时限），那样的结果不能拿来和基线比。
if ! grep -q '^\*\*\* [0-9]* tests\{0,1\} passed' "$log"; then
    echo "esctest2 没有跑完（日志里没有总结行）：$log" >&2
    exit 2
fi

if [ -n "$include" ]; then
    echo "（--include：没有和基线比）"
    exit 0
fi

touch "$baseline"
grep -v '^#' "$baseline" | grep -v '^$' | LC_ALL=C sort -u > "$work/baseline.txt" || true
regressed=$(LC_ALL=C comm -23 "$work/baseline.txt" "$work/passed.txt")
gained=$(LC_ALL=C comm -13 "$work/baseline.txt" "$work/passed.txt")

if [ -n "$gained" ]; then
    count=$(printf '%s\n' "$gained" | wc -l | tr -d ' ')
    # 先写基线、再打印：输出被管道截断（`| head`）时脚本会被 SIGPIPE 杀掉，不能让更新跟着丢。
    if [ "$update" = 1 ]; then
        {
            sed -n '/^#/p' "$baseline"
            LC_ALL=C sort -u "$work/baseline.txt" "$work/passed.txt"
        } > "$work/baseline.new"
        mv "$work/baseline.new" "$baseline"
        echo "新通过的用例（$count 个），已写进 baseline.txt："
    else
        echo "新通过的用例（$count 个；run.sh --update 把它们写进基线）："
    fi
    printf '%s\n' "$gained" | sed 's/^/  /' | head -40
fi
if [ -n "$regressed" ]; then
    echo "退步了：这些用例在基线里是通过的，现在没过："
    printf '%s\n' "$regressed" | sed 's/^/  /'
    exit 1
fi
