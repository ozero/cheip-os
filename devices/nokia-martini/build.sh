#!/bin/sh
# Build the BootShim-compatible lk1st bootloader for the Nokia Lumia 930
# (martini) with the Cheip OS patches (extlinux from eMMC + GPT + vol-down
# hold window).
#
# Usage: ./build.sh [OUT_DIR]
# Needs: git, gcc-arm-none-eabi, device-tree-compiler, make, curl.
set -eu
HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
OUT="${1:-$HERE/out}"
LK2ND_DIR="${LK2ND_DIR:-$HERE/lk2nd-src}"
LK2ND_COMMIT=5650648ab40ed3cee0548c301917560f5e1b298b
BOOTSHIM_URL=https://github.com/imbushuo/boot-shim/releases/download/elf-loader-pre3/BootShim.efi
BOOTSHIM_SHA256=21fc9efd2090ece34fe681a513cc87f3590265100412b214128b5a12b3cc4981

if [ ! -d "$LK2ND_DIR/.git" ]; then
	git clone --depth 1 -b martini https://github.com/lumia-msm8974/lk2nd.git "$LK2ND_DIR"
fi
git -C "$LK2ND_DIR" checkout -q "$LK2ND_COMMIT" 2>/dev/null || true

for p in "$HERE"/lk2nd/0*.patch; do
	if ! git -C "$LK2ND_DIR" apply --reverse --check "$p" 2>/dev/null; then
		git -C "$LK2ND_DIR" apply "$p"
	fi
done

# The martini branch already links lk1st at 0x7cc00000 for BootShim and has
# ABOOT_FORCE_*_ADDR raised above the UEFI framebuffer (0x00400000).
make -C "$LK2ND_DIR" -j"${JOBS:-$(nproc)}" TOOLCHAIN_PREFIX=arm-none-eabi- \
	DEBUG=1 DEBUG_FBCON=1 ENABLE_DISPLAY=1 \
	LK2ND_BUNDLE_DTB=msm8974-nokia-martini.dtb \
	LK2ND_DISPLAY=cont-splash \
	lk1st-msm8974

mkdir -p "$OUT"
# BootShim accepts only the ELF (lk_s.elf), not the flat emmc_appsboot.mbn:
# it checks ELF32/ARM/ET_EXEC and jumps to e_entry (0x7cc00000).
cp "$LK2ND_DIR/build-lk1st-msm8974/lk_s.elf" "$OUT/emmc_appsboot.mbn"

if [ ! -s "$OUT/BootShim.efi" ]; then
	curl -fsSL -o "$OUT/BootShim.efi" "$BOOTSHIM_URL"
fi
echo "$BOOTSHIM_SHA256  $OUT/BootShim.efi" | sha256sum -c --quiet -

readelf -h "$OUT/emmc_appsboot.mbn" | grep -q 'Entry point address: *0x7cc00000' || {
	echo "error: lk1st entry point is not 0x7cc00000" >&2
	exit 1
}
echo "Built $OUT/emmc_appsboot.mbn (ELF entry 0x7cc00000) and $OUT/BootShim.efi"
