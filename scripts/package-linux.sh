#!/bin/sh
# Linux 桌面安装包：编译，装进 /usr/lib/berth（命令 /usr/bin/berth），打成 deb 与 rpm。
# 用法：scripts/package-linux.sh [OUT_DIR]   （默认 target/dist；要 dpkg-deb、dpkg-shlibdeps、rpmbuild、cargo-about）
# 依赖的系统库由 dpkg-shlibdeps 从二进制算出来（deb）；rpm 由 rpmbuild 自己算。
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-$root/target/dist}
cd "$root"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(uname -m)
deb_arch=$(case "$arch" in (x86_64) echo amd64 ;; (aarch64) echo arm64 ;; (*) echo "$arch" ;; esac)

cargo build --release -p berth-app -p berth-cli -p berthd -p berth-pty
mkdir -p "$out"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT

lib="$stage/usr/lib/berth"
mkdir -p "$lib" "$stage/usr/bin" "$stage/usr/share/applications" \
  "$stage/usr/share/icons/hicolor/scalable/apps" "$stage/usr/share/doc/berth"
for b in berth-app berth berthd berth-pty; do
  install -m 0755 "target/release/$b" "$lib/$b"
done
strip "$lib"/* 2>/dev/null || true
# 命令行：/usr/bin/berth 链到安装目录里那一份（daemon、持有进程在它旁边找）。
ln -s ../lib/berth/berth "$stage/usr/bin/berth"
install -m 0644 packaging/linux/berth.desktop "$stage/usr/share/applications/berth.desktop"
install -m 0644 packaging/icons/dusk.svg "$stage/usr/share/icons/hicolor/scalable/apps/berth.svg"
scripts/third-party.sh "$stage/usr/share/doc/berth/THIRD_PARTY_LICENSES.html"

# --- deb ---
deps=$(
  cd "$stage" && mkdir -p debian && printf 'Source: berth\n\nPackage: berth\n' > debian/control &&
  dpkg-shlibdeps -O usr/lib/berth/berth-app usr/lib/berth/berthd usr/lib/berth/berth usr/lib/berth/berth-pty 2>/dev/null |
    sed -n 's/^shlibs:Depends=//p'
)
rm -rf "$stage/debian"
size=$(du -sk "$stage/usr" | cut -f1)
mkdir -p "$stage/DEBIAN"
cat > "$stage/DEBIAN/control" <<CONTROL
Package: berth
Version: $version
Architecture: $deb_arch
Maintainer: Berth <noreply@berth.invalid>
Installed-Size: $size
Depends: $deps
Section: utils
Priority: optional
Homepage: https://github.com/jay-jasper/berth
Description: Terminal and workbench for coding agents
 Berth is a terminal with a daemon that keeps sessions alive, agent status,
 turn-by-turn review, worktrees and orchestration for coding agents.
CONTROL
dpkg-deb --root-owner-group --build "$stage" "$out/berth_${version}_${deb_arch}.deb" >/dev/null
rm -rf "$stage/DEBIAN"

# --- rpm ---
if command -v rpmbuild >/dev/null 2>&1; then
  top=$(mktemp -d)
  mkdir -p "$top/SPECS" "$top/BUILDROOT"
  cat > "$top/SPECS/berth.spec" <<SPEC
Name: berth
Version: $version
Release: 1
Summary: Terminal and workbench for coding agents
License: Proprietary
URL: https://github.com/jay-jasper/berth
AutoReqProv: yes

%description
Berth is a terminal with a daemon that keeps sessions alive, agent status,
turn-by-turn review, worktrees and orchestration for coding agents.

%install
cp -a $stage/usr %{buildroot}/

%files
/usr/lib/berth
/usr/bin/berth
/usr/share/applications/berth.desktop
/usr/share/icons/hicolor/scalable/apps/berth.svg
%doc /usr/share/doc/berth/THIRD_PARTY_LICENSES.html
SPEC
  rpmbuild --define "_topdir $top" --define "_build_id_links none" -bb "$top/SPECS/berth.spec" >/dev/null
  cp "$top"/RPMS/*/*.rpm "$out/"
  rm -rf "$top"
else
  echo "package-linux.sh: 没有 rpmbuild，跳过 rpm" >&2
fi
ls "$out"
