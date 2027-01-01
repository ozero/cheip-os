#!/bin/sh
# Extract the MT6893 connsys firmware from the stock vendor logical partition
# (inside super).  When installed in /hooks this stages into the initramfs
# firmware search path for early driver probes; when installed in
# /hooks-cleanup it stages into the rootfs path before switch_root.  The vendor
# blobs are never committed to the repository.
case "$0" in
	*/hooks-cleanup/*)
		FW=/sysroot/usr/lib/firmware/postmarketos
		TOP=/sysroot/usr/lib/firmware
		;;
	*)
		FW=/lib/firmware/postmarketos
		TOP=/lib/firmware
		;;
esac
MNT=/tmp/denniz-vendor

files="
BT_FW.cfg
WIFI_RAM_CODE_soc3_0_1a_1.bin
conninfra.cfg
soc3_0_patch_wmmcu_1a_1_hdr.bin
soc3_0_ram_bt_1a_1_hdr.bin
soc3_0_ram_mcu_1a_1_hdr.bin
soc3_0_ram_wifi_1a_1_hdr.bin
soc3_0_ram_wmmcu_1a_1_hdr.bin
txpowerctrl_20831.cfg
wifi_20831.cfg
"

all_present() {
	for f in $files wifi.cfg txpowerctrl.cfg; do
		[ -s "$FW/$f" ] || return 1
	done
	return 0
}

if all_present; then
	exit 0
fi

if [ ! -b /dev/mapper/vendor ]; then
	for dev in /dev/disk/by-partlabel/super /dev/sdc55; do
		[ -b "$dev" ] || continue
		if command -v make-dynpart-mappings >/dev/null 2>&1; then
			make-dynpart-mappings "$dev" 0 2>/dev/null || true
		fi
		[ -b /dev/mapper/vendor ] && break
	done
fi

if [ ! -b /dev/mapper/vendor ]; then
	echo "denniz-firmware: /dev/mapper/vendor not available, skipping"
	exit 0
fi

mkdir -p "$MNT"
if ! mount -t ext4 -o ro,noload /dev/mapper/vendor "$MNT" 2>/dev/null; then
	echo "denniz-firmware: failed to mount vendor partition"
	exit 0
fi

SRC="$MNT/firmware"
if [ ! -d "$SRC" ]; then
	echo "denniz-firmware: $SRC not found"
	umount "$MNT" 2>/dev/null || true
	exit 0
fi

mkdir -p "$FW" "$TOP"
copied=0
for f in $files; do
	if [ -r "$SRC/$f" ]; then
		cp "$SRC/$f" "$FW/$f" && chmod 0644 "$FW/$f" && copied=$((copied + 1))
	else
		echo "denniz-firmware: missing $SRC/$f"
	fi
done

if [ -r "$SRC/wifi_20831.cfg" ]; then
	cp "$SRC/wifi_20831.cfg" "$FW/wifi.cfg" && chmod 0644 "$FW/wifi.cfg"
fi
if [ -r "$SRC/txpowerctrl_20831.cfg" ]; then
	cp "$SRC/txpowerctrl_20831.cfg" "$FW/txpowerctrl.cfg" && \
		chmod 0644 "$FW/txpowerctrl.cfg"
fi
if [ -r "$SRC/conninfra.cfg" ]; then
	cp "$SRC/conninfra.cfg" "$TOP/conninfra.cfg" && \
		chmod 0644 "$TOP/conninfra.cfg"
fi

umount "$MNT" 2>/dev/null || true
echo "denniz-firmware: staged $copied connsys files from vendor to $FW"
