#!/bin/sh
# Cross-compile the Cheip OS shell for the Galaxy Tab A 10.1 LTE (aarch64
# musl, Cortex-A53) on an x86 Linux PC or CI runner, the way
# scripts/cross-shell.sh does it for the Lumia (armv7). With the Skia renderer
# (Ganesh GLES on panfrost, built from source by skia-bindings) unless
# CHEIP_SHELL_FEATURES says otherwise (device: FemtoVG and software only).
#
# Usage: build-shell.sh OUT        (OUT: path of the cheip-shell binary)
# Needs: rustup target aarch64-unknown-linux-musl, sudo for the sysroot.
set -eu
OUT=$(realpath -m "$1")
DEVICE_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "$DEVICE_DIR/../.." && pwd)"
S="${CHEIP_SYSROOT:-$REPO_ROOT/sysroot-aarch64}"
T=aarch64-alpine-linux-musl

# Alpine edge aarch64 sysroot with the libraries the shell links to
if [ ! -d "$S/usr/lib" ]; then
	sudo apt-get update -qq
	sudo apt-get install -y -qq clang lld llvm libclang-dev pkg-config python3 file
	M=https://dl-cdn.alpinelinux.org/alpine/edge
	APK=$(curl -fsSL "$M/main/x86_64/" | grep -o 'apk-tools-static-[0-9][^"]*\.apk' | head -1)
	curl -fsSL "$M/main/x86_64/$APK" | tar -xz -C /tmp sbin/apk.static 2>/dev/null || true
	mkdir -p "$S"
	sudo /tmp/sbin/apk.static --arch aarch64 -X $M/main -X $M/community -U --allow-untrusted \
		--root "$S" --initdb --no-scripts add musl-dev gcc g++ libgcc libstdc++-dev eudev-dev \
		libinput-dev libdrm-dev mesa-dev libxkbcommon-dev fontconfig-dev freetype-dev libseat-dev \
		gstreamer-dev gst-plugins-base-dev
	sudo chown -R "$(id -u):$(id -g)" "$S"
	# the gcc install dir under the names cc-rs / clang ask for
	G=$(ls -d "$S"/usr/lib/gcc/*/ | head -1)
	for t in aarch64-unknown-linux-musl aarch64-linux-musl; do
		[ -e "$S/usr/lib/gcc/$t" ] || ln -s "$(basename "$G")" "$S/usr/lib/gcc/$t"
	done
fi

# skia-bindings calls clang++ --target=aarch64-unknown-linux-musl itself:
# the libstdc++ target headers under that name too
for d in "$S"/usr/include/c++/*/; do
	[ -e "$d/aarch64-unknown-linux-musl" ] || ln -s aarch64-alpine-linux-musl "$d/aarch64-unknown-linux-musl"
done

# clang wrappers with our triple and sysroot (cc-rs adds its own --target)
for c in clang clang++; do
	o=/tmp/cc-aarch64; [ $c = clang++ ] && o=/tmp/cxx-aarch64
	cat > $o <<EOF
#!/bin/sh
for a do shift; case "\$a" in --target=*|-march=*|-mcpu=*) ;; *) set -- "\$@" "\$a" ;; esac; done
exec $c --target=$T --sysroot=$S -mcpu=cortex-a53 -fuse-ld=lld "\$@"
EOF
	chmod +x $o
done
export CC_aarch64_unknown_linux_musl=/tmp/cc-aarch64
export CXX_aarch64_unknown_linux_musl=/tmp/cxx-aarch64
export AR_aarch64_unknown_linux_musl=llvm-ar
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=/tmp/cc-aarch64
export RUSTFLAGS="-C target-feature=-crt-static -C target-cpu=cortex-a53"
export PKG_CONFIG_ALLOW_CROSS=1 PKG_CONFIG_SYSROOT_DIR=$S
export PKG_CONFIG_LIBDIR=$S/usr/lib/pkgconfig:$S/usr/share/pkgconfig
export BINDGEN_EXTRA_CLANG_ARGS="--target=$T --sysroot=$S"
# skia-bindings: the wrappers already carry target and sysroot
export SDKTARGETSYSROOT=$S

cd "$REPO_ROOT/shell"
cargo build --release --target aarch64-unknown-linux-musl --no-default-features --features "${CHEIP_SHELL_FEATURES:-device-skia}" --bin cheip-shell
cp target/aarch64-unknown-linux-musl/release/cheip-shell "$OUT"
llvm-strip "$OUT"
file "$OUT"
