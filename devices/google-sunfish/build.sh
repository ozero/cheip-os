#!/bin/sh
# Builds what the Pixel 4a needs besides the shared system: the postmarketOS
# qcom-sm7150 kernel with the patches in kernel/ (touchscreen driver, Google
# modemsmem) and the device package in pkg/.
#   build.sh <pmaports-dir> <repo-dir>
# pmbootstrap must be installed and initialised (device qcom-sm7150).
# Contains no vendor files.
set -eu
sh "$2/devices/google-sunfish/build/prepare-aports.sh" "$1" "$2"
pmbootstrap config device qcom-sm7150
pmbootstrap checksum linux-postmarketos-qcom-sm7150 cheip-device-google-sunfish
pmbootstrap -y build --arch aarch64 linux-postmarketos-qcom-sm7150 cheip-device-google-sunfish
