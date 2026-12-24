#!/bin/sh
# 发布用（S6f）：给 Berth.app 签名、打成 dmg、公证。没有证书时 ad-hoc 签名、不公证，并写明。
#
# 用法：scripts/package-macos.sh <Berth.app> <版本> <输出目录>
# 环境变量（都可选）：
#   BERTH_SIGN_IDENTITY   钥匙串里的 Developer ID Application 身份；没有就 ad-hoc
#   BERTH_NOTARY_KEY      App Store Connect API key（.p8 文件的路径），同时要
#   BERTH_NOTARY_KEY_ID、BERTH_NOTARY_ISSUER
set -eu

if [ $# -ne 3 ]; then
  echo "用法：$0 <Berth.app> <版本> <输出目录>" >&2
  exit 2
fi
app=$1
version=$2
out=$3
identity=${BERTH_SIGN_IDENTITY:-}
notary_key=${BERTH_NOTARY_KEY:-}

if [ -n "$notary_key" ] && [ -z "$identity" ]; then
  echo "package-macos.sh: 公证要先签名（设了 BERTH_NOTARY_KEY 却没有 BERTH_SIGN_IDENTITY）" >&2
  exit 1
fi

sign() {
  if [ -n "$identity" ]; then
    codesign --force --options runtime --timestamp -s "$identity" "$1"
  else
    codesign --force -s - "$1"
  fi
}

# 从里到外：先签每个可执行文件，再签 .app（不用 --deep，Apple 不建议签名时用）。
for exe in "$app"/Contents/MacOS/*; do
  sign "$exe"
done
sign "$app"
codesign --verify --deep --strict --verbose=2 "$app"

arch=$(lipo -archs "$app/Contents/MacOS/berth-app" | tr ' ' '-')
mkdir -p "$out"
# 自动更新用的包（C1）：签好的 .app 打成 tar.gz；架构写成应用自己认的名字（arm64 → aarch64）。
update_arch=$(printf '%s' "$arch" | sed 's/arm64/aarch64/')
tar -czf "$out/berth-$version-macos-$update_arch.app.tar.gz" -C "$(dirname "$app")" "$(basename "$app")"
dmg="$out/Berth-$version-$arch.dmg"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
ditto "$app" "$stage/Berth.app"
ln -s /Applications "$stage/Applications"
rm -f "$dmg"
hdiutil create -quiet -volname "Berth $version" -srcfolder "$stage" -fs HFS+ -format UDZO "$dmg"

if [ -n "$identity" ]; then
  codesign --force --timestamp -s "$identity" "$dmg"
fi

if [ -n "$notary_key" ]; then
  result=$(xcrun notarytool submit "$dmg" --key "$notary_key" \
    --key-id "${BERTH_NOTARY_KEY_ID:?}" --issuer "${BERTH_NOTARY_ISSUER:?}" \
    --wait --output-format json) || true
  echo "$result"
  # notarytool 在公证被拒（Invalid）时也可能返回 0：按结果里的状态判断。
  case $(printf '%s' "$result" | tr -d ' \n') in
    *'"status":"Accepted"'*) ;;
    *)
      echo "package-macos.sh: 公证没有通过（用 notarytool log <id> 看原因）" >&2
      exit 1
      ;;
  esac
  xcrun stapler staple "$dmg"
  spctl -a -t open --context context:primary-signature -v "$dmg"
else
  echo "package-macos.sh: 未公证"
fi
if [ -z "$identity" ]; then
  echo "package-macos.sh: 未签名（ad-hoc），下载后第一次打开要在「系统设置 → 隐私与安全性」里放行"
fi
echo "$dmg"
