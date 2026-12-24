#!/bin/sh
# Cross-compile Cheip OS shell for ZUK Z2 Plus (aarch64-unknown-linux-musl)
# using the self-contained Rust toolchain and Alpine edge sysroot.
# Supports FEATURES=device-skia (default when host-llvm + skia-src exist) or FEATURES=device.
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/../.." && pwd)
BUILD="${CHEIP_BUILD_DIR:-$ROOT/build}"
if [ ! -d "$BUILD/sysroot-aarch64" ] && [ -d "$ROOT/../zuk-z2_plus-linux/build/sysroot-aarch64" ]; then
	BUILD=$(CDPATH= cd -- "$ROOT/../zuk-z2_plus-linux/build" && pwd)
fi

SYSROOT="$BUILD/sysroot-aarch64"
BOOTLIN="$BUILD/tools/aarch64--musl--stable-2026.08-1"
HOST_LLVM="$BUILD/tools/host-llvm"
OUT="${1:-$BUILD/out/cheip-shell-aarch64}"

if [ -z "${FEATURES:-}" ]; then
	if [ -x "$HOST_LLVM/bin/clang" ] && [ -d "$BUILD/skia-src" ]; then
		FEATURES="device-skia"
	else
		FEATURES="device"
	fi
fi

[ -d "$ROOT/shell" ] || { echo "missing $ROOT/shell" >&2; exit 1; }
[ -d "$SYSROOT/usr/include" ] || { echo "missing sysroot $SYSROOT (set CHEIP_BUILD_DIR)" >&2; exit 1; }
[ -x "$BUILD/cargo/bin/cargo" ] || { echo "missing cargo in $BUILD/cargo" >&2; exit 1; }

mkdir -p "$(dirname "$OUT")" "$BUILD/target"

export RUSTUP_HOME="$BUILD/rustup"
export CARGO_HOME="$BUILD/cargo"
export CARGO_TARGET_DIR="$BUILD/target"
export PATH="$BUILD/cargo/bin:$PATH"

export CC_x86_64_unknown_linux_gnu=/usr/bin/gcc
export CXX_x86_64_unknown_linux_gnu=/usr/bin/g++
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER=/usr/bin/gcc

export PKG_CONFIG_ALLOW_CROSS=1
export PKG_CONFIG_SYSROOT_DIR="$SYSROOT"
export PKG_CONFIG_LIBDIR="$SYSROOT/usr/lib/pkgconfig:$SYSROOT/usr/share/pkgconfig"

export RUSTFLAGS="-C target-feature=-crt-static"
export CARGO_PROFILE_RELEASE_LTO="${CARGO_PROFILE_RELEASE_LTO:-off}"
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS="${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-8}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"

