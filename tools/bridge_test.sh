#!/bin/sh
# Runs inside alpine:edge (bridge-test.yml): opens free apps from F-Droid with
# Cheip Bridge's engine, one by one, the way the shell does (ctl_wl.rs,
# spawn_app). For each: did its window come, was it still there after 15
# seconds, how long, how much memory, and a picture. Arguments: other packages
set -eu
[ $# -gt 0 ] || set -- org.happysanta.gd org.schabi.newpipe com.uberspot.a2048 jwtc.android.chess \
	com.simplemobiletools.calculator org.scoutant.blokish org.secuso.privacyfriendlydicer \
	org.billthefarmer.tuner com.xmission.trevin.android.todo org.fdroid.fdroid
M=https://dl-cdn.alpinelinux.org/alpine/edge
printf '%s\n' "$M/main" "$M/community" "@cheip-bridge $M/testing" > /etc/apk/repositories
apk update -q
apk add -q bubblewrap sway grim jq curl dbus font-dejavu mesa-dri-gallium mesa-egl mesa-gles adwaita-icon-theme procps imagemagick imagemagick-jpeg binutils
apk add android-translation-layer@cheip-bridge | tee /out/packages.txt | tail -n 1
test -x /usr/bin/android-translation-layer
adduser -D cheip
for p in "$@"; do
	v=$(curl -fsS "https://f-droid.org/api/v1/packages/$p" | jq -r '.suggestedVersionCode // .packages[0].versionCode') || { echo "$p: not on F-Droid"; continue; }
	su cheip -c "mkdir -p ~/bridge/$p ~/own/$p/.local/share"
	curl -fsSL "https://f-droid.org/repo/${p}_$v.apk" -o "/home/cheip/bridge/$p/app.apk" || { echo "$p: no download"; rm -rf "/home/cheip/bridge/$p"; }
done
cat > /home/cheip/run.sh <<'R'
#!/bin/sh
export XDG_RUNTIME_DIR=/tmp/run WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1
mkdir -p $XDG_RUNTIME_DIR; chmod 700 $XDG_RUNTIME_DIR
printf 'output HEADLESS-1 resolution 720x1280 scale 2\nxwayland disable\ndefault_border none\n' > ~/sway.conf
sway -c ~/sway.conf > /tmp/sway.log 2>&1 &
sleep 3
export WAYLAND_DISPLAY=$(cd $XDG_RUNTIME_DIR && ls -d wayland-? | head -n 1) SWAYSOCK=$(ls $XDG_RUNTIME_DIR/sway-ipc.* | head -n 1)
ids() { swaymsg -t get_tree | jq -r '.. | .app_id? // empty'; }
for d in ~/bridge/*/; do
	pkg=$(basename $d)
	s=$(date +%s%3N)
	GDK_BACKEND=wayland GTK_A11Y=none NO_AT_BRIDGE=1 ATL_DISABLE_WINDOW_DECORATIONS=0 GSK_RENDERER=cairo \
	bwrap --die-with-parent --dev-bind / / --bind ~/own/$pkg ~ --ro-bind ~/bridge/$pkg ~/bridge/$pkg -- \
		/usr/bin/android-translation-layer ~/bridge/$pkg/app.apk > /tmp/$pkg.log 2>&1 &
	p=$!
	t=-
	for i in $(seq 180); do
		[ -n "$(ids)" ] && { t=$(( $(date +%s%3N) - s )); break; }
		kill -0 $p 2>/dev/null || break
		sleep 0.5
	done
	sleep 15
	id=$(ids | head -n 1)
	pss=$(for a in $(pgrep -f "translation-layer /home"); do awk '/^Pss:/ {print $2}' /proc/$a/smaps_rollup 2>/dev/null; done | sort -n | tail -n 1)
	if [ -n "$id" ] && kill -0 $p 2>/dev/null; then
		echo "OPEN $pkg: window '$id' in $t ms, $((${pss:-0} / 1024)) MB"
		grim /tmp/$pkg.png
	else
		echo "SHUT $pkg: window after $t ms; $(grep -m1 -oE '(NoSuchMethodError|NoClassDefFoundError|NoSuchFieldError|UnsatisfiedLinkError|Exception)[^,]{0,140}' /tmp/$pkg.log || tail -n 1 /tmp/$pkg.log | cut -c1-160)"
	fi
	kill $p 2>/dev/null; pkill -f 'translation-layer /home'; sleep 2
done
du -sh ~/own/*
R
chmod +x /home/cheip/run.sh
su cheip -c 'dbus-run-session ~/run.sh' 2>&1 | tee /out/result.txt || true
cp /tmp/*.log /tmp/*.png /out/ 2>/dev/null || true
# the pictures, small, in the log too
for f in /tmp/*.png; do [ -s "$f" ] || continue; echo "PIC $(basename $f .png) $(magick $f -resize 270x -quality 55 jpg:- | base64 -w 0)"; done
grep -q "^OPEN" /out/result.txt
