#!/bin/sh
# SGR：16 色、256 色、真彩、各种标志与它们的关闭码。
# 阶段之间等一次回车（录制脚本发的）：每个阶段结束时有一个检查点，中间的屏幕也被比到。
stty -echo 2>/dev/null
p() { read -r _; }
printf '\033[1mbold\033[22m \033[2mfaint\033[22m \033[3mitalic\033[23m \033[4munder\033[24m \033[5mblink\033[25m\n'
printf '\033[7minverse\033[27m \033[8mhidden\033[28m \033[9mstrike\033[29m \033[53moverline\033[55m\n'
printf '\033[4:3mcurly\033[4:0m \033[4:2mdouble\033[24m \033[58:5:196munder-color\033[59m\033[0m\n'
p
i=30; while [ "$i" -le 37 ]; do printf '\033[%dm%d\033[0m ' "$i" "$i"; i=$((i + 1)); done; printf '\n'
i=90; while [ "$i" -le 97 ]; do printf '\033[%dm%d\033[0m ' "$i" "$i"; i=$((i + 1)); done; printf '\n'
i=40; while [ "$i" -le 47 ]; do printf '\033[%dm  \033[0m' "$i"; i=$((i + 1)); done; printf '\n'
p
printf '\033[38;5;208morange256\033[0m \033[48;5;22m green-bg \033[0m\n'
printf '\033[38;2;10;200;120mrgb-semicolon\033[0m \033[38:2::200:50:50mrgb-colon\033[0m\n'
p
# 属性不随换行与擦除丢失：带着背景色擦除，再恢复默认。
printf '\033[1;4;31;44mcombined\033[K\n\033[0m plain\n'
