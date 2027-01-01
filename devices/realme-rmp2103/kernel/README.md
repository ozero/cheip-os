# Kernel for the realme Pad RMP2103

The port builds mainline Linux 7.4.0-rc6 from mt6768-mainline/linux at one
pinned commit. `build.sh` fetches that commit, checks its sha512 against the
value in the APKBUILD, adds the patches in this folder and the config, then
builds `linux-realme-rmp2103`.

- Repository: https://github.com/mt6768-mainline/linux
- Commit: `3691632d783d102dda1b201378ad84b2cc276d45` (branch `cleanup`, 7.4.0-rc6)
- Tarball: https://github.com/mt6768-mainline/linux/archive/3691632d783d102dda1b201378ad84b2cc276d45.tar.gz
- sha512: `b741a3ff56b45f6f818be7f0cacab50f20dd3ffe637d6392731094dab06b212173dad337a65d11100b318df564b014deca024327fc5e9a43c6cbc037f74dad54`
- Config: `config-realme-rmp2103.aarch64` (arm64 defconfig plus the options in `config-additions`)
- Boot image: `boot.img`

`build.sh` fetches the commit with `git fetch --depth 1` and packs it with
`git archive --format=tar --prefix=linux-<commit>/ FETCH_HEAD | gzip -cn`,
the same bytes GitHub serves. It stops if the sha512 differs from the APKBUILD
value, and it removes and fetches again a cached tarball with the wrong hash.

Patches in this folder, applied in order:

| Patch | What it does |
|---|---|
| `0001-fs-pstore-blk-wait-for-block-device.patch` | Wait for the block device before pstore_blk opens it |
| `0002-fs-pstore-zone-flush-buffered-log-after-recovery.patch` | Flush dirty pstore zones after recovery |
| `0003-soc-mediatek-mtk-dvfsrc-continue-when-smc-init-fails.patch` | Let mtk-dvfsrc continue when the SMC init returns -1 |
| `0004-drm-panel-himax-hx83102-add-realme-rmp2103-hx83.patch` | Panel entry for the Himax HX83 on this tablet |
| `0005-backlight-add-sgm37604a-driver.patch` | SGM37604A backlight driver from the experiments; the working backlight is the panel DCS one, see README |
| `0006-input-touchscreen-himax-hx83102e.patch` | Himax HX83102E touchscreen driver on SPI2 (E112: defers empty-frame release 20 ms) |
| `0007-arm64-dts-mediatek-add-realme-rmp2103.patch` | Board DTS for the realme Pad RMP2103 |

The stock tree is Android 11, kernel 4.14.186. Realme's `ro.boot.hardware` says
`mt8786` and `ro.board.platform` says `mt6768`, so the mainline work follows
`mt6768`.

Rules from `docs/PORTING.md`:

- One change per boot, so a broken boot names one patch.
- A header in each patch says what it does and why.
- A driver that can crash the boot goes behind a module parameter, off by default.
- No vendor blobs in git.

The rest of this file is the bring-up history from 2026-12-14. The tablet boots
Cheip OS with these patches now; see `../README.md` for the current state.

## Bring-up build of 2026-12-14: Image, DTB and boot image

The kernel builds with our board file, with the cross compiler already in WSL
(`aarch64-linux-gnu-gcc`) and plain `defconfig`:

```sh
# once: our dtb in the mediatek Makefile (append, never inside a continuation)
printf '\ndtb-$(CONFIG_ARCH_MEDIATEK) += mt6768-realme-rmp2103.dtb\n' \
    >> arch/arm64/boot/dts/mediatek/Makefile

make ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu- O=/tmp/build defconfig
make ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu- O=/tmp/build -j16 Image \
    arch/arm64/boot/dts/mediatek/mt6768-realme-rmp2103.dtb
```

Results:

