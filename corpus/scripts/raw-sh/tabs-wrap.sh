#!/bin/sh
# 制表位、自动换行的开关、行尾「待换行」。
# 阶段之间等一次回车（录制脚本发的）：每个阶段结束时有一个检查点，中间的屏幕也被比到。
stty -echo 2>/dev/null
p() { read -r _; }
printf 'a\tb\tc\td\n'
p
printf '\033[3g\033[1;5H\033H\033[1;15H\033H\033[2;1Hx\ty\tz\n'
p
printf '\033[4;1H'
i=1; while [ "$i" -le 9 ]; do printf '0123456789'; i=$((i + 1)); done
p
printf '\n\033[?7l'
i=1; while [ "$i" -le 9 ]; do printf 'ABCDEFGHIJ'; i=$((i + 1)); done
printf '\033[?7h\n'
p
printf '\033[10;80HX\033[10;80HY\rZ\n'
p
printf '\033[12;1H\033[3Ctab-fwd\033[2Zback'
