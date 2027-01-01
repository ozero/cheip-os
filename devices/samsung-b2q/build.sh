#!/bin/sh
# Puts the Flip3's packages into pmaports and builds them with pmbootstrap.
#   sh devices/samsung-b2q/build.sh [PMAPORTS_DIR]
# Run scripts/pmaports-cheip.sh first; the image is made afterwards, see README.md.
# Samsung's firmware cannot be shipped: firmware/extract.sh makes its tarball
# from the owner's stock firmware, and without it this stops.
set -e
D=$(cd "$(dirname "$0")" && pwd)
APORTS=${1:-$(pmbootstrap config aports | tail -n 1)}
[ -d "$APORTS" ] || { echo "pmaports folder not found: give it as the first argument" >&2; exit 1; }
FWVER=$(sed -n 's/^pkgver=//p' "$D/firmware/APKBUILD")
[ -s "$D/firmware/firmware-samsung-b2q-$FWVER.tar.gz" ] || {
	echo "firmware/firmware-samsung-b2q-$FWVER.tar.gz is missing: make it from your stock firmware (README.md, Build)" >&2
	exit 1
}

T=$APORTS/device/testing
mkdir -p "$T" "$APORTS/cheip"
rm -rf "$T/device-samsung-b2q" "$T/linux-samsung-b2q" "$T/firmware-samsung-b2q" "$APORTS/cheip/cheip-device-samsung-b2q"
cp -r "$D/device-samsung-b2q" "$T/"
cp -r "$D/kernel" "$T/linux-samsung-b2q"
cp -r "$D/firmware" "$T/firmware-samsung-b2q"
cp -r "$D/pkg" "$APORTS/cheip/cheip-device-samsung-b2q"

for p in firmware-samsung-b2q linux-samsung-b2q device-samsung-b2q cheip-device-samsung-b2q; do
	pmbootstrap checksum "$p"
done
pmbootstrap build --arch aarch64 firmware-samsung-b2q linux-samsung-b2q device-samsung-b2q cheip-device-samsung-b2q
