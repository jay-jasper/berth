#!/bin/sh
# 字素簇：同样的几串字，先按默认规则（每个码点各算各的），再开模式 2027（一个簇占一个位置）。
# ZWJ = \342\200\215，VS16 = \357\270\217，VS15 = \357\270\216，组合尖音符 = \314\201。
# 每一行写完之后回到行首、右移两格、盖一个 #：簇占了几格，# 就盖在不同的东西上——
# 两种规则下的列位置差别因此体现在文字上（快照与对照都是按行的文字比的）。
stty -echo 2>/dev/null
p() { read -r _; }
mark() { printf '\r\033[2C#\n'; }
lines() {
    printf '👨\342\200\215👩\342\200\215👧|family'; mark
    printf '🇨🇳🇺🇸|flags'; mark
    printf '☀\357\270\217|sun vs16'; mark
    printf '⌚\357\270\216|watch vs15'; mark
    printf '👋🏽|skin tone'; mark
    printf '1\357\270\217\342\203\243|keycap'; mark
    printf 'e\314\201|combining'; mark
}
lines
p
printf '\033[?2027h'
lines
p
# 行尾：VS16 让最后一列的字变宽、放不下，整个搬到下一行。
printf '\033[20;80H☀\357\270\217x\n'
# 隔了一次光标移动：ZWJ 后面的不再并进去。
printf '\033[22;1H👨\342\200\215\033[2C👩|split\n'
p
printf '\033[?2027l'
printf '\033[23;1H👨\342\200\215👩|off again\n'
