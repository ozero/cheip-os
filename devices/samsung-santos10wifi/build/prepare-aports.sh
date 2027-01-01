#!/bin/sh
# Galaxy Tab 3 10.1 Wi-Fi: fix the archived postmarketOS kernel package so
# it builds again. Run by the Port images workflow, or by hand:
#   sh devices/samsung-santos10wifi/build/prepare-aports.sh "$(pmbootstrap config aports)" "$PWD"
# (postmarketos-ui-cheip must already be in pmaports, under cheip/)
#
# - The kernel source repo of the pmOS port (github.com/dpdudek) is gone.
#   The same commit is in github.com/santos10-dev; its tarball has the same
#   sha512 as the one in the APKBUILD.
# - The patches in ../kernel are added to the kernel package (GCC 15).
set -e
A=$1
REPO=${2:-$(cd "$(dirname "$0")/../../.." && pwd)}
K=$(dirname "$(ls "$A"/device/*/linux-samsung-santos10wifi/APKBUILD | head -n 1)")
[ -d "$K" ] || { echo "linux-samsung-santos10wifi not found in $A" >&2; exit 1; }

# The checksums below make pmbootstrap's native chroot, for the channel of
# the device and UI set at that moment: they are set first, or a fresh
# pmbootstrap makes it for systemd-edge and later refuses it on edge
pmbootstrap config device samsung-santos10wifi
pmbootstrap config ui cheip

sed -i 's#https://github.com/dpdudek/#https://github.com/santos10-dev/#' "$K/APKBUILD"

for p in "$REPO"/devices/samsung-santos10wifi/kernel/*.patch; do
	n=$(basename "$p")
	cp "$p" "$K/$n"
	grep -q "^	$n$" "$K/APKBUILD" || sed -i "/^	kernel-use-the-gnu89-standard-explicitly.patch$/a \\	$n" "$K/APKBUILD"
done

pmbootstrap checksum linux-samsung-santos10wifi
grep -n "patch" "$K/APKBUILD" | head -20

# The 3.4 kernel unpacks gzip and lzma initramfs only (RD_GZIP, RD_LZMA),
# while mkinitfs now defaults to zstd: the tablet reboots in a loop at the logo
DI=$(dirname "$(ls "$A"/device/*/device-samsung-santos10wifi/deviceinfo | head -n 1)")
# (pkgrel goes up too: otherwise pmbootstrap keeps a package built before)
if ! grep -q 'cheip: kernel 3.4' "$DI/deviceinfo"; then
	sed -i '/^deviceinfo_initfs_compression=/d' "$DI/deviceinfo"
	printf '\n# cheip: kernel 3.4 unpacks no zstd initramfs\ndeviceinfo_initfs_compression="gzip"\n' >> "$DI/deviceinfo"
	r=$(sed -n 's/^pkgrel=//p' "$DI/APKBUILD")
	sed -i "s/^pkgrel=.*/pkgrel=$((r + 100))/" "$DI/APKBUILD"
fi
pmbootstrap checksum device-samsung-santos10wifi
grep -n "initfs_compression" "$DI/deviceinfo"

# The initramfs, on kernel 3.x only (no other device is touched):
# - losetup --direct-io=on oopses in the loop thread (get_user_pages_fast):
#   the root never mounts and the tablet sits at the logo
# - resize_root_partition: parted resizepart on the loop device hangs; the
#   device package grows the filesystem online instead
I="$A/main/postmarketos-initramfs"
if ! grep -q 'cheip: kernel 3.x' "$I/init_functions.sh"; then
	sed -i '/^\tlocal losetup_args="--show -Pf --direct-io=on"$/a \
\t# cheip: kernel 3.x oopses with direct I/O on a loop device\
\tcase "$(uname -r)" in [0-3].*) losetup_args="--show -Pf" ;; esac' "$I/init_functions.sh"
	sed -i '/^resize_root_partition() {$/a \
\t# cheip: kernel 3.x: parted resizepart hangs on the loop device\
\tcase "$(uname -r)" in [0-3].*) echo "Resize root partition: skipped (kernel $(uname -r))"; return ;; esac' "$I/init_functions_2nd.sh"
	r=$(sed -n 's/^pkgrel=//p' "$I/APKBUILD")
	sed -i "s/^pkgrel=.*/pkgrel=$((r + 100))/" "$I/APKBUILD"
fi
grep -c 'cheip: kernel 3.x' "$I/init_functions.sh" "$I/init_functions_2nd.sh"
pmbootstrap checksum postmarketos-initramfs
