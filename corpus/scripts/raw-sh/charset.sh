#!/bin/sh
# DEC 特殊图形字符集（ncurses 的画线字符）。
# 阶段之间等一次回车（录制脚本发的）：每个阶段结束时有一个检查点，中间的屏幕也被比到。
stty -echo 2>/dev/null
p() { read -r _; }
printf '\033(0lqqqqqqqqk\033(B\n'
printf '\033(0x\033(B  box   \033(0x\033(B\n'
printf '\033(0mqqqqqqqqj\033(B\n'
p
printf '\033)0\016tqqu\017 so-si\n'
p
printf 'plain again\n'
