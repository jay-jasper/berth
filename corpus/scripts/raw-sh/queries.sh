#!/bin/sh
# 模式开关与查询：应答由终端写回（录在输入方向里）。
stty -echo 2>/dev/null
printf '\033[c'
sleep 0.2
printf '\033[>c'
sleep 0.2
printf '\033[6n'
sleep 0.2
printf '\033[?2004h\033[?1000h\033[?1006h\033[?1004h\033[?25l'
printf 'modes on\n'
printf '\033[?2004l\033[?1000l\033[?1006l\033[?1004l\033[?25h'
printf '\033[?2026h\033[?2026l'
printf '\033[>1u\033[?u'
sleep 0.2
printf '\033[<u'
printf 'done\n'
stty echo 2>/dev/null
