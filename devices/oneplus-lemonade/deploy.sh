#!/bin/sh
# Deploy Cheip OS (aarch64) to OnePlus 9 (oneplus-lemonade) running postmarketOS (systemd).
#
# Usage:
#   ./devices/oneplus-lemonade/deploy.sh [user@172.16.42.1]
#   ./devices/oneplus-lemonade/deploy.sh --rootfs /path/to/mounted/rootfs
#
# Safety: ONLY writes Cheip OS files to the Linux rootfs.
# NEVER overwrites system directory ownership (uses explicit file list + --owner=0 --group=0).
# NEVER touches /boot, bootloader, or other device partitions.
set -e

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
DIST="${DIST:-$ROOT/dist-lemonade}"
DEV="$ROOT/devices/oneplus-lemonade/files"

if [ ! -x "$DIST/cheip-shell" ] || [ ! -x "$DIST/cheip-gpuflip" ]; then
	echo "Missing built binaries in $DIST. Run ./devices/oneplus-lemonade/build.sh first." >&2
	exit 1
fi

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

mkdir -p \
	"$STAGE/usr/bin" \
	"$STAGE/usr/libexec/cheip" \
	"$STAGE/usr/share/xdg-desktop-portal/portals" \
	"$STAGE/usr/share/dbus-1/services" \
	"$STAGE/usr/share/cheip/shots" \
	"$STAGE/usr/share/cheip/www" \
	"$STAGE/usr/lib/udev/rules.d" \
	"$STAGE/usr/lib/systemd/system" \
	"$STAGE/etc/systemd/user" \
	"$STAGE/etc/polkit-1/rules.d" \
	"$STAGE/etc/sudoers.d" \
	"$STAGE/etc/doas.d" \
	"$STAGE/etc/NetworkManager/conf.d"

install -m755 "$DIST/cheip-shell" "$STAGE/usr/bin/cheip-shell"
install -m755 "$ROOT/system/cheip-web/cheip-web" "$STAGE/usr/bin/cheip-web"
install -m755 "$DIST/cheip-gpuflip" "$STAGE/usr/libexec/cheip/cheip-gpuflip"
install -m755 "$DEV/cheip-session-lemonade" "$STAGE/usr/libexec/cheip/cheip-session"
install -m755 "$DEV/cheip-pre-lemonade" "$STAGE/usr/libexec/cheip/cheip-pre-lemonade"
install -m755 "$DEV/cheip-helper-lemonade" "$STAGE/usr/libexec/cheip/cheip-helper"
install -m755 "$DEV/lemonade-sleepd" "$STAGE/usr/libexec/cheip/lemonade-sleepd"
install -m755 "$ROOT/system/cheip-helper" "$STAGE/usr/libexec/cheip/cheip-helper-core"

install -m755 "$ROOT/system/portal/cheip-portal" "$STAGE/usr/libexec/cheip/cheip-portal"
install -m644 "$ROOT/system/portal/cheip.portal" "$STAGE/usr/share/xdg-desktop-portal/portals/cheip.portal"
install -m644 "$ROOT/system/portal/cheip-portals.conf" "$STAGE/usr/share/xdg-desktop-portal/cheip-portals.conf"
install -m644 "$ROOT/system/portal/org.freedesktop.impl.portal.desktop.cheip.service" "$STAGE/usr/share/dbus-1/services/org.freedesktop.impl.portal.desktop.cheip.service"

for f in "$ROOT"/system/shots/*.jpg; do
	[ -e "$f" ] && install -m644 "$f" "$STAGE/usr/share/cheip/shots/$(basename "$f")"
done
install -m644 "$ROOT/system/www/index.html" "$STAGE/usr/share/cheip/www/index.html"

install -m644 "$DEV/90-cheip-lemonade.rules" "$STAGE/usr/lib/udev/rules.d/90-cheip-lemonade.rules"
install -m644 "$DEV/cheip-shell.service" "$STAGE/usr/lib/systemd/system/cheip-shell.service"
install -m644 "$DEV/lemonade-sleepd.service" "$STAGE/usr/lib/systemd/system/lemonade-sleepd.service"
install -m644 "$DEV/waydroid-container.service" "$STAGE/usr/lib/systemd/system/waydroid-container.service"
install -m644 "$DEV/xdg-desktop-portal.service" "$STAGE/etc/systemd/user/xdg-desktop-portal.service"
install -m644 "$DEV/xdg-desktop-portal-gtk.service" "$STAGE/etc/systemd/user/xdg-desktop-portal-gtk.service"
install -m644 "$DEV/50-cheip-sensors.rules" "$STAGE/etc/polkit-1/rules.d/50-cheip-sensors.rules"
install -m440 "$DEV/cheip-sudoers" "$STAGE/etc/sudoers.d/cheip"
install -m644 "$DEV/cheip-doas.conf" "$STAGE/etc/doas.d/cheip.conf"
install -m644 "$DEV/20-wifi-iwd.conf" "$STAGE/etc/NetworkManager/conf.d/20-wifi-iwd.conf"

if [ "${1:-}" = "--rootfs" ]; then
	ROOTFS="${2:?missing rootfs path}"
	[ -d "$ROOTFS/etc" ] || { echo "$ROOTFS does not look like a rootfs" >&2; exit 1; }
	echo "Installing staged Cheip OS files into $ROOTFS..."
	mkdir -p "$ROOTFS/usr/libexec/cheip" "$ROOTFS/usr/share/cheip/shots" "$ROOTFS/usr/share/cheip/www" \
		"$ROOTFS/usr/share/xdg-desktop-portal/portals" "$ROOTFS/usr/share/dbus-1/services" \
		"$ROOTFS/usr/lib/udev/rules.d" "$ROOTFS/usr/lib/systemd/system" \
		"$ROOTFS/etc/systemd/user" "$ROOTFS/etc/polkit-1/rules.d" "$ROOTFS/etc/sudoers.d"
	(cd "$STAGE" && find . -type f -print0 | tar --null -T - --owner=0 --group=0 -cf -) \
		| tar -C "$ROOTFS" -xpf -
	chmod 0440 "$ROOTFS/etc/sudoers.d/cheip"
	echo "ROOTFS_DEPLOY_OK"
	exit 0
fi

HOST="${1:-user@172.16.42.1}"
echo "Deploying staged Cheip OS files to $HOST (Linux rootfs only)..."
(cd "$STAGE" && find . -type f -print0 | tar --null -T - --owner=0 --group=0 -cf -) \
	| ssh "$HOST" 'sudo mkdir -p /usr/libexec/cheip /usr/share/cheip/shots /usr/share/cheip/www /usr/share/xdg-desktop-portal/portals /usr/share/dbus-1/services /usr/lib/udev/rules.d /usr/lib/systemd/system /etc/systemd/user /etc/polkit-1/rules.d /etc/sudoers.d && sudo rm -rf /etc/systemd/user/xdg-desktop-portal.service.d && sudo tar -C / -xpf - && sudo chmod 0440 /etc/sudoers.d/cheip && sudo udevadm control --reload-rules && sudo systemctl daemon-reload && echo "DEPLOY_OK"'
