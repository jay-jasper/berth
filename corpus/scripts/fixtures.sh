#!/bin/sh
# 生成录制用的合成输入：都是编出来的内容，不含本机的任何信息。
# 用法：fixtures.sh DIR（DIR 会被清空重建）
set -eu
dir=${1:-}
here=$(cd "$(dirname "$0")" && pwd)
# 这个目录会被整个删掉重建：只接受绝对路径，并且要么还不存在、要么是上一次这个脚本建的（里面有标记文件）。
case $dir in
    /*/*) ;;
    *) echo "fixtures.sh: 要一个绝对路径的目录（不能是根目录下的第一层）：'$dir'" >&2; exit 2 ;;
esac
if [ -e "$dir" ] && [ ! -f "$dir/.berth-corpus-fixtures" ]; then
    echo "fixtures.sh: $dir 已经存在，而且不是这个脚本建的；不动它" >&2
    exit 2
fi
rm -rf "$dir"
mkdir -p "$dir/raw"
cd "$dir"
: > .berth-corpus-fixtures

cat > sample.rs <<'RS'
//! A tiny module used as editor input.
use std::collections::HashMap;

/// Counts words in a line.
pub fn count_words(line: &str) -> HashMap<&str, usize> {
    let mut map = HashMap::new();
    for word in line.split_whitespace() {
        *map.entry(word).or_insert(0) += 1;
    }
    map
}

fn print_all(map: &HashMap<&str, usize>) {
    for (word, n) in map {
        println!("{word}: {n}");
    }
}

fn main() {
    let text = "the quick brown fox jumps over the lazy dog the end";
    let map = count_words(text);
    print_all(&map);
    let total: usize = map.values().sum();
    println!("total = {total}");
}
RS

i=1
: > long.txt
while [ "$i" -le 300 ]; do
    printf 'line %03d: the quick brown fox jumps over the lazy dog\n' "$i" >> long.txt
    i=$((i + 1))
done

cat > wide.txt <<'TXT'
中文宽字符：每个字占两格。
日本語のテキスト、かな、カナ。
한국어 텍스트 예시입니다.
emoji: 🙂 🚀 🎉 ✅ ❌ 👍
mixed: abc中文def日本語ghi
combining: é ä ñ (written literally below)
é ä ñ
box: ┌─┬─┐ │ │ │ └─┴─┘
TXT

printf 'a\tb\tc\n\tindented with a tab\ntrailing spaces   \n\t\tdouble tab\nno tabs here\n' > tabs.txt

{
    i=0
    while [ "$i" -le 15 ]; do
        printf '\033[38;5;%dmcolor %2d\033[0m \033[48;5;%dm  bg  \033[0m\n' "$i" "$i" "$i"
        i=$((i + 1))
    done
    printf '\033[1mbold\033[0m \033[4munderline\033[0m \033[7minverse\033[0m \033[3mitalic\033[0m\n'
    printf '\033[38;2;255;100;0mtruecolor orange\033[0m \033[48;2;0;80;160mtruecolor bg\033[0m\n'
} > colors.txt

cp "$here"/raw-sh/*.sh raw/

# 一个合成的 git 仓库：固定的作者与时间，结果可重复。
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 TZ=UTC
export GIT_AUTHOR_NAME=Corpus GIT_AUTHOR_EMAIL=corpus@example.invalid
export GIT_COMMITTER_NAME=Corpus GIT_COMMITTER_EMAIL=corpus@example.invalid
git init -q -b main .
printf '.berth-corpus-fixtures\n' > .git/info/exclude
n=1
commit() {
    GIT_AUTHOR_DATE="2026-01-0${n}T12:00:00Z" GIT_COMMITTER_DATE="2026-01-0${n}T12:00:00Z" \
        git commit -q -m "$1"
    n=$((n + 1))
}
git add sample.rs long.txt && commit "add sample and long text"
git checkout -q -b feature
printf '// feature work\n' >> sample.rs && git add sample.rs && commit "feature: annotate sample"
git checkout -q main
git add wide.txt tabs.txt && commit "add wide and tabs fixtures"
# 合并提交也用固定的时间（不然它的哈希每次重录都变，日期里还会带上录制的时刻与时区）。
GIT_AUTHOR_DATE="2026-01-0${n}T12:00:00Z" GIT_COMMITTER_DATE="2026-01-0${n}T12:00:00Z" \
    git merge -q --no-ff feature -m "merge feature"
n=$((n + 1))
sed -i.bak 's/quick brown/slow red/' long.txt && rm -f long.txt.bak
git add long.txt && commit "tweak long text"
printf 'uncommitted change\n' >> tabs.txt

# 别的 TUI 程序（tmux、fzf）用的：放在 tui/ 下，不进上面那个仓库的状态（git status 的录制不变）。
mkdir -p tui
printf 'tui/\n' >> .git/info/exclude
# tmux：不读用户配置；状态栏右边默认是主机名与时间，清掉；shell 用固定提示符的 sh。
cat > tui/tmux.conf <<'CONF'
set -g status-right ""
set -g default-command "env PS1='$ ' /bin/sh"
set -g history-limit 2000
CONF
i=1
: > tui/items.txt
while [ $i -le 400 ]; do
    printf 'src/module_%03d/handler_%s.rs\n' "$i" "$(printf '%s' "$i" | tr 0-9 a-j)" >> tui/items.txt
    i=$((i + 1))
done
printf 'fzf --no-mouse < tui/items.txt\n' > tui/fzf-full.sh
printf 'echo before; fzf --no-mouse --height 40%% --border --prompt "pick> " < tui/items.txt; echo after\n' > tui/fzf-inline.sh
