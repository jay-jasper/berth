#!/bin/sh
# 滚动区域：区域内滚动、反向换行、SU / SD。
printf '\033[2J\033[H'
i=1; while [ "$i" -le 12 ]; do printf 'line %d\n' "$i"; i=$((i + 1)); done
printf '\033[3;8r\033[8;1H'
i=1; while [ "$i" -le 4 ]; do printf 'scrolled %d\n' "$i"; i=$((i + 1)); done
printf '\033[3;1H\033M\033M'
printf '\033[2S\033[1T'
printf '\033[r\033[14;1Hafter region'
