#!/bin/sh
# Builds what the Redmi 9A needs besides the shared system: boot.img (kernel, device tree, uniLoader)
# and the GPU driver (mesa-gl.tar.gz, unpacked in /opt).
#
#   FW=<firmware dir> sh devices/xiaomi-dandelion/build.sh [output dir]
#
# Runs as root on aarch64 Alpine (a container is fine). FW holds files from your own phone, listed in the
# README under "Firmware": they are not ours to share, so without FW there is nothing to build here.
# JOBS (default: all cores) and WORK (sources, about 5 GB, default /tmp/dandelion) can be set.
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
if [ -z "${FW:-}" ]; then echo "xiaomi-dandelion: FW is not set, nothing built (see README, Firmware)"; exit 0; fi
FW=$(cd "$FW" && pwd); OUT=${1:-out}; mkdir -p "$OUT"; OUT=$(cd "$OUT" && pwd)
WORK=${WORK:-/tmp/dandelion}; JOBS=${JOBS:-$(nproc)}; mkdir -p "$WORK"

KERNEL=https://github.com/Linux-Mainline-on-MT6765/linux-mt6765
KERNEL_REV=00bf501d5d6c2ba18a177b35226c5b0a870431f6
LOADER=https://github.com/ivoszbg/uniLoader
LOADER_REV=b562da46f625979f91ef2cd30242d90721d0d185
MESA=https://github.com/Linux-Mainline-on-MT6765/mesa-pvr-ge8320
MESA_REV=36bb74ad963732c39ace439bbb9a6a7ad42ee4dd

for f in soc1_0_ram_bt_1_1_hdr.bin soc1_0_ram_wifi_1_1_hdr.bin soc1_0_ram_mcu_1_1_hdr.bin soc1_0_patch_mcu_1_1_hdr.bin \
	WIFI_RAM_CODE_soc1_0_1_1.bin rogue_22.87.104.18_v1.fw stock.dtb; do
	[ -s "$FW/$f" ] || { echo "missing: $FW/$f (see README, Firmware)" >&2; exit 1; }
done
apk add -q build-base bash bison flex bc perl python3 openssl-dev elfutils-dev linux-headers cpio git patch \
	android-tools busybox-static clang-dev llvm-dev libclc-dev spirv-llvm-translator-dev spirv-tools-dev glslang-dev \
	eudev-dev expat-dev libdrm-dev meson ninja py3-mako py3-packaging py3-yaml vulkan-loader-dev wayland-dev \
	wayland-protocols zlib-dev zstd-dev

# one commit, clean, then the patches in order
fetch() { # dir url rev patches...
	d=$1 u=$2 r=$3; shift 3
	[ -d "$d/.git" ] || { git init -q "$d"; git -C "$d" remote add origin "$u"; }
	git -C "$d" cat-file -e "$r^{commit}" 2>/dev/null || git -C "$d" fetch -q --depth 1 origin "$r"
	git -C "$d" checkout -q -f "$r"; git -C "$d" clean -qfdx
	for p in "$@"; do echo "  $(basename "$p")"; git -C "$d" apply "$p"; done
}

echo "== kernel"
fetch "$WORK/linux" "$KERNEL" "$KERNEL_REV" "$HERE"/kernel/0*.patch
cd "$WORK/linux"
mkdir -p firmware/wifi firmware/powervr
cp "$FW"/soc1_0_ram_*.bin firmware/
cp "$FW"/WIFI_RAM_CODE_soc1_0_1_1.bin "$FW"/soc1_0_patch_mcu_1_1_hdr.bin firmware/wifi/
cp "$FW"/rogue_22.87.104.18_v1.fw firmware/powervr/
cp "$HERE"/kernel/config-xiaomi-dandelion.aarch64 .config
make -s ARCH=arm64 olddefconfig
make -s -j"$JOBS" ARCH=arm64 Image mediatek/mt6762g-xiaomi-dandelion.dtb

echo "== initramfs"
R=$WORK/initramfs; mkdir -p "$R/bin" "$R/proc" "$R/sys" "$R/dev"
cp /bin/busybox.static "$R/bin/busybox"; cp "$HERE/boot/init" "$R/init"; chmod 755 "$R/init" "$R/bin/busybox"
(cd "$R" && find . | cpio -o -H newc -R 0:0 2>/dev/null | gzip -9) > "$WORK/initramfs.cpio.gz"

echo "== uniLoader, boot.img"
fetch "$WORK/uniLoader" "$LOADER" "$LOADER_REV"
cd "$WORK/uniLoader"
cp "$WORK/linux/arch/arm64/boot/Image" blob/Image
cp "$WORK/linux/arch/arm64/boot/dts/mediatek/mt6762g-xiaomi-dandelion.dtb" blob/dtb
cp "$WORK/initramfs.cpio.gz" blob/ramdisk
cp "$HERE/kernel/uniloader.config" .config
make -s -j"$JOBS" ARCH=aarch64
mkbootimg --header_version 2 --os_version 11.0.0 --os_patch_level 2022-07 --pagesize 2048 --base 0x40000000 \
	--kernel uniLoader.gz --kernel_offset 0x00080000 --ramdisk "$WORK/initramfs.cpio.gz" --ramdisk_offset 0x11b00000 \
	--dtb "$FW/stock.dtb" --dtb_offset 0x07880000 --tags_offset 0x07880000 --cmdline "bootopt=64S3,32N2,64N2" \
	-o "$OUT/boot.img"

echo "== GPU driver"
fetch "$WORK/mesa" "$MESA" "$MESA_REV" "$HERE"/mesa/0*.patch
B=$WORK/mesa-build	# not inside the sources: meson refuses that here
meson setup $([ -f "$B/build.ninja" ] && echo --reconfigure) "$B" "$WORK/mesa" --prefix=/opt/mesa-gl --libdir=lib --buildtype=release -Dgallium-drivers=powervr -Dvulkan-drivers= \
	-Dplatforms=wayland -Degl=enabled -Dgbm=enabled -Dgles1=disabled -Dgles2=enabled -Dopengl=true -Dglvnd=disabled \
	-Dglx=disabled -Dvalgrind=disabled -Dlibunwind=disabled -Dbuild-tests=false -Dllvm=enabled -Dshared-llvm=enabled >/dev/null
ninja -C "$B" -j"$JOBS" >/dev/null
D=$WORK/mesa-out; DESTDIR="$D" ninja -C "$B" install >/dev/null
find "$D" -name '*.so*' -type f -exec strip --strip-unneeded {} +
tar czf "$OUT/mesa-gl.tar.gz" -C "$D/opt" mesa-gl

ls -l "$OUT"
