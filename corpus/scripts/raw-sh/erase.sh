#!/bin/sh
# 擦除：行内、屏内、删字符、擦字符。
# 阶段之间等一次回车（录制脚本发的）：每个阶段结束时有一个检查点，中间的屏幕也被比到。
stty -echo 2>/dev/null
p() { read -r _; }
i=1; while [ "$i" -le 10 ]; do printf '0123456789abcdefghijklmnopqrstuvwxyz %d\n' "$i"; i=$((i + 1)); done
p
printf '\033[2;10H\033[K'
printf '\033[3;10H\033[1K'
printf '\033[4;10H\033[2K'
p
printf '\033[5;10H\033[5X'
printf '\033[6;10H\033[5P'
printf '\033[7;10H\033[5@'
p
printf '\033[9;20H\033[J'
p
printf '\033[1;5H\033[1J'
printf '\033[12;1Hdone'
p
printf '\033[2J\033[3;3Hcleared'
