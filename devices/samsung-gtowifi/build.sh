#!/bin/sh
# Builds the gtowifi kernel and device package with pmbootstrap.
# The Port images workflow runs it with the aports folder as the first
# argument; run by hand, it only needs `pmbootstrap init` done once.
set -e
D=$(dirname "$(readlink -f "$0")")
APORTS=${1:-$(pmbootstrap config aports)}

# upstream archived the first sm-t290 port with these package names; one
# name per folder is a pmbootstrap rule (details in build/prepare-aports.sh)
sh "$D/build/prepare-aports.sh" "$APORTS"
mkdir -p "$APORTS/device/testing"
# the device package is also copied by the workflow (devices/$DEV/device-*);
# doing it here keeps `sh devices/samsung-gtowifi/build.sh` working alone
rm -rf "$APORTS/device/testing/device-samsung-gtowifi" \
	"$APORTS/device/testing/linux-samsung-gtowifi"
cp -r "$D/device-samsung-gtowifi" "$APORTS/device/testing/"
# the kernel package is the device's own folder: the branch it builds from
# carries every gtowifi board patch, there is no upstream package to sit on
cp -r "$D/kernel" "$APORTS/device/testing/linux-samsung-gtowifi"

pmbootstrap checksum linux-samsung-gtowifi device-samsung-gtowifi
pmbootstrap build --arch aarch64 linux-samsung-gtowifi device-samsung-gtowifi
