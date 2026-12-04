#!/bin/sh
# Build this binary package against the Debian 13 runtime.
set -eu
cd "$(dirname "$0")/../.."
. /etc/os-release
if [ "$ID" != debian ] || [ "${VERSION_ID:-}" != 13 ]; then
    echo "Build the binary package in Debian 13 so its shared-library dependencies match." >&2
    exit 1
fi
version=${1:-0.1.0-1}
dpkg --validate-version "$version"
out=$(realpath -m "${2:-target/debian-package}")
mkdir -p "$out"
if [ -z "${BUBBLEWM_PACKAGE_BINARY_DIR:-}" ]; then
    make -f packaging/Makefile all
fi
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
make -f packaging/Makefile stage DESTDIR="$stage/root" \
    BINARY_DIR="${BUBBLEWM_PACKAGE_BINARY_DIR:-target/release}"
install -Dm0644 config/bubblewm.toml "$stage/root/etc/bubblewm/config.toml"
install -Dm0644 LICENSE "$stage/root/usr/share/doc/bubblewm/copyright"
install -d "$stage/root/DEBIAN" "$stage/debian"
cat >"$stage/debian/control" <<'CONTROL'
Source: bubblewm
Section: x11
Priority: optional
Maintainer: BubbleWM contributors <noreply@github.com>

Package: bubblewm
Architecture: any
Description: BubbleWM Wayland compositor and graphical session
CONTROL
depends=$(cd "$stage" && dpkg-shlibdeps -O root/usr/bin/bubblewm root/usr/bin/bubblewm-session \
    root/usr/bin/bubblewm-config root/usr/libexec/bubblewm-greeter root/usr/libexec/bubblewm-session-worker)
depends=${depends#shlibs:Depends=}
test -n "$depends"
architecture=$(dpkg --print-architecture)
{
    printf 'Package: bubblewm\nVersion: %s\nArchitecture: %s\n' "$version" "$architecture"
    printf 'Section: x11\nPriority: optional\nMaintainer: BubbleWM contributors <noreply@github.com>\n'
    printf 'Depends: %s, systemd, systemd-sysv, libpam-systemd, kbd, libwayland-server0, libegl1, libegl-mesa0, libgles2, libgl1-mesa-dri, dbus-user-session, python3, python3-gi, gir1.2-gtk-4.0 (>= 4.12), python3-pil\n' "$depends"
    printf 'Recommends: foot\n'
    printf 'Description: BubbleWM Wayland compositor and graphical session\n Native DRM/KMS compositor with BubbleSession and BubbleGreeter.\n'
} >"$stage/root/DEBIAN/control"
find "$stage/root/etc" -type f -printf '/etc/%P\n' | LC_ALL=C sort >"$stage/root/DEBIAN/conffiles"
for script in postinst prerm postrm; do
    install -m0755 "packaging/debian/$script" "$stage/root/DEBIAN/$script"
done
install -Dm0644 packaging/debian/greeter.sysusers "$stage/root/usr/lib/sysusers.d/bubblewm.conf"
dpkg-deb --root-owner-group --build "$stage/root" "$out/bubblewm_${version}_${architecture}.deb"
