#!/bin/sh
# Build the Samsung Galaxy Nexus (samsung-maguro, OMAP4460) image.
#
# This folder's DTS and MMS144 patches go on top of
# linux-postmarketos-omap; the config additions and the device package
# are applied to the pmaports checkout pmbootstrap is set up with.
#
# Inputs:
#   CHEIP_OUT       directory for boot.img and the rootfs image
#                   (default <repo>/out/samsung-maguro)
#   PMOS_PASSWORD   password for the phone's user (required)
#   PMB             pmbootstrap command (default pmbootstrap)
#
# The boot partition is only 8 MiB: check boot.img before flashing.
set -eu

: "${PMOS_PASSWORD:?set PMOS_PASSWORD}"
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
OUT=${CHEIP_OUT:-$ROOT/out/samsung-maguro}
PMB=${PMB:-pmbootstrap}

APORTS=$($PMB config aports)
K=""
for d in "$APORTS"/device/*/linux-postmarketos-omap; do
	[ -d "$d" ] && K=$d && break
done
[ -n "$K" ] || { echo "linux-postmarketos-omap not found in $APORTS" >&2; exit 1; }
CONFIG="$K/config-postmarketos-omap.armv7"
[ -f "$CONFIG" ] || { echo "missing $CONFIG" >&2; exit 1; }

# The pmaports device package (mainline kernel, not the downstream one).
# pmaports may keep the downstream device-samsung-maguro in more than one
# subfolder (testing/community); remove every copy so pmbootstrap sees one.
find "$APORTS/device" -maxdepth 2 -type d -name device-samsung-maguro \
	-exec rm -rf {} +
cp -r "$HERE/device-samsung-maguro" "$APORTS/device/testing/"

# The Cheip device package (root APKBUILD + files/, as the release
# workflow builds it).
if [ -f "$HERE/APKBUILD" ]; then
	rm -rf "$APORTS/cheip/cheip-device-samsung-maguro"
	mkdir -p "$APORTS/cheip/cheip-device-samsung-maguro"
	cp "$HERE/APKBUILD" "$APORTS/cheip/cheip-device-samsung-maguro/"
	cp -r "$HERE/files/." "$APORTS/cheip/cheip-device-samsung-maguro/"
fi

# Kernel patches, numbered after the package's own 0001-0011.
n=12
for f in "$HERE"/kernel/*.patch; do
	p=$(printf '%04d-%s' "$n" "$(basename "$f" | cut -d- -f2-)")
	cp "$f" "$K/$p"
	grep -qxF "$(printf '\t%s' "$p")" "$K/APKBUILD" ||
		sed -i "/^source=\"/,/^\"/ s|^\"\$|\t$p\n\"|" "$K/APKBUILD"
	n=$((n + 1))
done

# Kernel config additions: replace the option line, then append.  Both
# CONFIG_FOO=y lines and "# CONFIG_FOO is not set" lines are supported.
while IFS= read -r line; do
	case "$line" in
	CONFIG_*=*)
		opt=${line%%=*}
		;;
	"# CONFIG_"*" is not set")
		opt=${line#\# }
		opt=${opt% is not set}
		;;
	*)
		continue
		;;
	esac
	[ -n "$opt" ] || continue
	sed -i "/^$opt=/d; /^# $opt is not set/d" "$CONFIG"
	echo "$line" >> "$CONFIG"
done < "$HERE/kernel/config-additions"

# The kernel installs the DTBs under ti/omap; the OMAP deviceinfos
# (n900, espresso) use flat names.  Copy nested DTBs to the root too.
sed -i '/^package() {/,/^}/ s|^}$|\tfind "$pkgdir"/boot/dtbs -mindepth 2 -name "*.dtb" -exec cp {} "$pkgdir"/boot/dtbs/ \\;\n}|' "$K/APKBUILD"

$PMB config auto_zap_misconfigured_chroots yes
$PMB config device samsung-maguro
$PMB checksum linux-postmarketos-omap device-samsung-maguro cheip-device-samsung-maguro 2>/dev/null ||
	$PMB checksum linux-postmarketos-omap device-samsung-maguro

# Build the patched kernel explicitly: otherwise pmbootstrap installs the
# upstream binary package, which has no omap4-samsung-maguro DTB.
$PMB -y build --force --arch armv7 linux-postmarketos-omap

if [ -d "$APORTS/cheip/postmarketos-ui-cheip" ]; then
	$PMB config ui cheip
	$PMB build --arch armv7 cheip-shell postmarketos-ui-cheip cheip-device-samsung-maguro
fi

ADD=""
[ -d "$APORTS/cheip/cheip-device-samsung-maguro" ] &&
	ADD="--add cheip-device-samsung-maguro"
$PMB -y install --password "$PMOS_PASSWORD" $ADD

mkdir -p "$OUT"
EXP=$(mktemp -d)
$PMB export "$EXP"
cp -L "$EXP/boot.img" "$EXP/samsung-maguro.img" "$OUT/"
rm -rf "$EXP"
ls -l "$OUT"
