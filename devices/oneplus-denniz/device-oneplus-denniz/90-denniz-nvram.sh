#!/bin/sh
# Stage WiFi/BT NVRAM blobs from the nvdata partition for the built-in
# MT6893 connsys drivers before their deferred loaders time out.
STAGE=/sys/kernel/mtk_nvram
[ -e "$STAGE/wifi" ] || exit 0

mkdir -p /nvdata
if ! grep -q ' /nvdata ' /proc/mounts; then
	for dev in /dev/disk/by-partlabel/nvdata /dev/sdc14; do
		if [ -b "$dev" ]; then
			mount -t ext4 -o ro,noload "$dev" /nvdata 2>/dev/null && break
		fi
	done
fi

if [ -r /nvdata/APCFG/APRDEB/WIFI ]; then
	cat /nvdata/APCFG/APRDEB/WIFI > "$STAGE/wifi"
	echo "denniz-nvram: staged WIFI ($(wc -c < "$STAGE/wifi") bytes)"
else
	echo "denniz-nvram: WIFI nvram blob not found"
fi

if [ -r /nvdata/APCFG/APRDEB/BT_Addr ]; then
	cat /nvdata/APCFG/APRDEB/BT_Addr > "$STAGE/bt_addr"
	echo "denniz-nvram: staged bt_addr ($(wc -c < "$STAGE/bt_addr") bytes)"
else
	echo "denniz-nvram: BT_Addr nvram blob not found"
fi
