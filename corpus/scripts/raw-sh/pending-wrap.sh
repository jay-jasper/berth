#!/bin/sh
# 「待换行」：写满最后一列之后光标停在最后一列，下一个字才折行。擦除与字符编辑取消这个状态
#（xterm），制表符不取消。shell 的行编辑在整行正好写满时会碰到。
# 阶段之间等一次回车（录制脚本发的）：每个阶段结束时有一个检查点，中间的屏幕也被比到。
stty -echo 2>/dev/null
p() { read -r _; }
full() { i=1; while [ "$i" -le 8 ]; do printf '0123456789'; i=$((i + 1)); done; }
printf '\033[2J\033[1;1H'; full; printf '\033[KA'
p
printf '\033[3;1H'; full; printf '\033[1KB'
p
printf '\033[5;1H'; full; printf '\033[XC'
printf '\033[7;1H'; full; printf '\033[PD'
printf '\033[9;1H'; full; printf '\033[@E'
p
printf '\033[11;1H'; full; printf '\tF'
p
printf '\033[14;1H'; full; printf '\033[JG'
p
printf '\033[16;1H'; full; printf '\033[1mH'
