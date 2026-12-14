#!/bin/sh
# 擦除：行内、屏内、删字符、擦字符。
i=1; while [ "$i" -le 10 ]; do printf '0123456789abcdefghijklmnopqrstuvwxyz %d\n' "$i"; i=$((i + 1)); done
printf '\033[2;10H\033[K'
printf '\033[3;10H\033[1K'
printf '\033[4;10H\033[2K'
printf '\033[5;10H\033[5X'
printf '\033[6;10H\033[5P'
printf '\033[7;10H\033[5@'
printf '\033[9;20H\033[J'
printf '\033[1;5H\033[1J'
printf '\033[12;1Hdone'
