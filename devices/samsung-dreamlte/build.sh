#!/bin/sh
# Builds everything Cheip OS needs on the Galaxy S8 (SM-G950F, dreamlte):
#
#   boot.img        kernel + initramfs for the BOOT partition
#   recovery.img    a small rescue system for the RECOVERY partition
#   rootfs.tar.gz   the system: Alpine/postmarketOS, Cheip OS, this folder's overlay
#   SHA256SUMS
#
#   sh devices/samsung-dreamlte/build.sh [output dir, default out]
#
# Runs as root on aarch64 Alpine; a container is enough (no loop devices, no
# mounts). With Docker, from the top of the repository:
#
#   docker run --rm --platform linux/arm64 -v "$PWD:/src" -v s8-work:/work -e WORK=/work \
#       alpine:latest sh /src/devices/samsung-dreamlte/build.sh /src/out
#
# Nothing of a particular phone is needed or put in: sources and packages are
# downloaded, the chip firmware the phone copies from its own SYSTEM partition at
# the first start. LOCAL=<dir> adds files of your own to an image for yourself:
#   authorized_keys    your ssh public key (without it there is no ssh login)
#   *.nmconnection     Wi-Fi networks
#   cheip-skia/        a shell built with Skia (README, "GPU")
# JOBS (default: up to 8), WORK (sources and build, about 6 GB, default /tmp/dreamlte),
# CHANNEL (stable or test) and STAGE (all, kernel, rootfs) can be set.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
if [ -n "${LOCAL:-}" ]; then LOCAL=$(cd "$LOCAL" && pwd); else LOCAL=/nonexistent; fi
OUT=${1:-out}; mkdir -p "$OUT"; OUT=$(cd "$OUT" && pwd)
WORK=${WORK:-/tmp/dreamlte}; mkdir -p "$WORK"; WORK=$(cd "$WORK" && pwd)
N=$(nproc); [ "$N" -le 8 ] || N=8; JOBS=${JOBS:-$N}; STAGE=${STAGE:-all}
REPO=$(cd "$HERE/../.." && pwd)

LINUX=https://github.com/torvalds/linux
LINUX_REV=v7.4
# the S8+ port this one grew from: S-Boot shim, boot image tools (GPL-2.0)
S8PLUS=https://github.com/proshiv85-byte/exynos8895-mainline
S8PLUS_REV=8271a112ef9ea9913688bdcef0a5f76a4f5ab1d1

[ "$(uname -m)" = aarch64 ] && [ -f /etc/alpine-release ] || { echo "run this on aarch64 Alpine (a container is fine)" >&2; exit 1; }

apk add -q bash build-base bison flex bc perl python3 openssl-dev elfutils-dev linux-headers cpio dtc git \
	findutils kmod busybox-static busybox-extras dropbear e2fsprogs

fetch() { # dir url rev
	[ -d "$1/.git" ] || { git init -q "$1"; git -C "$1" remote add origin "$2"; }
	git config --global --get-all safe.directory | grep -qxF "$1" || git config --global --add safe.directory "$1"
	git -C "$1" rev-parse -q --verify "$3^{commit}" >/dev/null || case $3 in
		v*) git -C "$1" fetch -q --depth 1 origin "refs/tags/$3:refs/tags/$3" ;;
		*) git -C "$1" fetch -q --depth 1 origin "$3" ;;
	esac
}

# programs and the libraries they need, into an initramfs
with_libs() { # root program...
	r=$1; shift
	for b in "$@"; do
		p=$(command -v "$b"); cp -L "$p" "$r/bin/${p##*/}"
		ldd "$p" 2>/dev/null | grep -oE '/[^ ]+' | sort -u | while read -r l; do
			mkdir -p "$r${l%/*}"; cp -L "$l" "$r$l"
		done
	done
}

initramfs() { # boot|recovery
	r=$(mktemp -d "$WORK/initramfs.XXXXXX")
	mkdir -p "$r/bin" "$r/dev" "$r/proc" "$r/sys" "$r/tmp" "$r/mnt" "$r/etc" "$r/lib" "$r/usr"
	chmod 755 "$r"; mknod "$r/dev/console" c 5 1; mknod "$r/dev/kmsg" c 1 11
	cp /bin/busybox.static "$r/bin/busybox"; cp "$WORK/devmem" "$WORK/rbt" "$r/bin/"
	with_libs "$r" e2fsck
	echo "$1" > "$r/etc/s8-slot"
	if [ "$1" = recovery ]; then
		cp "$HERE/boot/recovery-init" "$r/init"
		cp "$HERE/boot/mount-system" "$HERE/boot/dhcp-script" "$r/bin/"
		with_libs "$r" busybox-extras dropbear
		echo "root:x:0:0:root:/root:/bin/sh" > "$r/etc/passwd"; echo /bin/sh > "$r/etc/shells"
		mkdir -p "$r/root/.ssh"; chmod 700 "$r/root" "$r/root/.ssh"
		[ ! -f "$LOCAL/authorized_keys" ] || install -m600 "$LOCAL/authorized_keys" "$r/root/.ssh/"
		[ ! -f "$LOCAL/recovery_hostkey" ] || install -m600 "$LOCAL/recovery_hostkey" "$r/etc/hostkey"
		chmod 755 "$r/bin/mount-system" "$r/bin/dhcp-script"
	else
		cp "$HERE/boot/init" "$r/init"
	fi
	chmod 755 "$r/init"
	(cd "$r" && find . | sort | cpio -o -H newc -R 0:0 2>/dev/null) > "$WORK/initramfs.cpio"
	rm -rf "${r:?}"
}

