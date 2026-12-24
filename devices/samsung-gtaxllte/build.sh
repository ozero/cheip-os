#!/bin/sh
# Build postmarketOS for the Galaxy Tab A 10.1 LTE (samsung-gtaxllte) with
# this folder's kernel and device packages: plain console, or Cheip OS.
# Runs in GitHub Actions (.github/workflows/gtaxllte.yml) or on any Linux PC.
#
# Inputs:
#   CHEIP_OUT       where to put the results (default: <repo>/out-gtaxllte)
#   PMOS_PASSWORD   password of the "user" account on the tablet
#   PMOS_SSH_KEYS   optional: glob of ssh public keys for "user" (Cheip OS
#                   runs dropbear with keys only, no password logins)
#   CHEIP_UI        console (default) or cheip: the Cheip OS shell, from
#                   <repo>/prebuilt/cheip-shell-aarch64 (build-shell.sh)
#
# Output in $CHEIP_OUT:
#   boot.img                  kernel + initramfs + DT image, for the BOOT partition
#   samsung-gtaxllte.img.zst  root filesystem image
#   SHA256SUMS
set -eu

DEVICE_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$DEVICE_DIR/../.." && pwd)"
CHEIP_OUT="${CHEIP_OUT:-$REPO_ROOT/out-gtaxllte}"
: "${PMOS_PASSWORD:?set PMOS_PASSWORD}"
PMB_VERSION="${PMB_VERSION:-3.13.0}"
CHEIP_UI="${CHEIP_UI:-console}"

export PATH="$HOME/.local/bin:$PATH"
if ! command -v pmbootstrap >/dev/null; then
	git clone --depth 1 --branch "$PMB_VERSION" \
		https://gitlab.postmarketos.org/postmarketOS/pmbootstrap.git "$HOME/pmbootstrap"
	mkdir -p "$HOME/.local/bin"
	ln -sf "$HOME/pmbootstrap/pmbootstrap.py" "$HOME/.local/bin/pmbootstrap"
fi

# Defaults everywhere; the device is set below, once its package is in pmaports
yes '' | pmbootstrap init >/dev/null
APORTS="$(pmbootstrap config aports)"

# pmbootstrap wants the folder named like the package: our kernel replaces
# pmaports' linux-postmarketos-exynos7870 folder
KDIR="$APORTS/device/testing/linux-postmarketos-exynos7870"
rm -rf "$APORTS/device/testing/device-samsung-gtaxllte" "$APORTS/device/testing/libcamera" "$APORTS/device/testing/mesa" "$KDIR"
cp -r "$DEVICE_DIR/pmaports/device-samsung-gtaxllte" "$APORTS/device/testing/"
# libcamera with the Exynos7870 camera patch, in place of pmaports' own
# temp/libcamera (same version, pkgrel 100 beats its binary package)
rm -rf "$APORTS/temp/libcamera"
cp -r "$DEVICE_DIR/pmaports/libcamera" "$APORTS/device/testing/"
# mesa with the panfrost BO cache cap (LineageOS), pkgrel 100 over Alpine's
cp -r "$DEVICE_DIR/pmaports/mesa" "$APORTS/device/testing/"
mkdir -p "$KDIR"
cp "$DEVICE_DIR/kernel/"* "$KDIR/"

pmbootstrap config device samsung-gtaxllte
pmbootstrap build --arch aarch64 libcamera
pmbootstrap build --arch aarch64 mesa
if [ "$CHEIP_UI" = cheip ]; then
	# The Cheip OS packages as the release builds them, with the aarch64 shell
	# cross-compiled beforehand (the APKBUILD installs prebuilt/cheip-shell-$CARCH)
	test -x "$REPO_ROOT/prebuilt/cheip-shell-aarch64" || { echo "run build-shell.sh first" >&2; exit 1; }
	VER="$(tr -d ' \n' < "$REPO_ROOT/RELEASE")"
	rm -rf "$APORTS/cheip"; mkdir -p "$APORTS/cheip"
	cp -r "$REPO_ROOT/packaging/cheip-shell" "$REPO_ROOT/packaging/postmarketos-ui-cheip" "$APORTS/cheip/"
	sed -i "s/^pkgver=.*/pkgver=$VER/" "$APORTS/cheip/cheip-shell/APKBUILD" "$APORTS/cheip/postmarketos-ui-cheip/APKBUILD"
	# --add-file takes the last --prefix before it plus the file's basename
	(cd "$REPO_ROOT" && git archive --format=tar.gz \
		--prefix="cheip-os-$VER/prebuilt/" --add-file=prebuilt/cheip-shell-aarch64 \
		--prefix="cheip-os-$VER/" -o "$APORTS/cheip/cheip-shell/cheip-os-$VER.tar.gz" HEAD)
	cp "$REPO_ROOT/keys/cheip-os.rsa.pub" "$APORTS/cheip/postmarketos-ui-cheip/"
	pmbootstrap checksum cheip-shell postmarketos-ui-cheip
	# The prebuilt shell can change while RELEASE (pkgver) stays the same:
	# without --force pmbootstrap would keep an older cheip-shell package
	pmbootstrap build --force --arch aarch64 cheip-shell
	pmbootstrap config ui cheip
else
	pmbootstrap config ui console
fi
pmbootstrap config hostname gtaxllte
if [ -n "${PMOS_SSH_KEYS:-}" ]; then
	pmbootstrap config ssh_keys True
	pmbootstrap config ssh_key_glob "$PMOS_SSH_KEYS"
fi
# openrc: its initramfs is far smaller than systemd's, and boot.img must fit BOOT
pmbootstrap config service_manager openrc

pmbootstrap install --password "$PMOS_PASSWORD"
pmbootstrap export /tmp/pmos-export

mkdir -p "$CHEIP_OUT"
cp -L /tmp/pmos-export/boot.img "$CHEIP_OUT/boot.img"

# The tablet's BOOT partition (mmcblk0p9) is 32 MiB: never ship a bigger boot.img
BOOT_MAX=33554432
BOOT_SIZE=$(stat -c %s "$CHEIP_OUT/boot.img")
echo "boot.img: $BOOT_SIZE bytes (BOOT partition: $BOOT_MAX)"
if [ "$BOOT_SIZE" -gt "$BOOT_MAX" ]; then
	echo "ERROR: boot.img is bigger than the BOOT partition" >&2
	exit 1
fi
zstd -19 -T0 -f -o "$CHEIP_OUT/samsung-gtaxllte.img.zst" /tmp/pmos-export/samsung-gtaxllte.img
cd "$CHEIP_OUT" && sha256sum boot.img samsung-gtaxllte.img.zst > SHA256SUMS
ls -l "$CHEIP_OUT"
