#!/bin/sh
# DEC 特殊图形字符集（ncurses 的画线字符）。
printf '\033(0lqqqqqqqqk\033(B\n'
printf '\033(0x\033(B  box   \033(0x\033(B\n'
printf '\033(0mqqqqqqqqj\033(B\n'
printf '\033)0\016tqqu\017 so-si\n'
printf 'plain again\n'
