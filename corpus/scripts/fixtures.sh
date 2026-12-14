#!/bin/sh
# 生成录制用的合成输入：都是编出来的内容，不含本机的任何信息。
# 用法：fixtures.sh DIR（DIR 会被清空重建）
set -eu
dir=$1
here=$(cd "$(dirname "$0")" && pwd)
rm -rf "$dir"
mkdir -p "$dir/raw"
cd "$dir"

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
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=Corpus GIT_AUTHOR_EMAIL=corpus@example.invalid
export GIT_COMMITTER_NAME=Corpus GIT_COMMITTER_EMAIL=corpus@example.invalid
git init -q -b main .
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
git merge -q --no-ff feature -m "merge feature" 2>/dev/null || true
sed -i.bak 's/quick brown/slow red/' long.txt && rm -f long.txt.bak
git add long.txt && commit "tweak long text"
printf 'uncommitted change\n' >> tabs.txt
