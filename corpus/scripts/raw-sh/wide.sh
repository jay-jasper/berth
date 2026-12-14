#!/bin/sh
# 宽字符、emoji、组合字符、行尾的宽字符折行。
# 阶段之间等一次回车（录制脚本发的）：每个阶段结束时有一个检查点，中间的屏幕也被比到。
stty -echo 2>/dev/null
p() { read -r _; }
printf '中文测试 abc\n'
printf '🙂🚀🎉 emoji\n'
printf 'e\314\201 a\314\210 combining\n'
p
printf '\033[5;78H中文折行\n'
p
printf '\033[7;1Hab\033[7;1H中\n'
printf '\033[8;1H中文\033[8;2Hx\n'
p
printf 'ＡＢＣ fullwidth\n'
