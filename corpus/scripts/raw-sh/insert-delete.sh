#!/bin/sh
# 插入 / 删除行，插入模式。
printf '\033[2J\033[H'
i=1; while [ "$i" -le 8 ]; do printf 'row %d\n' "$i"; i=$((i + 1)); done
printf '\033[3;1H\033[2L'
printf '\033[6;1H\033[1M'
printf '\033[1;1H\033[4hINS\033[4l'
printf '\033[10;1Hend'
