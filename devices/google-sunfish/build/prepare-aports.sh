#!/bin/sh
# Prepares the Pixel 4a packages inside a pmaports clone.
#   prepare-aports.sh <pmaports-dir> <repo-dir>
# - linux-postmarketos-qcom-sm7150: our patches appended, pkgrel raised.
#   The Pixel 4a runs the generic qcom-sm7150 device package, which depends on
#   this kernel by name, so it is patched in place instead of renamed.
# - cheip-device-google-sunfish: copied from pkg/.
# Nothing here contains vendor files.
set -eu
PMA="$1"; REPO="$2"; DEV="$REPO/devices/google-sunfish"
K="$PMA/device/community/linux-postmarketos-qcom-sm7150"
A="$K/APKBUILD"; CFG="$K/config-postmarketos-qcom-sm7150.aarch64"

cp "$DEV"/kernel/*.patch "$K/"
while IFS= read -r line; do
	[ -n "$line" ] || continue
	key=${line%%=*}
	sed -i "/^$key=/d; /^# $key is not set/d" "$CFG"
	echo "$line" >> "$CFG"
done < "$DEV/kernel/config-additions"

PATCHES=$(cd "$K" && ls [0-9][0-9][0-9][0-9]-*.patch | sed 's/^/\t/')
python3 - "$A" "$PATCHES" <<'PY'
import re, sys
a, patches = sys.argv[1], sys.argv[2]
t = open(a).read()
t = re.sub(r'^pkgrel=(\d+)', lambda m: 'pkgrel=%d' % (int(m.group(1)) + 100), t, count=1, flags=re.M)
t = re.sub(r'(source="[^"]*?)(\n")', lambda m: m.group(1) + "\n" + patches + m.group(2), t, count=1, flags=re.S)
t = re.sub(r'sha512sums="[^"]*"', 'sha512sums=""', t, flags=re.S)
open(a, "w").write(t)
PY
rm -rf "$PMA/cheip/cheip-device-google-sunfish"
mkdir -p "$PMA/cheip/cheip-device-google-sunfish"
cp "$DEV"/pkg/* "$PMA/cheip/cheip-device-google-sunfish/"
echo "prepared: $K"; grep -n -A3 '^source=' "$A"
