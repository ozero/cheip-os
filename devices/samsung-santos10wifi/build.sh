#!/bin/sh
# Builds what the Galaxy Tab 3 10.1 Wi-Fi needs besides the shared system:
# the postmarketOS 3.4.34 kernel with the patches in kernel/, the device
# package and the initramfs with the kernel 3.x fixes (build/prepare-aports.sh).
#   build.sh <pmaports-dir> <repo-dir> [odin]
# With "odin" it also installs the image and packs boot.img and system.img
# into cheip-santos10wifi.tar.md5 for the AP slot of Odin. The user's
# password comes from CHEIP_INSTALL_PASSWORD (required for "odin").
# pmbootstrap must be installed and initialised. Contains no vendor files.
set -eu
A=$1 REPO=$2
sh "$REPO/devices/samsung-santos10wifi/build/prepare-aports.sh" "$A" "$REPO"
pmbootstrap config device samsung-santos10wifi
# no sccache for 32-bit x86 in Alpine; the port is archived in pmaports, so
# its firmware package is not on the mirror and is built here
pmbootstrap --no-ccache -y build --arch x86 linux-samsung-santos10wifi device-samsung-santos10wifi \
	firmware-samsung-santos10wifi postmarketos-initramfs

[ "${3:-}" = odin ] || exit 0
: "${CHEIP_INSTALL_PASSWORD:?set CHEIP_INSTALL_PASSWORD to the user password for the image}"
pmbootstrap --no-ccache -y install --no-fde --password "$CHEIP_INSTALL_PASSWORD" \
	--add "cheip-device-samsung-santos10wifi"
OUT=$(mktemp -d)
pmbootstrap export "$OUT"
cd "$OUT"
# kernel 3.4 boots a gzip initramfs only (zstd: reboot loop at the logo)
[ "$(head -c 2 "$(readlink -f initramfs)" | od -An -tx1 | tr -d ' ')" = 1f8b ] || {
	echo "the initramfs is not gzip: device-samsung-santos10wifi is stale" >&2; exit 1; }
# Odin writes each file to the partition of the same name in the PIT
cp -L boot.img boot.img.odin && mv boot.img.odin boot.img
# the export is already an Android sparse image (deviceinfo_flash_sparse):
# Odin takes it as it is, and img2simg would wrap it a second time
IMG=$(readlink -f samsung-santos10wifi.img)
if [ "$(head -c 4 "$IMG" | od -An -tx1 | tr -d ' ')" = 3aff26ed ]; then
	cp "$IMG" system.img
else
	img2simg "$IMG" system.img
fi
tar -H ustar --owner=0 --group=0 -cf cheip-santos10wifi.tar boot.img system.img
SUM=$(md5sum cheip-santos10wifi.tar | cut -d' ' -f1)
printf '%s  cheip-santos10wifi.tar\n' "$SUM" >> cheip-santos10wifi.tar
mv cheip-santos10wifi.tar "$REPO/cheip-santos10wifi.tar.md5"
rm -f boot.img system.img
echo "$REPO/cheip-santos10wifi.tar.md5"
