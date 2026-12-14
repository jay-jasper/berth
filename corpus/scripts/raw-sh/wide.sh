#!/bin/sh
# 宽字符、emoji、组合字符、行尾的宽字符折行。
printf '中文测试 abc\n'
printf '🙂🚀🎉 emoji\n'
printf 'e\314\201 a\314\210 combining\n'
printf '\033[5;78H中文折行\n'
printf '\033[7;1Hab\033[7;1H中\n'
printf '\033[8;1H中文\033[8;2Hx\n'
printf 'ＡＢＣ fullwidth\n'
