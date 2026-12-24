#!/bin/sh
# Package (or install into a mounted rootfs) the aarch64 Cheip OS userspace bundle
# for Lenovo ZUK Z2 Plus.
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/../.." && pwd)
BUILD="${CHEIP_BUILD_DIR:-$ROOT/build}"
if [ ! -x "$BUILD/out/cheip-shell-aarch64" ] && [ -x "$ROOT/../zuk-z2_plus-linux/build/out/cheip-shell-aarch64" ]; then
	BUILD=$(CDPATH= cd -- "$ROOT/../zuk-z2_plus-linux/build" && pwd)
fi

BIN="${CHEIP_SHELL_BIN:-$BUILD/out/cheip-shell-aarch64}"
STAGE="$BUILD/stage"
TAR="${CHEIP_BUNDLE_OUT:-$BUILD/out/cheip-z2plus-bundle.tar.gz}"

[ -x "$BIN" ] || { echo "missing $BIN (run ./devices/zuk-z2-plus/build-cheip-shell.sh first)" >&2; exit 1; }

rm -rf "$STAGE"
mkdir -p \
	"$STAGE/usr/bin" \
	"$STAGE/usr/libexec/cheip" \
	"$STAGE/usr/share/xdg-desktop-portal/portals" \
	"$STAGE/usr/share/dbus-1/services" \
	"$STAGE/usr/share/cheip/www" \
	"$STAGE/usr/share/cheip/shots" \
	"$STAGE/etc/doas.d" \
	"$STAGE/root"

install -m755 "$BIN" "$STAGE/usr/bin/cheip-shell"
install -m755 "$ROOT/system/cheip-web/cheip-web" "$STAGE/usr/bin/cheip-web"
install -m755 "$ROOT/system/portal/cheip-portal" "$STAGE/usr/libexec/cheip/cheip-portal"
install -m644 "$ROOT/system/portal/cheip.portal" "$STAGE/usr/share/xdg-desktop-portal/portals/cheip.portal"
install -m644 "$ROOT/system/portal/cheip-portals.conf" "$STAGE/usr/share/xdg-desktop-portal/cheip-portals.conf"
install -m644 "$ROOT/system/portal/org.freedesktop.impl.portal.desktop.cheip.service" \
	"$STAGE/usr/share/dbus-1/services/org.freedesktop.impl.portal.desktop.cheip.service"
install -m644 "$ROOT/system/www/index.html" "$STAGE/usr/share/cheip/www/index.html"
for f in "$ROOT/system/shots/"*.jpg; do
	[ -e "$f" ] && install -m644 "$f" "$STAGE/usr/share/cheip/shots/$(basename "$f")"
done

install -m755 "$SCRIPT_DIR/cheip-helper" "$STAGE/usr/libexec/cheip/cheip-helper"
install -m755 "$SCRIPT_DIR/run-cheip.sh" "$STAGE/root/run-cheip.sh"
install -m600 "$ROOT/system/cheip.doas.conf" "$STAGE/etc/doas.d/cheip.conf"

mkdir -p "$(dirname "$TAR")"
tar --owner=0 --group=0 -C "$STAGE" -czf "$TAR" .
echo "wrote $TAR ($(du -h "$TAR" | awk '{print $1}'))"

if [ "${1:-}" != "" ]; then
	TARGET="$1"
	[ -d "$TARGET/etc" ] || { echo "target $TARGET does not look like a rootfs" >&2; exit 1; }
	tar -C "$TARGET" -xzpf "$TAR"
	echo "installed bundle into $TARGET"
fi
