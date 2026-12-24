#!/bin/sh
# Cross-compile the shell for Snapdragon 660 (ARMv8.0-A Kryo 260) with Skia:
# scripts/cross-env.sh compiles aarch64 with -mcpu=cortex-a55 (ARMv8.2-A),
# which causes SIGILL on Kryo 260 cores. Build for generic aarch64 instead.
# Usage: cross-shell-aarch64.sh SYSROOT OUT [strip]
set -e
SYSROOT=$(readlink -f "$1"); OUT=$(realpath -m "$2")
T=aarch64-alpine-linux-musl
for c in clang clang++; do
	o=/tmp/cc-lavender; [ "$c" = clang++ ] && o=/tmp/cxx-lavender
	cat > "$o" <<EOF
#!/bin/sh
for a do shift; case "\$a" in --target=*|-march=*|-mfpu=*|-mcpu=*) ;; *) set -- "\$@" "\$a" ;; esac; done
# libstdc++ 15 constexpr math functions with 128-bit long double: an error
# only in this older host clang
exec $c --target=$T --sysroot=$SYSROOT -fuse-ld=lld -Wno-invalid-constexpr "\$@"
EOF
	chmod +x "$o"
done
export CC_aarch64_unknown_linux_musl=/tmp/cc-lavender
export CXX_aarch64_unknown_linux_musl=/tmp/cxx-lavender
export AR_aarch64_unknown_linux_musl=llvm-ar
# Skia's own build calls plain clang unless told otherwise
export CLANGCC=/tmp/cc-lavender CLANGCXX=/tmp/cxx-lavender
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=/tmp/cc-lavender
export RUSTFLAGS="-C target-feature=-crt-static"
export CARGO_PROFILE_RELEASE_STRIP=false
export PKG_CONFIG_ALLOW_CROSS=1 PKG_CONFIG_SYSROOT_DIR=$SYSROOT
export PKG_CONFIG_LIBDIR=$SYSROOT/usr/lib/pkgconfig:$SYSROOT/usr/share/pkgconfig
export SDKTARGETSYSROOT=$SYSROOT
export BINDGEN_EXTRA_CLANG_ARGS="--target=$T --sysroot=$SYSROOT -Wno-invalid-constexpr"
cd "$(dirname "$0")/../../../shell"
cargo build --release --target aarch64-unknown-linux-musl --no-default-features --features "${CHEIP_FEATURES:-device-skia}" --bin cheip-shell
B=target/aarch64-unknown-linux-musl/release/cheip-shell
cp "$B" "$OUT"
[ "${3:-}" = strip ] && llvm-strip "$OUT"
file "$OUT"
