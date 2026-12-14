#!/bin/sh
# 光标定位：画一个框，在里面写字，保存 / 恢复光标。
printf '\033[2J\033[H'
printf '\033[3;10H+--------+'
printf '\033[4;10H|        |'
printf '\033[5;10H+--------+'
printf '\033[4;12Hinside'
printf '\033[10;1Hrow ten\033[5Cskip five\033[2Aup two\033[3Bdown three\033[4Dback'
printf '\033[s\033[1;1Htop-left\033[u<restored'
printf '\0337\033[20;40Hfar\0338<dec-restored'
printf '\033[15;1H\033[10Gcol ten\033[12drow twelve'
printf '\033[24;1Hlast line'
