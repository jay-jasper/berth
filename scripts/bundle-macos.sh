#!/bin/sh
# 开发用：把 Berth 打成 macOS 的 Berth.app（S2b 计划 3）。系统通知要求应用带 bundle id，
# 直接运行裸二进制时不弹通知。ad-hoc 签名，只在本机用。
#
# 发布时（S6f）由 scripts/package-macos.sh 接着签名、打 dmg。
#
# 用法：scripts/bundle-macos.sh [--release] [--target TRIPLE] [--remote-dir DIR] [OUT_DIR]   （OUT_DIR 默认 target）
#   --remote-dir：把 DIR 里的 Linux 远端包（*.tar.gz）放进 app，`berth remote install` 从那里取。
set -eu

if [ "$(uname -s)" != "Darwin" ]; then
  echo "bundle-macos.sh: 只在 macOS 上用" >&2
  exit 1
fi

profile=debug
cargo_flags=""
triple=""
remote_dir=""
while [ $# -gt 0 ]; do
  case $1 in
    --release)
      profile=release
      cargo_flags="$cargo_flags --release"
      shift
      ;;
    --target)
      triple=$2
      cargo_flags="$cargo_flags --target $2"
      shift 2
      ;;
    --remote-dir)
      remote_dir=$2
      shift 2
      ;;
    *) break ;;
  esac
done

root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-"$root/target"}
mkdir -p "$out"
out=$(cd "$out" && pwd)
app="$out/Berth.app"

# shellcheck disable=SC2086 # cargo_flags 是几个不带空格的参数
cargo build --manifest-path "$root/Cargo.toml" $cargo_flags \
  -p berth-app -p berthd -p berth-cli -p berth-pty

target_dir=$(cargo metadata --manifest-path "$root/Cargo.toml" --format-version 1 --no-deps |
  sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
bin="$target_dir/${triple:+$triple/}$profile"
version=$(cargo metadata --manifest-path "$root/Cargo.toml" --format-version 1 --no-deps |
  sed -n 's/.*"name":"berth-app","version":"\([^"]*\)".*/\1/p')
[ -n "$version" ] || version=0.0.0

rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
# daemon、命令行与持有进程都按「与自己同目录」找彼此。可执行文件不能叫 `Berth`：
# macOS 的文件系统默认不分大小写，会和命令行 `berth` 撞名（显示的名字来自 CFBundleName）。
for exe in berth-app berthd berth berth-pty; do
  cp "$bin/$exe" "$app/Contents/MacOS/$exe"
done

if [ -n "$remote_dir" ]; then
  mkdir -p "$app/Contents/Resources/remote"
  found=0
  for pkg in "$remote_dir"/*.tar.gz; do
    [ -f "$pkg" ] || continue
    cp "$pkg" "$app/Contents/Resources/remote/"
    found=1
  done
  [ $found = 1 ] || { echo "bundle-macos.sh: $remote_dir 里没有远端包" >&2; exit 1; }
fi

# 图标：默认用 dusk 生成 .icns；几套都留一张 PNG，`[app] icon` 运行时换程序坞里的（只用系统自带的 sips、iconutil）。
mkdir -p "$app/Contents/Resources/icons"
iconset=$(mktemp -d)/Berth.iconset
mkdir "$iconset"
for s in 16 32 128 256 512; do
  sips -s format png -z $s $s "$root/packaging/icons/dusk.svg" --out "$iconset/icon_${s}x${s}.png" >/dev/null
  sips -s format png -z $((s * 2)) $((s * 2)) "$root/packaging/icons/dusk.svg" --out "$iconset/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/Berth.icns"
rm -r "$(dirname "$iconset")"
for svg in "$root"/packaging/icons/*.svg; do
  name=$(basename "$svg" .svg)
  sips -s format png -z 512 512 "$svg" --out "$app/Contents/Resources/icons/$name.png" >/dev/null
done

# 第三方许可声明：发版必须有（BERTH_REQUIRE_NOTICES=1），本地自用的包没装 cargo-about 就跳过。
if command -v cargo-about >/dev/null 2>&1; then
  "$root/scripts/third-party.sh" "$app/Contents/Resources/THIRD_PARTY_LICENSES.html"
elif [ -n "${BERTH_REQUIRE_NOTICES:-}" ]; then
  echo "bundle-macos.sh: 发版要第三方许可声明，没有 cargo-about" >&2
  exit 1
else
  echo "bundle-macos.sh: 没有 cargo-about，跳过第三方许可声明（发版不能跳）" >&2
fi

cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key>
  <string>dev.berth.app</string>
  <key>CFBundleName</key>
  <string>Berth</string>
  <key>CFBundleDisplayName</key>
  <string>Berth</string>
  <key>CFBundleIconFile</key>
  <string>Berth</string>
  <key>CFBundleExecutable</key>
  <string>berth-app</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>$version</string>
  <key>CFBundleVersion</key>
  <string>$version</string>
  <key>LSMinimumSystemVersion</key>
  <string>13.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.developer-tools</string>
  <key>NSHumanReadableCopyright</key>
  <string>Berth contributors</string>
</dict>
</plist>
EOF

codesign --force --deep -s - "$app"
echo "$app"
