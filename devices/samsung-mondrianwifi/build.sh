#!/bin/sh
# Build lk2nd-msm8974 for the Galaxy Tab Pro 8.4 Wi-Fi (samsung-mondrianwifi).
# Needs an arm-none-eabi toolchain. The packages: see build/prepare-aports.sh.
set -eu
HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
OUT="${1:-$HERE/out}"
LK2ND_DIR="${LK2ND_DIR:-$HERE/lk2nd-src}"
# the lk2nd commit the patches were made on
LK2ND_REV=b1a546b4

if [ ! -d "$LK2ND_DIR/.git" ]; then
	git clone https://github.com/msm8916-mainline/lk2nd.git "$LK2ND_DIR"
	git -C "$LK2ND_DIR" checkout -q "$LK2ND_REV"
	for p in "$HERE"/lk2nd/*.patch; do git -C "$LK2ND_DIR" apply "$p"; done
fi
make -C "$LK2ND_DIR" -j"$(nproc)" TOOLCHAIN_PREFIX=arm-none-eabi- lk2nd-msm8974
mkdir -p "$OUT"
cp "$LK2ND_DIR/build-lk2nd-msm8974/lk2nd.img" "$OUT/lk2nd-samsung-mondrianwifi.img"
echo "Built $OUT/lk2nd-samsung-mondrianwifi.img"
