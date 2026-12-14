#!/bin/sh
# 备用屏：进去画东西，出来主屏原样。
printf 'main screen line 1\nmain screen line 2\n'
printf '\033[?1049h\033[2J\033[Halt screen content\033[5;5Hmore alt'
sleep 0.3
printf '\033[?1049l'
printf 'back on main\n'
printf '\033[?47h\033[2J\033[Hlegacy alt\033[?47l'
printf 'after legacy alt\n'