if [ "$STAGE" != rootfs ]; then
	echo "== kernel sources"
	fetch "$WORK/linux" "$LINUX" "$LINUX_REV"
	fetch "$WORK/s8plus" "$S8PLUS" "$S8PLUS_REV"
	git -C "$WORK/s8plus" checkout -q -f "$S8PLUS_REV"
	# the tree the patches make, computed in an index of its own: when it is
	# already checked out nothing is written, and make rebuilds only changes
	export GIT_INDEX_FILE="$WORK/index"
	git -C "$WORK/linux" read-tree "$LINUX_REV"
	for p in "$HERE"/kernel/0*.patch; do
		git -C "$WORK/linux" apply --cached --whitespace=nowarn "$p" || { echo "does not apply: ${p##*/}" >&2; exit 1; }
	done
	TREE=$(git -C "$WORK/linux" write-tree); unset GIT_INDEX_FILE; rm -f "$WORK/index"
	if [ "$(git -C "$WORK/linux" rev-parse -q --verify 'HEAD^{tree}' 2>/dev/null)" != "$TREE" ] ||
	   ! git -C "$WORK/linux" diff --quiet HEAD; then
		C=$(echo "v7.4 + samsung-dreamlte" | git -C "$WORK/linux" -c user.name=build -c user.email=build@localhost commit-tree "$TREE" -p "$LINUX_REV^{commit}")
		git -C "$WORK/linux" checkout -q -f --detach "$C"
	fi

	echo "== kernel"
	B=$WORK/build; mkdir -p "$B"
	M="make -s -C $WORK/linux O=$B ARCH=arm64 LOCALVERSION= -j$JOBS"
	gcc -Os -static -nostdlib -fno-stack-protector -o "$WORK/rbt" "$WORK/s8plus/tools/rbt.c"
	gcc -O2 -static -o "$WORK/devmem" "$WORK/s8plus/tools/devmem.c"
	python3 "$HERE/boot/mkdtbh.py" "$WORK/dt.img"
	{ cat "$HERE/kernel/config-samsung-dreamlte.aarch64"; echo "CONFIG_INITRAMFS_SOURCE=\"$WORK/initramfs.cpio\""; } > "$WORK/config"
	for slot in boot recovery; do
		initramfs $slot
		[ -s "$B/.config" ] && cmp -s "$WORK/config" "$B/.config.in" || { cp "$WORK/config" "$B/.config"; $M olddefconfig; cp "$WORK/config" "$B/.config.in"; }
		$M Image exynos/exynos8895-dreamlte.dtb
		make -s -C "$WORK/s8plus/shim" clean
		make -s -C "$WORK/s8plus/shim" CROSS_COMPILE= IMAGE="$B/arch/arm64/boot/Image" \
			DTB="$B/arch/arm64/boot/dts/exynos/exynos8895-dreamlte.dtb" DEV_RECOVERY=0 LZ4=0
		# the partitions are 40 MiB (BOOT) and 46 MiB (RECOVERY)
		if [ $slot = boot ]; then max=41943040; else max=48234496; fi
		python3 "$WORK/s8plus/tools/mkbootimg.py" --kernel "$WORK/s8plus/shim/shim.bin" --dt "$WORK/dt.img" --max $max -o "$OUT/$slot.img" >/dev/null
	done

	echo "== modules"
	$M modules
	MR=$(mktemp -d "$WORK/modroot.XXXXXX"); chmod 755 "$MR"
	$M INSTALL_MOD_PATH="$MR/usr" INSTALL_MOD_STRIP=1 modules_install >/dev/null
	mkdir -p "$WORK/s8_dvfs"; cp "$HERE"/kernel/s8_dvfs/* "$WORK/s8_dvfs/"
	make -s -C "$B" M="$WORK/s8_dvfs" ARCH=arm64 modules
	KV=$(ls "$MR/usr/lib/modules"); mkdir -p "$MR/usr/lib/modules/$KV/extra"
	cp "$WORK/s8_dvfs/s8_dvfs.ko" "$MR/usr/lib/modules/$KV/extra/"
	rm -f "$MR/usr/lib/modules/$KV/build" "$MR/usr/lib/modules/$KV/source"
	depmod -b "$MR/usr" "$KV"; tar -C "$MR" -czf "$WORK/modules.tgz" usr
	rm -rf "${MR:?}"
fi

if [ "$STAGE" != kernel ]; then
	WORK="$WORK" LOCAL="$LOCAL" REPO="$REPO" sh "$HERE/rootfs.sh" "$WORK/modules.tgz" "$OUT/rootfs.tar.gz"
fi
cd "$OUT"; sha256sum $(ls | grep -xE 'boot.img|recovery.img|rootfs.tar.gz') > SHA256SUMS
ls -l "$OUT"; cat SHA256SUMS
