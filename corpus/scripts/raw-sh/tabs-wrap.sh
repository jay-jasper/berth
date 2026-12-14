#!/bin/sh
# 制表位、自动换行的开关、行尾「待换行」。
printf 'a\tb\tc\td\n'
printf '\033[3g\033[1;5H\033H\033[1;15H\033H\033[2;1Hx\ty\tz\n'
printf '\033[4;1H'
i=1; while [ "$i" -le 9 ]; do printf '0123456789'; i=$((i + 1)); done
printf '\n\033[?7l'
i=1; while [ "$i" -le 9 ]; do printf 'ABCDEFGHIJ'; i=$((i + 1)); done
printf '\033[?7h\n'
printf '\033[10;80HX\033[10;80HY\rZ\n'
printf '\033[12;1H\033[3Ctab-fwd\033[2Zback'