| Artefact | Size | Check |
|---|---|---|
| `arch/arm64/boot/Image` | 44.894.720 B | `file`: Linux kernel ARM64 boot executable, 4K pages |
| `mt6768-realme-rmp2103.dtb` | 54.149 B | model, panel `disabled`, eMMC `okay` |
| `boot-rmp2103.img` | 16.250.880 B | header v2, kernel gzip 15,5 MB, ramdisk gzip 700 KB, dtb 54.190 |

The boot image was packed with `tools/mkbootimg.py`, the stock ramdisk from the
factory `boot.img` and the stock cmdline. It fits: the `boot` partition is
32 MB. It has **not been flashed** and never booted.

Copy of the three files: `backups/realme Pad RMP2103/build-2026-12-14/`.

Known gap: the `defconfig` kernel is a generic arm64 build. Before any flash it
needs the MT6768 options checked in `config-additions` and a ramdisk that can
actually start (`mkinitfs`/postmarketOS), not the Android one.

## config-additions: the MT6768 options (2026-12-14)

`config-additions` holds the options the tablet needs on top of arm64
`defconfig`. **27 options**, after removing the 24 that plain `defconfig` already
builds in (`ARCH_MEDIATEK`, MT6768 clocks and pinctrl, MTK_PMIC_WRAP,
MTK_SCPSYS, MTK_IOMMU, MTK_SMI, 8250 + MT6577, I2C_MT65XX, MMC_MTK, ext4,
USB_MTU3, PHY_MTK_TPHY, MFD_MT6397, REGULATOR_MT6358, INPUT...). Every symbol
left was checked to exist in branch `cleanup` and to end as `=y`:

| Block | What it turns on |
|---|---|
| SoC base | clock MT6768, pinctrl, pwrap, scpsys, mmsys, cmdq, devapc, cpufreq, thermal |
| Console | 8250 + mt6577 UART, the only way to see a boot |
| I2C | mt65xx: touch, chargers, PD controller and amps all sit there |
| Display | DRM + DRM_MEDIATEK, panels HX83102 / HX83112B / NT36523, IOMMU, SMI, PWM backlight |
| GPU | DRM_PANFROST (Mali-G52 is Bifrost) |
| mt6358 | MFD_MT6397, regulators, RTC, fuel gauge, PMIC keys, audio codec |
| Touch | Himax HX83112B and Himax HX83102E (the live touch is HX83102E, driver in patch 0006) |
| Storage | MMC + MMC_MTK, ext4 |
| USB | USB_MTU3 + PHY_MTK_TPHY |
| Log | PSTORE_RAM + PSTORE_CONSOLE + PSTORE_PMSG: keep the boot log in RAM |

How they are applied (a plain `cat >> .config` is not enough: symbols that
`defconfig` already set to `m` stay modules and pull their dependents down):

```sh
make ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu- O=$HOME/build defconfig
for s in $(grep '^CONFIG' kernel/config-additions | sed 's/CONFIG_//; s/=.*//'); do
    ./scripts/config --file $HOME/build/.config --enable "$s"
done
make ARCH=arm64 CROSS_COMPILE=aarch64-linux-gnu- O=$HOME/build olddefconfig
```

Two dependencies had to be added because of that: `CONFIG_MTK_MMSYS=y` (without
it `DRM_MEDIATEK` stays `m`) and `CONFIG_SOUND=y` (without it `SND`, `SND_SOC`
and `SND_SOC_MT6358` stay `m`).

Result of the final build (24 options):

| Artefact | Size |
|---|---|
| `Image` | 46.553.600 B |
| `mt6768-realme-rmp2103.dtb` | 54.149 B |
| boot image (kernel gzip 16.214.911 B + initramfs + dtb) | 17.291.264 B of 33.554.432 |

`0` errors and `0` warnings in the build log. Drivers found in `System.map`:
`panfrost_driver`, `mtk_dsi_driver`, `mtk_drm_driver`, `mt6358_gauge_driver`,
`goodix_ts_probe`, `hx83112b`, `mt6358_regulator`.

Copy: `backups/realme Pad RMP2103/build-2026-12-14-config/` (`Image`, `dtb`,
`boot-rmp2103-pmos.img` and the final `kernel.config`). Nothing flashed.
