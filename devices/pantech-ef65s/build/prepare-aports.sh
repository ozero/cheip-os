#!/bin/sh
set -eu
APORTS="$1"
REPO="$2"
DEVDIR="$REPO/devices/pantech-ef65s"

rm -rf "$APORTS/device/testing/linux-postmarketos-qcom-msm8974"
mkdir -p "$APORTS/device/testing/linux-postmarketos-qcom-msm8974"
cp -r "$DEVDIR/kernel/." "$APORTS/device/testing/linux-postmarketos-qcom-msm8974/"
