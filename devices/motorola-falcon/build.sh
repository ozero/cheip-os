#!/bin/sh
# Build what the Motorola Moto G 1st Gen (XT1032, motorola-falcon, MSM8226)
# needs besides the shared system. Called by the release device matrix.
#
# Inputs:
#   CHEIP_OUT          directory to write artifacts into. Defaults to
#                      <repo root>/boot-msm8226-falcon/ when unset.
#   TOOLCHAIN_PREFIX   ARM toolchain prefix. Defaults to arm-none-eabi-.
#
# Expects gcc-arm-none-eabi, device-tree-compiler and git on PATH.
#
# Output:
#   $CHEIP_OUT/lk2nd-msm8226-falcon.img  second-stage bootloader, flashed to
#                                        the boot partition (install.json)
#   $CHEIP_OUT/kernel/                   0020-0023 patches + config-additions
#                                        for linux-postmarketos-qcom-msm8226
#   $CHEIP_OUT/rootfs/                   files laid over the root filesystem:
#                                        overlay/ (local.d start script,
#                                        modprobe.d, cheip-session) and the
#                                        ALSA UCM files for the "Moto G" card
#
# Notes:
#   - The phone has no microSD slot: lk2nd boots pmOS_boot + pmOS_root from
#     userdata, so lk/cheip-sd.patch (microSD boot) is not applied.
#   - Upstream msm8916-mainline/lk2nd already carries the msm8226 target and
#     detects motorola,falcon; no out-of-tree fork needed.
set -eu

DEVICE_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$DEVICE_DIR/../.." && pwd)"
CHEIP_OUT="${CHEIP_OUT:-$REPO_ROOT/boot-msm8226-falcon}"
TOOLCHAIN_PREFIX="${TOOLCHAIN_PREFIX:-arm-none-eabi-}"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# 1. Bootloader
git clone --depth 1 https://github.com/msm8916-mainline/lk2nd "$WORK/lk2nd"
cd "$WORK/lk2nd"
make TOOLCHAIN_PREFIX="$TOOLCHAIN_PREFIX" lk2nd-msm8226 -j"$(nproc)"

mkdir -p "$CHEIP_OUT"
cp build-lk2nd-msm8226/lk2nd.img "$CHEIP_OUT/lk2nd-msm8226-falcon.img"

# 2. Kernel patches and config fragment
mkdir -p "$CHEIP_OUT/kernel"
for p in 0020-falcon-touch.patch \
         0021-falcon-wcnss.patch \
         0022-falcon-wled-backlight.patch \
         0023-falcon-audio.patch \
         config-additions; do
    cp "$DEVICE_DIR/kernel/$p" "$CHEIP_OUT/kernel/"
done

# 3. Root filesystem overlay
ROOTFS="$CHEIP_OUT/rootfs"
mkdir -p "$ROOTFS"
cp -R "$DEVICE_DIR/overlay/." "$ROOTFS/"
chmod 0755 "$ROOTFS/etc/local.d/10-falcon-wifi-audio.start" \
           "$ROOTFS/usr/libexec/cheip/cheip-session"

# 4. ALSA UCM for the "Moto G" sound card (paths as on the running phone):
#    /usr/share/alsa/ucm2/conf.d/apq8096/Moto G.conf  -> File "/MotoG/HiFi.conf"
#    /usr/share/alsa/ucm2/MotoG/HiFi.conf
UCM2="$ROOTFS/usr/share/alsa/ucm2"
mkdir -p "$UCM2/conf.d/apq8096" "$UCM2/MotoG"
cp "$DEVICE_DIR/ucm/Moto G.conf" "$UCM2/conf.d/apq8096/"
cp "$DEVICE_DIR/ucm/MotoG/HiFi.conf" "$UCM2/MotoG/"
