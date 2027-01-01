#!/bin/sh
# Copy this device's packages into a pmaports checkout, for pmbootstrap.
#   prepare-aports.sh PMAPORTS CHEIP_OS_REPO
set -eu
T="$1/device/testing"; D="$2/devices/samsung-mondrianwifi"
put() { rm -rf "${T:?}/$2"; mkdir -p "$T/$2"; cp -r "$D/$1/." "$T/$2/"; }
put kernel linux-postmarketos-qcom-msm8974
put device-samsung-mondrianwifi device-samsung-mondrianwifi
put firmware-samsung-mondrianwifi firmware-samsung-mondrianwifi
put mesa mesa
put pkg cheip-device-samsung-mondrianwifi
for f in WCNSS_qcom_wlan_nv.bin a330_pm4.fw a330_pfp.fw; do
	[ -e "$T/firmware-samsung-mondrianwifi/$f" ] || echo "missing: firmware-samsung-mondrianwifi/$f (take it from your own tablet, see README.md)" >&2
done
