#!/bin/sh
# 光标定位：画一个框，在里面写字，相对移动，保存 / 恢复光标。
# 阶段之间等一次回车（录制脚本发的）：每个阶段结束时有一个检查点，中间的屏幕也被比到。
stty -echo 2>/dev/null
p() { read -r _; }
printf '\033[2J\033[H'
printf '\033[3;10H+--------+'
printf '\033[4;10H|        |'
printf '\033[5;10H+--------+'
printf '\033[4;12Hinside'
p
printf '\033[10;1Hrow ten\033[5Cskip five\033[2Aup two\033[3Bdown three\033[4Dback'
p
printf '\033[s\033[1;1Htop-left\033[u<restored'
p
printf '\0337\033[20;40Hfar\0338<dec-restored'
p
printf '\033[15;1H\033[10Gcol ten\033[12drow twelve'
printf '\033[24;1Hlast line'
p
# 越界的参数夹在屏幕里。
printf '\033[999;999Hx\033[1;1H\033[99A\033[99Dy'
