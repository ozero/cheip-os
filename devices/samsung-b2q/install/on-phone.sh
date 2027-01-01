#!/bin/sh
# Runs ON THE PHONE, in linux-zflip3's installer (telnet 172.16.42.1), as root;
# install.py sends it there. Replaces everything on userdata with Cheip OS and
# writes its boot image to recovery. super is not touched. Partitions with the
# phone's identity (efs, sec_efs, modemst*, fsg, persist, param) and the
# bootloaders are never opened for writing.
#
#   phone: on-phone.sh IMAGE_SHA256 IMAGE_BYTES BOOT_SHA256 BOOT_BYTES [--yes-wipe]
#   host:  feed boot.img, then the raw image, each to 172.16.42.1:5556
#
# Without --yes-wipe it only checks and prints.
set -eu
ISUM=$1; ILEN=$2; BSUM=$3; BLEN=$4; GO=${5:-}
PORT=5556
part() {
	for u in /sys/class/block/*/uevent; do
		grep -qx "PARTNAME=$1" "$u" 2>/dev/null && { echo "/dev/$(basename "$(dirname "$u")")"; return 0; }
	done
	echo "no partition $1" >&2; exit 1
}
size() { echo $(($(cat "/sys/class/block/${1#/dev/}/size") * 512)); }
U=$(part userdata); R=$(part recovery)
echo "userdata=$U ($(size "$U")) recovery=$R ($(size "$R"))"
[ "$(size "$R")" = 100663296 ] || { echo "recovery has an unexpected size"; exit 1; }
[ "$ILEN" -lt "$(size "$U")" ] && [ "$BLEN" -le "$(size "$R")" ] || { echo "an image does not fit"; exit 1; }
if grep -qE "^($U|/dev/loop[0-9]+) " /proc/mounts; then echo "userdata is in use, unmount it first"; exit 1; fi
[ "$GO" = --yes-wipe ] || { echo "dry run: nothing written"; exit 0; }

sum() { dd if="$1" bs=4096 count=$((($2 + 4095) / 4096)) 2>/dev/null | head -c "$2" | sha256sum | cut -d' ' -f1; }
# the boot image arrives first and is checked in memory: the old recovery
# stays until the system behind the new one is proven to be in place
echo ">>> boot.img on :$PORT"; nc -l -p $PORT </dev/null > /tmp/boot.img
[ "$(sha256sum /tmp/boot.img | cut -d' ' -f1)" = "$BSUM" ] || { echo "boot.img arrived damaged, nothing written"; exit 1; }
echo ">>> image on :$PORT"; nc -l -p $PORT </dev/null | dd of="$U" bs=1M conv=fsync
echo 3 > /proc/sys/vm/drop_caches
[ "$(sum "$U" "$ILEN")" = "$ISUM" ] || { echo "userdata does not match, recovery left alone: run again"; exit 1; }
dd if=/tmp/boot.img of="$R" bs=1M conv=fsync
echo 3 > /proc/sys/vm/drop_caches
[ "$(sum "$R" "$BLEN")" = "$BSUM" ] || { echo "RECOVERY DOES NOT MATCH: do not restart, write it again"; exit 1; }
echo "done: both verified, restart the phone"
