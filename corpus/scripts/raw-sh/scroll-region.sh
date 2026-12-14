#!/bin/sh
# 滚动区域：区域内滚动、反向换行、SU / SD。
# 阶段之间等一次回车（录制脚本发的）：每个阶段结束时有一个检查点，中间的屏幕也被比到。
stty -echo 2>/dev/null
p() { read -r _; }
printf '\033[2J\033[H'
i=1; while [ "$i" -le 12 ]; do printf 'line %d\n' "$i"; i=$((i + 1)); done
p
printf '\033[3;8r\033[8;1H'
i=1; while [ "$i" -le 4 ]; do printf 'scrolled %d\n' "$i"; i=$((i + 1)); done
p
printf '\033[3;1H\033M\033M'
p
printf '\033[2S'
p
printf '\033[1T'
p
printf '\033[r\033[14;1Hafter region'
