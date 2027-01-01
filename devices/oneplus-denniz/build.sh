#!/bin/sh
# Builds the OnePlus Nord 2 5G (oneplus-denniz) kernel and postmarketOS
# device package with pmbootstrap.
#
# Usage: build.sh [pmaports-dir]
# Run from the cheip-os checkout after pmbootstrap init (device oneplus-denniz).
# The release workflow passes the pmaports directory as the first argument.
#
# Wi-Fi/Bluetooth firmware is extracted at boot from the stock vendor
# partition inside super by the initramfs hook; no local blob package is
# needed and no vendor blobs are committed to the repository.
set -eu
HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
PMB=${PMB:-pmbootstrap}
APORTS=${1:-$($PMB config aports)}
TESTING="$APORTS/device/testing"

mkdir -p "$TESTING"
rm -rf "$TESTING/device-oneplus-denniz" "$TESTING/linux-postmarketos-mediatek-mt6893"
cp -r "$HERE/device-oneplus-denniz" "$TESTING/"
mkdir -p "$TESTING/linux-postmarketos-mediatek-mt6893"
cp "$HERE/kernel/APKBUILD" "$HERE"/kernel/config-* \
	"$HERE"/kernel/[0-9][0-9][0-9][0-9]-*.patch \
	"$TESTING/linux-postmarketos-mediatek-mt6893/"

$PMB checksum linux-postmarketos-mediatek-mt6893 device-oneplus-denniz
$PMB build --arch aarch64 linux-postmarketos-mediatek-mt6893 device-oneplus-denniz
