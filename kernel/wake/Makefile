obj-m := cheip_wake.o
# the phone kernel (Alpine clang) has the global stack canary, not the
# per-task one this compiler would pick: no stack protector in this module
ccflags-y += -fno-stack-protector
# Built like kernel/ssd, against the phone's kernel tree (Alpine clang:
# make -C <linux> M=$PWD ARCH=arm LLVM=1 modules), then
# llvm-strip --strip-debug -R .BTF -R .BTF.ext -R .BTF.base cheip_wake.ko
# and copied to kernel/prebuilt/<version>/
