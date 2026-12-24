#!/bin/sh
# Self-contained cross-compile script for OnePlus 9 (oneplus-lemonade, aarch64 Alpine musl).
# Builds Alpine aarch64 sysroot (if missing) and compiles cheip-shell (device-skia) + cheip-gpuflip.
set -e

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SYSROOT="${SYSROOT:-$ROOT/.build/sysroot-aarch64}"
DIST="${DIST:-$ROOT/dist-lemonade}"
T=aarch64-alpine-linux-musl

if [ ! -d "$SYSROOT/usr/include" ]; then
	if [ -x "$ROOT/scripts/cross-sysroot-aarch64.sh" ]; then
		mkdir -p "$SYSROOT"
		"$ROOT/scripts/cross-sysroot-aarch64.sh" "$SYSROOT"
	else
		M="${ALPINE_MIRROR:-https://dl-cdn.alpinelinux.org/alpine/edge}"
		curl -fsSL "$M/main/x86_64/" | grep -o 'apk-tools-static-[0-9][^"]*\.apk' | head -1 > /tmp/apkname-aarch64
		curl -fsSL "$M/main/x86_64/$(cat /tmp/apkname-aarch64)" | tar -xz -C /tmp sbin/apk.static 2>/dev/null || true
		mkdir -p "$SYSROOT"
		APK_UM=""
		[ "$(id -u)" -ne 0 ] && APK_UM="--usermode"
		/tmp/sbin/apk.static $APK_UM --arch aarch64 -X "$M/main" -X "$M/community" -U --allow-untrusted --root "$SYSROOT" --initdb --no-scripts \
			add musl-dev gcc g++ libgcc libstdc++-dev eudev-dev libinput-dev libdrm-dev mesa-dev libxkbcommon-dev fontconfig-dev freetype-dev libseat-dev gstreamer-dev gst-plugins-base-dev
		C=$(dirname "$(dirname "$(find "$SYSROOT/usr/include/c++" -path '*/bits/c++config.h' | head -1)")")
		V=$(dirname "$C")
		for t in aarch64-unknown-linux-musl aarch64-linux-musl aarch64-alpine-linux-musl; do
			[ -e "$V/$t" ] || ln -s "$(basename "$C")" "$V/$t"
		done
		G=$(ls -d "$SYSROOT"/usr/lib/gcc/*/ | head -1)
		for t in aarch64-unknown-linux-musl aarch64-linux-musl aarch64-alpine-linux-musl; do
			[ -e "$SYSROOT/usr/lib/gcc/$t" ] || ln -s "$(basename "$G")" "$SYSROOT/usr/lib/gcc/$t"
		done
	fi
fi

mkdir -p "$DIST"
if [ -x "$ROOT/scripts/cross-shell-aarch64.sh" ]; then
	exec "$ROOT/scripts/cross-shell-aarch64.sh" "$SYSROOT" "$DIST/cheip-shell" "$DIST/cheip-gpuflip" strip
fi

SYSROOT=$(readlink -f "$SYSROOT")
OUT=$(realpath -m "$DIST/cheip-shell")
OUT_GPU=$(realpath -m "$DIST/cheip-gpuflip")

CXX_VER=$(ls "$SYSROOT/usr/include/c++" | head -1)

# Prevent skia-bindings (alpine.rs) from injecting host /usr/include/c++/<host-gcc-ver>
# and cap ninja parallelism to avoid OOM on host
JOBS="${JOBS:-2}"
mkdir -p /tmp/skia-bin
cat > /tmp/skia-bin/g++ <<EOF
#!/bin/sh
case "\$1" in -dumpversion) echo "$CXX_VER"; exit 0 ;; esac
exec /usr/bin/g++ "\$@"
EOF
cat > /tmp/skia-bin/ninja <<EOF
#!/bin/sh
exec /usr/bin/ninja -j"$JOBS" "\$@"
EOF
chmod +x /tmp/skia-bin/g++ /tmp/skia-bin/ninja
export PATH="/tmp/skia-bin:$PATH"
export SKIA_NINJA_COMMAND=/tmp/skia-bin/ninja

cat > /tmp/cc-aarch64 <<EOF
#!/bin/sh
for a do shift; case "\$a" in --target=*|-march=*|-mcpu=*|-I/usr/include/freetype2) ;; *) set -- "\$@" "\$a" ;; esac; done
exec clang --target=$T --sysroot=$SYSROOT -fuse-ld=lld "\$@"
EOF
chmod +x /tmp/cc-aarch64

cat > /tmp/cxx-aarch64 <<EOF
#!/bin/sh
for a do shift; case "\$a" in --target=*|-march=*|-mcpu=*|-I/usr/include/c++*|-I/usr/include/freetype2) ;; *) set -- "\$@" "\$a" ;; esac; done
exec clang++ --target=$T --sysroot=$SYSROOT -Wno-invalid-constexpr -fuse-ld=lld "\$@"
EOF
chmod +x /tmp/cxx-aarch64

export CLANGCC=/tmp/cc-aarch64
export CLANGCXX=/tmp/cxx-aarch64
export CC_aarch64_unknown_linux_musl=/tmp/cc-aarch64
export CXX_aarch64_unknown_linux_musl=/tmp/cxx-aarch64
export AR_aarch64_unknown_linux_musl=llvm-ar
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=/tmp/cc-aarch64
export RUSTFLAGS="-C target-feature=-crt-static"
export CARGO_PROFILE_RELEASE_STRIP=false
export PKG_CONFIG_ALLOW_CROSS=1
export PKG_CONFIG_SYSROOT_DIR="$SYSROOT"
export PKG_CONFIG_LIBDIR="$SYSROOT/usr/lib/pkgconfig:$SYSROOT/usr/share/pkgconfig"
export SDKTARGETSYSROOT="$SYSROOT"
export BINDGEN_EXTRA_CLANG_ARGS="--target=$T --sysroot=$SYSROOT -nostdinc++ -isystem $SYSROOT/usr/include/c++/$CXX_VER -isystem $SYSROOT/usr/include/c++/$CXX_VER/aarch64-alpine-linux-musl -Wno-invalid-constexpr"

cd "$ROOT/shell"
cargo build -j"$JOBS" --release --target aarch64-unknown-linux-musl --no-default-features --features device-skia --bin cheip-shell
cp target/aarch64-unknown-linux-musl/release/cheip-shell "$OUT"
llvm-strip "$OUT"
file "$OUT"

/tmp/cc-aarch64 -O2 $(pkg-config --cflags libdrm) "$ROOT/tools/gpuflip/gpuflip.c" \
	-o "$OUT_GPU" -lgbm -lEGL -lGLESv2 -ldrm
llvm-strip "$OUT_GPU"
file "$OUT_GPU"
