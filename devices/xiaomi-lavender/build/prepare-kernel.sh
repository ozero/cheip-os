#!/bin/sh
# Inject xiaomi-lavender kernel patches and kconfig additions into pmaports'
# linux-postmarketos-qcom-sdm660 before building with pmbootstrap.
# Usage: prepare-kernel.sh <pmaports-dir> <repo-dir>
set -eu
PMA="$1"; REPO="$2"; DEV="$REPO/devices/xiaomi-lavender"
KDIR=$(find "$PMA/device" -maxdepth 2 -type d -name linux-postmarketos-qcom-sdm660 | head -n 1)
[ -n "$KDIR" ] || { echo "prepare-kernel: linux-postmarketos-qcom-sdm660 not found in $PMA/device" >&2; exit 1; }

cp "$DEV"/kernel/*.patch "$KDIR/"
CFG="$KDIR/config-postmarketos-qcom-sdm660.aarch64"
if [ -f "$DEV/kernel/config-additions" ] && [ -f "$CFG" ]; then
	while IFS= read -r line; do
		case "$line" in ""|\#*) continue ;; esac
		key=${line%%=*}
		sed -i "/^# $key is not set$/d; /^$key=/d" "$CFG"
	done < "$DEV/kernel/config-additions"
	cat "$DEV/kernel/config-additions" >> "$CFG"
fi

A="$KDIR/APKBUILD"
sed -i '/pmb:kconfigcheck-community/d' "$A"
PATCHES=$(cd "$DEV/kernel" && ls *.patch | sed 's/^/\t/')
python3 - "$A" "$PATCHES" <<'PY'
import re, sys
a, patches = sys.argv[1], sys.argv[2]
t = open(a).read()
# Bump pkgrel by +1 so pmbootstrap prefers this locally patched build
t = re.sub(r'^pkgrel=(\d+)', lambda m: f"pkgrel={int(m.group(1)) + 1}", t, count=1, flags=re.M)
t = re.sub(r'(config-\$_flavor\.aarch64\n)', lambda m: m.group(1) + patches + "\n", t, count=1)
t = re.sub(r'sha512sums="[^"]*"', 'sha512sums=""', t, flags=re.S)
open(a, "w").write(t)
PY

pmbootstrap checksum linux-postmarketos-qcom-sdm660
echo "prepared: $KDIR"
grep -n -E '^pkgrel=|source=' "$A" | head -n 10
