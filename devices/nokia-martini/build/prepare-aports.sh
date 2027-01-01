#!/bin/sh
# Copy the Lumia 930 kernel package (patches, config, DTS) into pmaports.
set -eu
APORTS="$1"
REPO="$2"
DEVDIR="$REPO/devices/nokia-martini"

rm -rf "$APORTS/device/testing/linux-postmarketos-qcom-msm8974"
mkdir -p "$APORTS/device/testing/linux-postmarketos-qcom-msm8974"
cp -r "$DEVDIR/kernel/." "$APORTS/device/testing/linux-postmarketos-qcom-msm8974/"
