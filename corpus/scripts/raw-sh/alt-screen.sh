#!/bin/sh
# 备用屏：进去画东西，出来主屏原样。
# 阶段之间等一次回车（录制脚本发的）：每个阶段结束时有一个检查点，中间的屏幕也被比到。
stty -echo 2>/dev/null
p() { read -r _; }
printf 'main screen line 1\nmain screen line 2\n'
p
printf '\033[?1049h\033[2J\033[Halt screen content\033[5;5Hmore alt'
p
printf '\033[?1049l'
printf 'back on main\n'
p
printf '\033[?47h\033[2J\033[Hlegacy alt'
p
printf '\033[?47l'
printf 'after legacy alt\n'
