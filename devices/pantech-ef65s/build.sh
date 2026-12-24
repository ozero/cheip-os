#!/bin/sh
# Build lk2nd-msm8974 for Pantech Sky A920S (pantech-ef65s).
set -eu
HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
OUT="${1:-$HERE/out}"
LK2ND_DIR="${LK2ND_DIR:-$HERE/lk2nd-src}"

if [ ! -d "$LK2ND_DIR/.git" ]; then
    git clone --depth 1 https://github.com/msm8916-mainline/lk2nd.git "$LK2ND_DIR"
    git -C "$LK2ND_DIR" apply "$HERE/lk2nd/0001-lk2nd-msm8974-pantech-ef65s.patch"
fi

make -C "$LK2ND_DIR" -j"$(nproc)" TOOLCHAIN_PREFIX=arm-none-eabi- \
    LK2ND_RAMOOPS_DEFAULT="always" lk2nd-msm8974

mkdir -p "$OUT"
cp "$LK2ND_DIR/build-lk2nd-msm8974/lk2nd.img" "$OUT/lk2nd-pantech-ef65s.img"
echo "Built $OUT/lk2nd-pantech-ef65s.img"
