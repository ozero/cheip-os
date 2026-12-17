obj-m := cheip_fwcache.o
# the phone kernel (Alpine clang) has the global stack canary, not the
# per-task one this compiler would pick: no stack protector in this module
ccflags-y += -fno-stack-protector
# Built against the phone's kernel tree (rm1027-build/ksrc/linux, prepared
# with Ubuntu 24.04's clang 18: build in an ubuntu:24.04 container with
# clang-18 lld-18 llvm-18 make dwarves, the tree mounted read-only:
# make -C <linux> M=$PWD ARCH=arm LLVM=1 modules), then
# llvm-strip --strip-debug -R .BTF -R .BTF.ext -R .BTF.base cheip_fwcache.ko
# and copied to kernel/prebuilt/<version>/
