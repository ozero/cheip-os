#!/bin/sh
# Assembles the root filesystem of the Galaxy S8 from ready packages: Alpine
# and postmarketOS, Cheip OS from its own update repository, libcamera built
# here with the S8's cameras. Started by build.sh, which sets WORK, LOCAL, REPO.
#
#   rootfs.sh MODULES.tgz OUT.tar.gz
set -eu
: "${WORK:?}" "${LOCAL:?}" "${REPO:?}"
HERE=$(cd "$(dirname "$0")" && pwd); MODULES=$1 OUT=$2
CHANNEL=${CHANNEL:-stable}
C=$WORK/cache K=$WORK/keys
PK="alpine-base openrc eudev udev-init-scripts openssh-server bash i2c-tools bluez-btmgmt py3-gobject3 e2fsprogs-extra
	xclip zstd wireless-regdb cheip-shell postmarketos-ui-cheip mesa-dri-gallium libcamera-gstreamer libcamera-tools"
mkdir -p "$C" "$K"
PMOS_KEY=build.postmarketos.org.rsa.pub
[ -s "$K/$PMOS_KEY" ] || wget -q -O "$K/$PMOS_KEY" "https://gitlab.postmarketos.org/postmarketOS/pmbootstrap/-/raw/main/pmb/data/keys/$PMOS_KEY"
cp "$REPO/keys/cheip-os.rsa.pub" "$K/"

