#!/bin/sh
# Launch Cheip OS shell directly on mainline DRM/KMS (/dev/dri/card0)
# for Lenovo ZUK Z2 Plus inside a clean Alpine aarch64 rootfs.
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin

mkdir -p /run/dbus /var/log /var/run /var/lib/cheip \
	/etc/wpa_supplicant /etc/elogind/logind.conf.d /etc/doas.d /etc/udev/rules.d
chmod 777 /var/log

# Ensure user has required hardware groups and doas rule for cheip-helper
for g in wheel video input audio tty seat; do
	addgroup user "$g" 2>/dev/null || true
done
cat << 'EOF' > /etc/doas.d/cheip.conf
permit nopass :wheel as root cmd /usr/libexec/cheip/cheip-helper
EOF
chown root:root /etc/doas.d /etc/doas.d/cheip.conf /usr/bin/cheip-shell /usr/bin/cheip-web /usr/libexec/cheip/cheip-helper 2>/dev/null || true
chmod 755 /etc/doas.d
chmod 600 /etc/doas.d/cheip.conf

# 1. System udev daemon
if ! pgrep -x udevd >/dev/null; then
	udevd --daemon
	udevadm trigger --action=add
	udevadm settle
fi

# 2. Stop any previous cheip-shell instance and clear tty1 cursor
start-stop-daemon -K -p /run/cheip-shell-loop.pid -s TERM 2>/dev/null || true
pkill -u user -x sh 2>/dev/null || true
pkill -f 'cheip-shell-loop' 2>/dev/null || true
pkill -f '/usr/bin/cheip-shell' 2>/dev/null || true
killall -9 cheip-shell 2>/dev/null || true
pkill -f 'getty.*tty1' 2>/dev/null || true
sleep 1
printf '\033[2J\033[H\033[?25l' > /dev/tty1 2>/dev/null || true

# Silence verbose kernel serial console logging to avoid 115200-baud stalls
echo N > /sys/module/printk/parameters/ignore_loglevel 2>/dev/null || true
dmesg -n 1 2>/dev/null || true

# Apply active screen-on GPU/CPU performance policy (keeps Adreno 530 awake)
/usr/libexec/cheip/cheip-helper ui on 2>/dev/null || true

# Prepare XDG_RUNTIME_DIR for user (UID 1000)
mkdir -p /run/user/1000
chown -R user:user /run/user/1000 2>/dev/null || true
chmod 700 /run/user/1000

# Allow unprivileged user to open DRM, evdev, tty, and backlight directly
chmod 666 /dev/dri/card* /dev/dri/renderD* /dev/input/event* /dev/tty0 /dev/tty1 2>/dev/null || true
chmod 666 /sys/class/backlight/*/brightness /sys/class/backlight/*/bl_power 2>/dev/null || true
if command -v setcap >/dev/null; then
	setcap cap_sys_tty_config+ep /usr/bin/cheip-shell 2>/dev/null || true
fi

# 3. System D-Bus daemon
if ! pgrep -x dbus-daemon >/dev/null; then
	dbus-daemon --system --fork 2>/dev/null || true
fi

# 4. elogind: ignore power/suspend keys so cheip-shell handles short power = screen off
if ! pgrep -x elogind >/dev/null; then
	cat << 'EOF' > /etc/elogind/logind.conf.d/00-phone.conf
[Login]
HandlePowerKey=ignore
HandlePowerKeyLongPress=ignore
HandleSuspendKey=ignore
HandleHibernateKey=ignore
HandleLidSwitch=ignore
HandleLidSwitchExternalPower=ignore
HandleLidSwitchDocked=ignore
PowerKeyIgnoreInhibited=no
EOF
	/usr/libexec/elogind/elogind --daemon 2>/dev/null || true
fi

# 5. Wi-Fi & NetworkManager
if ! pgrep -x wpa_supplicant >/dev/null; then
	touch /etc/wpa_supplicant/wpa_supplicant.conf
	wpa_supplicant -B -u -c /etc/wpa_supplicant/wpa_supplicant.conf 2>/dev/null || true
fi
if ! pgrep -x NetworkManager >/dev/null; then
	NetworkManager 2>/dev/null || true
fi

# 6. UPower & Dropbear SSH
if ! pgrep -x upowerd >/dev/null && [ -x /usr/libexec/upowerd ]; then
	/usr/libexec/upowerd 2>/dev/null &
fi
if ! pgrep -x dropbear >/dev/null && command -v dropbear >/dev/null; then
	mkdir -p /etc/dropbear
	dropbear -R -B 2>/dev/null || true
fi

# 7. Launch Cheip OS shell on DRM/KMS as user without pam_elogind session teardown
echo "Launching cheip-shell on DRM/KMS..."
pkill -f 'cheip-shell-loop' 2>/dev/null || true
ulimit -l unlimited 2>/dev/null || true

start-stop-daemon -S -b -m -p /run/cheip-shell-loop.pid -u user -d /home/user -x /bin/sh -- -c '
export HOME=/home/user
export USER=user
export LOGNAME=user
export XDG_RUNTIME_DIR=/run/user/1000
export DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/1000/bus"
export XDG_CURRENT_DESKTOP=cheip
export NO_AT_BRIDGE=1
# Unprivileged user namespaces fail inside the chroot (EPERM from bwrap), which
# aborts WebKitGTK startup in cheip-web: disable its sandbox when bwrap cannot run.
if [ -z "${WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS:-}" ] \
	&& ! bwrap --unshare-user --ro-bind / / /bin/true >/dev/null 2>&1; then
	export WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1
fi
export GTK_A11Y=none
export LIBSEAT_BACKEND=noop
# 1080x1920 physical -> 360x640 logical UI scale
export SLINT_SCALE_FACTOR="${SLINT_SCALE_FACTOR:-3}"

mkdir -p "$XDG_RUNTIME_DIR/pulse"
[ -e "$XDG_RUNTIME_DIR/pulse/native" ] || : > "$XDG_RUNTIME_DIR/pulse/native"

if [ ! -S "$XDG_RUNTIME_DIR/bus" ] && command -v dbus-daemon >/dev/null; then
	dbus-daemon --session --fork --nopidfile --address="$DBUS_SESSION_BUS_ADDRESS" >/dev/null 2>&1 || true
fi
if command -v gnome-keyring-daemon >/dev/null; then
	printf "" | gnome-keyring-daemon --unlock --components=secrets >/dev/null 2>&1 || true
	gnome-keyring-daemon --start --components=secrets >/dev/null 2>&1 || true
fi

if [ -z "${SLINT_BACKEND:-}" ]; then
	if [ -e /dev/dri/renderD128 ] && [ ! -e /var/lib/cheip/gpu-ui-off ]; then
		if ldd /usr/bin/cheip-shell 2>/dev/null | grep -q "libstdc++"; then
			export SLINT_BACKEND=linuxkms-skia-opengl
		else
			export SLINT_BACKEND=linuxkms-femtovg
		fi
	else
		export SLINT_BACKEND=linuxkms-software
	fi
fi

: > /home/user/cheip-shell.log
while true; do
	# cheip-shell-loop
	/usr/bin/cheip-shell >> /home/user/cheip-shell.log 2>&1
	rc=$?
	echo "cheip-shell exited with $rc, respawning in 2s..." >> /home/user/cheip-shell.log
	sleep 2
done
'
echo "cheip-shell spawned!"
