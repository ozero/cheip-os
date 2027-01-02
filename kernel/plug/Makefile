obj-m := cheip_plug.o
# the phone kernel (Alpine clang) has the global stack canary, not the
# per-task one this compiler would pick: no stack protector in this module
ccflags-y += -fno-stack-protector
# Built like kernel/fwcache, against the phone's kernel tree (Ubuntu 24.04
# container with clang-18 lld-18 llvm-18 make dwarves python3, the tree
# mounted read-only: make -C <linux> M=$PWD ARCH=arm LLVM=1 modules), then
# llvm-strip --strip-debug -R .BTF -R .BTF.ext -R .BTF.base cheip_plug.ko
# and copied to kernel/prebuilt/<version>/