WANT=$(cat "$HERE"/pkg/libcamera/* | sha256sum | cut -c1-16); P=$WORK/libcamera-$WANT
if [ ! -e "$P/built" ]; then
	echo "== libcamera"
	apk add -q abuild build-base pax-utils openssl git coreutils eudev-dev glib-dev gst-plugins-base-dev gnutls-dev \
		libevent-dev libunwind-dev libyuv-dev linux-headers meson py3-jinja2 py3-ply py3-yaml yaml-dev
	id build >/dev/null 2>&1 || { adduser -D build; addgroup build abuild; }
	T=$(mktemp -d "$WORK/libcamera.XXXXXX"); chmod 755 "$T"; mkdir "$T/pkg" "$T/repo"; cp "$HERE"/pkg/libcamera/* "$T/pkg/"
	git clone -q -c advice.detachedHead=false --depth 1 -b v0.8.0 https://gitlab.freedesktop.org/camera/libcamera.git "$T/git"
	git -C "$T/git" archive --prefix=libcamera-v0.8.0/ HEAD | gzip > "$T/pkg/libcamera-v0.8.0.tar.gz"
	chown -R build "$T"
	su build -c "[ -f ~/.abuild/abuild.conf ] || abuild-keygen -an" >/dev/null 2>&1
	cp /home/build/.abuild/*.pub /etc/apk/keys/; apk update -q
	su build -c "cd '$T/pkg' && abuild checksum && JOBS=6 abuild -d -P '$T/repo'" > "$WORK/libcamera.log" 2>&1 || { tail -n 40 "$WORK/libcamera.log"; exit 1; }
	mkdir -p "$P"; find "$T/repo" -name '*.apk' -exec cp {} "$P/" \;; cp /home/build/.abuild/*.pub "$P/"; touch "$P/built"
	rm -rf "${T:?}"
fi

echo "== packages ($CHANNEL)"
R=$(mktemp -d "$WORK/root.XXXXXX"); chmod 755 "$R"; mkdir -p "$R/etc/apk/keys"
# merged /usr, as pmbootstrap makes it (chroot/init.py): postmarketOS packages
# count on it (its udevd is in /usr/bin, OpenRC looks for it in /sbin)
mkdir -p "$R/usr/bin" "$R/usr/lib"
ln -s usr/bin usr/lib "$R/"; ln -s usr/bin "$R/sbin"; ln -s bin "$R/usr/sbin"
cp /usr/share/apk/keys/aarch64/* "$K"/*.pub "$P"/*.pub "$R/etc/apk/keys/"
cat > "$R/etc/apk/repositories" <<X
https://mirror.postmarketos.org/postmarketos/main
https://dl-cdn.alpinelinux.org/alpine/edge/main
https://dl-cdn.alpinelinux.org/alpine/edge/community
https://dl-cdn.alpinelinux.org/alpine/edge/testing
https://cheipstudio-cmyk.github.io/cheip-os/ota/$CHANNEL
X
# names in the world file, files from here: our libcamera, not the binary one
CAM=$(ls "$P"/*.apk | grep -vE -- '-(dev|v4l2)-[0-9]')
apk --root "$R" --arch aarch64 --cache-dir "$C" add --initdb $PK $CAM > "$C/apk.log" 2>&1 || { tail -n 30 "$C/apk.log"; exit 1; }
tail -n 1 "$C/apk.log"
grep -A1 '^P:libcamera$' "$R/usr/lib/apk/db/installed" | grep -q -- '-r101$' || { echo "not our libcamera" >&2; exit 1; }

echo "== the S8's own files"
cp -R "$HERE/overlay"/. "$R/"
find "$R/etc" "$R/usr" "$R/var" -name '._*' -delete	# macOS leaves these, ALSA chokes on one
apk add -q gcc binutils musl-dev linux-headers
gcc -O2 -w -o "$R/usr/libexec/s8/s8-sensorhubd" "$HERE/src/s8-sensorhubd.c"
tar -xzf "$MODULES" -C "$R"
# Firmware: the phone copies it from its own SYSTEM partition at the first start
# (s8-firmware). Two files are not there but inside Samsung's kernel: taken from
# its published source, checked by hash
SAMSUNG=https://raw.githubusercontent.com/exynos8895/android_kernel_samsung_universal8895/4512f12e5bcc7b4844b56a30dc41bf99a9c743bb
F=$WORK/kernel-firmware; mkdir -p "$F" "$R/usr/lib/firmware/s8"
[ -s "$F/hub.txt" ] || wget -q -O "$F/hub.txt" "$SAMSUNG/drivers/sensorhub/brcm/bbdpl/bbd_patch_file_dream_p.h"
[ -s "$F/acpm.ihex" ] || wget -q -O "$F/acpm.ihex" "$SAMSUNG/firmware/exynos8895_acpm_dvfs.fw.ihex"
objcopy -I ihex -O binary "$F/acpm.ihex" "$F/acpm.fw"
printf '%s  %s\n' 946fec42c0aa5eb9a774e26d42e40e98fc8ae43dc1fa5ad1be4ab5cdc87fa593 "$F/hub.txt" a272830513378dc2fc5bfa23a3d08dbff38fffdf47b5b6c3de572cd4d0eea7e2 "$F/acpm.fw" | sha256sum -c - >/dev/null || { echo "Samsung's kernel source: unexpected files" >&2; exit 1; }
cp "$F/hub.txt" "$R/usr/lib/firmware/s8/bcm4774_dream_patch.txt"; cp "$F/acpm.fw" "$R/usr/lib/firmware/exynos8895_acpm_dvfs.fw"
[ ! -f "$LOCAL/authorized_keys" ] || { mkdir -p "$R/root/.ssh"; chmod 700 "$R/root/.ssh"; install -m600 "$LOCAL/authorized_keys" "$R/root/.ssh/"; }
mkdir -p "$R/etc/NetworkManager/system-connections"
for f in "$LOCAL"/*.nmconnection; do [ ! -f "$f" ] || install -m600 "$f" "$R/etc/NetworkManager/system-connections/"; done
for f in "$LOCAL"/ssh_host_*; do [ ! -f "$f" ] || install -m600 "$f" "$R/etc/ssh/"; done
# a shell built with Skia (README, "GPU"), when there is one
[ ! -x "$LOCAL/cheip-skia/cheip-shell" ] || { mkdir -p "$R/opt"; cp -R "$LOCAL/cheip-skia" "$R/opt/"; }

echo "== setup"
echo galaxy-s8 > "$R/etc/hostname"
printf '127.0.0.1\tlocalhost galaxy-s8\n::1\tlocalhost\n' > "$R/etc/hosts"
chroot "$R" adduser -D -u 10000 -s /bin/sh -g "Cheip OS" cheip
for g in wheel video input render audio plugdev netdev; do chroot "$R" addgroup cheip $g; done
# ssh with a key only: "*" is no password, "!" would lock the account for ssh
chroot "$R" sed -i 's/^\(root\|cheip\):[^:]*:/\1:*:/' /etc/shadow
# the root filesystem is an image file inside USERDATA: nothing to grow
touch "$R/var/lib/cheip/grown"
rc() { chroot "$R" rc-update "$@" >/dev/null; }
for s in s8-power s8-sensorhubd s8-sensor-proxy s8-mac s8-audio sshd; do rc add $s default; done
rc add s8-firmware sysinit
rc add machine-id boot 2>/dev/null || true
rc add seedrng boot 2>/dev/null || true
# swap: cheip-shell sets up zram itself; no swap file inside an image file
for s in postmarketos-zram-swap swapfile; do rc del $s default || true; done
# without these the phone starts with no network and no way in
for f in sbin/udevd usr/sbin/sshd usr/sbin/NetworkManager usr/bin/cheip-shell usr/sbin/debugfs; do
	[ -x "$R/$f" ] || { echo "missing in the image: /$f" >&2; exit 1; }
done
chroot "$R" bash -n /usr/libexec/s8/s8-power
chroot "$R" /usr/libexec/s8/s8-fix-helper
grep -q 'S8: no I2C scan' "$R/usr/libexec/cheip/cheip-helper" || { echo "s8-fix-helper found nothing to change" >&2; exit 1; }
tar -C "$R" --numeric-owner -czf "$OUT" .
rm -rf "${R:?}"
