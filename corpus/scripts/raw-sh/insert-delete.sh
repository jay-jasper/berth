#!/bin/sh
# 插入 / 删除行，插入模式。
# 阶段之间等一次回车（录制脚本发的）：每个阶段结束时有一个检查点，中间的屏幕也被比到。
stty -echo 2>/dev/null
p() { read -r _; }
printf '\033[2J\033[H'
i=1; while [ "$i" -le 8 ]; do printf 'row %d\n' "$i"; i=$((i + 1)); done
p
printf '\033[3;1H\033[2L'
p
printf '\033[6;1H\033[1M'
p
printf '\033[1;1H\033[4hINS\033[4l'
p
printf '\033[10;1Hend'
