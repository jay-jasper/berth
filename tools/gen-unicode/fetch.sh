#!/bin/sh
# 取锁定版本的 UCD 文件到 <目录>，逐个核对 SHA-256。已经在且校验和对的不重下；
# 任何一个对不上就失败（不留下那个文件）。换版本：改 VERSION 与下面的校验和，重新生成表，更新 ADR-0017。
set -eu

VERSION=18.0.0
dir=${1:?usage: fetch.sh <dir>}
mkdir -p "$dir"

sum() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d' ' -f1
    else
        shasum -a 256 "$1" | cut -d' ' -f1
    fi
}

get() {
    path=$1
    want=$2
    out="$dir/$(basename "$path")"
    if [ -f "$out" ] && [ "$(sum "$out")" = "$want" ]; then
        return 0
    fi
    rm -f "$out" "$out.part"
    curl -fsSL --max-time 120 "https://www.unicode.org/Public/$VERSION/ucd/$path" -o "$out.part"
    got=$(sum "$out.part")
    if [ "$got" != "$want" ]; then
        rm -f "$out.part"
        echo "fetch.sh: checksum mismatch for $path: got $got, want $want" >&2
        exit 1
    fi
    mv "$out.part" "$out"
}

get EastAsianWidth.txt                    a0cf29eacd00cfcaec4381c6b7c281685f18dbb4e7ff82b4076ccb342ca839aa
get extracted/DerivedGeneralCategory.txt  d6b151d2d40ee9b1876d26f417980f45ffae47b6055ccf7203cb31f07a030f94
get emoji/emoji-data.txt                  80d00f8e616a0ef27fd6b8de3b758c06383b5d917e2977709578e68baf733bf1
get emoji/emoji-variation-sequences.txt   ff1707564aa1f1b2fcf4ec92d609d4cb26940bc0d4dcf07f5328ad6879e84da3
get auxiliary/GraphemeBreakProperty.txt   0839dcb79e4ac639ecd538b1abf7c9d22e3f9dd265b7e182d33627aa4d75b45a
get DerivedCoreProperties.txt             09c928886a178fcafd93c29e4bd59073a058e5a100b716d425cb563ab50f68c9
get auxiliary/GraphemeBreakTest.txt       b0cf047ee94485bbdc846de2b902f5f8a815f6b674f9d04223cddadd91c9df31
echo "fetch.sh: UCD $VERSION in $dir"