case "$FEATURES" in
*skia*)
	[ -x "$HOST_LLVM/bin/clang" ] || { echo "missing clang in $HOST_LLVM" >&2; exit 1; }
	[ -d "$BUILD/skia-src" ] || { echo "missing $BUILD/skia-src" >&2; exit 1; }

	WRAPPER_DIR="$BUILD/tools/wrappers-llvm"
	PATHBIN_DIR="$BUILD/tools/wrappers-llvm-bin"
	mkdir -p "$WRAPPER_DIR" "$PATHBIN_DIR"
	RES_DIR=$(ls -d "$HOST_LLVM"/usr/lib/llvm-19/lib/clang/* | head -n 1)
	CXX_INC_DIR=$(dirname "$(dirname "$(find "$SYSROOT/usr/include/c++" -path '*/bits/c++config.h' | head -n 1)")")
	CXX_VER=$(basename "$(dirname "$CXX_INC_DIR")")

	export LD_LIBRARY_PATH="$HOST_LLVM/usr/lib/x86_64-linux-gnu:$HOST_LLVM/usr/lib/llvm-19/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
	export LIBCLANG_PATH="$HOST_LLVM/usr/lib/x86_64-linux-gnu"

	for pair in "cc:clang" "cxx:clang++"; do
		name=${pair%%:*}
		bin=${pair#*:}
		cat > "$WRAPPER_DIR/$name" <<EOF
#!/bin/sh
has_c=0
set -- "\$@"
for a do
	shift
	case "\$a" in
		--target=*|-march=*|-mfpu=*|-I/usr/include/c++/*|-I/usr/include/freetype2) continue ;;
		-c|-E|-S) has_c=1 ;;
	esac
	set -- "\$@" "\$a"
done
if [ "\$has_c" = 1 ]; then
	exec "$HOST_LLVM/bin/$bin" --target=aarch64-alpine-linux-musl --sysroot="$SYSROOT" -resource-dir "$RES_DIR" "\$@"
else
	exec "$HOST_LLVM/bin/$bin" --target=aarch64-alpine-linux-musl --sysroot="$SYSROOT" -resource-dir "$RES_DIR" -fuse-ld=lld -Wl,-rpath-link,"$SYSROOT/usr/lib:$SYSROOT/lib" "\$@"
fi
EOF
		chmod +x "$WRAPPER_DIR/$name"
	done

	cat > "$PATHBIN_DIR/ninja" <<EOF
#!/bin/sh
exec "$HOST_LLVM/bin/ninja" -j"${CARGO_BUILD_JOBS:-2}" "\$@"
EOF
	chmod +x "$PATHBIN_DIR/ninja"

	cat > "$PATHBIN_DIR/g++" <<'EOF'
#!/bin/sh
[ "${1:-}" = "-dumpversion" ] && { echo 15.2.0; exit 0; }
exec /usr/bin/g++ "$@"
EOF
	chmod +x "$PATHBIN_DIR/g++"

	ln -sf "$HOST_LLVM/bin/llvm-ar" "$PATHBIN_DIR/ar"
	export PATH="$PATHBIN_DIR:$HOST_LLVM/bin:$PATH"

	export CC_aarch64_unknown_linux_musl="$WRAPPER_DIR/cc"
	export CXX_aarch64_unknown_linux_musl="$WRAPPER_DIR/cxx"
	export AR_aarch64_unknown_linux_musl="$HOST_LLVM/bin/llvm-ar"
	export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER="$WRAPPER_DIR/cc"
	export CLANGCC="$WRAPPER_DIR/cc"
	export CLANGCXX="$WRAPPER_DIR/cxx"
	export SKIA_SOURCE_DIR="$BUILD/skia-src"
	export SKIA_GN_COMMAND="$BUILD/skia-src/bin/gn"
	export SKIA_NINJA_COMMAND="$PATHBIN_DIR/ninja"
	export SDKTARGETSYSROOT="$SYSROOT"
	export BINDGEN_EXTRA_CLANG_ARGS="--target=aarch64-alpine-linux-musl --sysroot=$SYSROOT -resource-dir $RES_DIR -isystem $SYSROOT/usr/include/c++/$CXX_VER -isystem $SYSROOT/usr/include/c++/$CXX_VER/aarch64-alpine-linux-musl"
	STRIP_TOOL="$HOST_LLVM/bin/llvm-strip"
	READELF_TOOL="$BOOTLIN/bin/aarch64-buildroot-linux-musl-readelf"
	;;
*)
	[ -x "$BOOTLIN/bin/aarch64-buildroot-linux-musl-gcc" ] || { echo "missing Bootlin toolchain in $BOOTLIN" >&2; exit 1; }
	WRAPPER_DIR="$BUILD/tools/wrappers"
	mkdir -p "$WRAPPER_DIR"
	for tool in gcc g++; do
		name=cc
		[ "$tool" = "g++" ] && name=cxx
		cat > "$WRAPPER_DIR/$name" <<EOF
#!/bin/sh
has_c=0
for a in "\$@"; do
	[ "\$a" = "-c" ] && { has_c=1; break; }
done
if [ "\$has_c" = 1 ]; then
	exec "$BOOTLIN/bin/aarch64-buildroot-linux-musl-$tool" --sysroot="$SYSROOT" "\$@"
else
	exec "$BOOTLIN/bin/aarch64-buildroot-linux-musl-$tool" --sysroot="$SYSROOT" -Wl,-rpath-link,"$SYSROOT/usr/lib:$SYSROOT/lib" "\$@"
fi
EOF
		chmod +x "$WRAPPER_DIR/$name"
	done
	export CC_aarch64_unknown_linux_musl="$WRAPPER_DIR/cc"
	export CXX_aarch64_unknown_linux_musl="$WRAPPER_DIR/cxx"
	export AR_aarch64_unknown_linux_musl="$BOOTLIN/bin/aarch64-buildroot-linux-musl-ar"
	export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER="$WRAPPER_DIR/cc"
	STRIP_TOOL="$BOOTLIN/bin/aarch64-buildroot-linux-musl-strip"
	READELF_TOOL="$BOOTLIN/bin/aarch64-buildroot-linux-musl-readelf"
	;;
esac

# Device-specific changes live in patches/ and are applied to a private copy of
# the shell tree, so the shared sources under $ROOT/shell stay untouched.
PATCHED="$BUILD/shell-zuk-z2-plus"
rm -rf "$PATCHED"
mkdir -p "$PATCHED/shell"
tar --exclude=./target -C "$ROOT/shell" -cf - . | tar -C "$PATCHED/shell" -xf -
for p in "$SCRIPT_DIR"/patches/*.patch; do
	[ -e "$p" ] || continue
	echo "Applying $(basename "$p")"
	patch -d "$PATCHED" -p1 -s < "$p"
done

echo "Building cheip-shell with FEATURES=$FEATURES ..."
cd "$PATCHED/shell"
cargo build --frozen --release \
	--target aarch64-unknown-linux-musl \
	--no-default-features --features "$FEATURES" \
	--bin cheip-shell

BIN="$CARGO_TARGET_DIR/aarch64-unknown-linux-musl/release/cheip-shell"
cp "$BIN" "$OUT"
"$STRIP_TOOL" "$OUT"
file "$OUT"
if [ -x "$READELF_TOOL" ]; then
	"$READELF_TOOL" -d "$OUT" | grep -E 'NEEDED|INTERP' || true
fi
echo "Built $OUT ($(du -h "$OUT" | awk '{print $1}'))"
