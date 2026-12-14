#!/bin/sh
# 模式开关与查询：应答由终端写回（录在输入方向里），被下一次等回车一起读走。
# 阶段之间等一次回车（录制脚本发的）：每个阶段结束时有一个检查点，中间的屏幕也被比到。
stty -echo 2>/dev/null
p() { read -r _; }
printf '\033[c'
p
printf '\033[>c'
p
printf '\033[5;7H\033[6n'
p
printf '\033[?2004h\033[?1000h\033[?1006h\033[?1004h\033[?1h\033[?25l'
printf 'modes on\n'
p
printf '\033[?2004l\033[?1000l\033[?1006l\033[?1004l\033[?1l\033[?25h'
printf '\033[?2026h\033[?2026l'
printf 'modes off\n'
p
printf '\033[>1u\033[?u'
p
printf '\033[<u'
printf 'done\n'
