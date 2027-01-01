# Kernel patches for the OnePlus Nord 2 5G (`oneplus-denniz`)

These patches apply on top of the MT6893 mainline port tree:

- Base: `https://github.com/tupo-not/linux.git`
- Branch: `7.3.3-mt6893-infinix-x6710`
- Commit: `20cad468a6a9e4d326a896fcfe524b30a451bb47`

```sh
git clone -b 7.3.3-mt6893-infinix-x6710 https://github.com/tupo-not/linux.git linux-mt6893
cd linux-mt6893
for p in ../../devices/oneplus-denniz/kernel/[0-9]*.patch; do git apply "$p"; done
make ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu- O=../build denniz_defconfig
make ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu- O=../build Image.gz dtbs
```

The resulting DTB is `mt6893-oneplus-denniz.dtb`. It must be compiled with
`-@` (symbols kept) and packed together with the kernel into a boot image
(`--base 0x40000000 --kernel_offset 0x0 --tags_offset 0x07c80000
--dtb_offset 0x07c80000 --pagesize 2048 --header_version 2`). The stock
signed dtbo (`dtbo` partition) must remain flashed: LK applies dtbo entry 2
on top of this DTB, and the DTS carries the dummy labels its fixups need.

The boot image currently used during bring-up also contains a small
busybox initramfs that exposes a root shell on the USB ACM port
(`/dev/ttyACM0` on the host) and an RNDIS network interface. It is not
part of this directory yet; postmarketOS integration comes next.
