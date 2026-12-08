#!/bin/sh
# 开发用：把 Berth 打成 macOS 的 Berth.app（S2b 计划 3）。系统通知要求应用带 bundle id，
# 直接运行裸二进制时不弹通知。ad-hoc 签名，只在本机用。
#
# 用法：scripts/bundle-macos.sh [--release] [OUT_DIR]   （OUT_DIR 默认 target）
set -eu

if [ "$(uname -s)" != "Darwin" ]; then
  echo "bundle-macos.sh: 只在 macOS 上用" >&2
  exit 1
fi

profile=debug
cargo_flags=""
if [ "${1:-}" = "--release" ]; then
  profile=release
  cargo_flags="--release"
  shift
fi

root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-"$root/target"}
mkdir -p "$out"
out=$(cd "$out" && pwd)
app="$out/Berth.app"

# shellcheck disable=SC2086 # cargo_flags 是空或一个参数
cargo build --manifest-path "$root/Cargo.toml" $cargo_flags \
  -p berth-app -p berthd -p berth-cli -p berth-pty

target_dir=$(cargo metadata --manifest-path "$root/Cargo.toml" --format-version 1 --no-deps |
  sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')
bin="$target_dir/$profile"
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
</dict>
</plist>
EOF

codesign --force --deep -s - "$app"
echo "$app"
