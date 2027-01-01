#!/bin/sh
# usage: extract.sh MBN_DIR VENDOR_IMG OUT.tar.gz
# MBN_DIR: adsp/cdsp/slpi/modem/ipa_fws/a660_zap/vpu20_4v .mbn made from the
# stock BL and CP tars by linux-zflip3's tools/extract-qcom-firmware.sh.
# VENDOR_IMG: the raw vendor partition out of the stock super.img.
set -eu
mbn=$1; img=$2; out=$3
w=$(mktemp -d); trap 'rm -rf "$w"' EXIT
fw=$w/usr/lib/firmware/qcom/sm8350/Samsung/b2q; ci=$w/usr/lib/firmware/cirrus
t=$w/usr/share/qcom/sm8350/Samsung/b2q
mkdir -p "$fw" "$ci" "$t/dsp/sdsp" "$t/sensors/config"
for f in adsp cdsp slpi modem ipa_fws a660_zap vpu20_4v; do cp "$mbn/$f.mbn" "$fw/"; done
dump() { debugfs -R "dump $1 $2" "$img" >/dev/null 2>&1; [ -s "$2" ] || { echo "missing in vendor: $1" >&2; exit 1; }; }
for p in bot:speaker rcv:earpiece; do for e in wmfw bin; do
	dump "/firmware/cs35l40-${p%%:*}-dsp1-spk-prot.$e" "$ci/cs35l41-dsp1-spk-prot-samsung-b2q-${p#*:}.$e"
done; done
for f in $(debugfs -R "ls -p /etc/sensors/config" "$img" 2>/dev/null | awk -F/ '$3 ~ /^100/ {print $6}' | grep '\.json$'); do
	dump "/etc/sensors/config/$f" "$t/sensors/config/$f"
done
dump /etc/sensors/sns_reg_config "$t/sensors/sns_reg.conf"
for f in lib/rfsa/adsp/libsns_device_mode_skel.so lib/rfsa/adsp/libsns_low_lat_stream_skel.so lib/libsns_registry_skel.so; do
	dump "/$f" "$t/dsp/sdsp/${f##*/}"
done
find "$w" -type d -exec chmod 755 {} +; find "$w" -type f -exec chmod 644 {} +
tar -C "$w" --owner=0 --group=0 -czf "$out" usr
