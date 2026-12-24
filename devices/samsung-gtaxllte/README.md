# Samsung Galaxy Tab A 10.1 (2016) LTE — SM-T585 (`samsung-gtaxllte`)

**Status: port, stage 1 (first boot). Nothing is confirmed working yet.**

| | |
|---|---|
| SoC | Exynos 7870 (8x Cortex-A53), Mali-T830 MP1 |
| RAM | 2 GB |
| Screen | 1200x1920 |
| Kernel | `linux-postmarketos-exynos7870` 6.15 + `kernel/exynos7870-gtaxllte.dts` |
| Boot | Samsung S-Boot → `boot.img` (Exynos DT image) in `BOOT`, flashed with Heimdall |

## What is in this folder

- `kernel/exynos7870-gtaxllte.dts`: the tablet's mainline device tree. Stage 1
  describes only the bootloader framebuffer, eMMC, USB, buttons and the PMIC
  regulators those need. Facts come from the vendor (GPL) device tree
  `exynos7870-gtaxl_common.dtsi` / `exynos7870-gtaxllte_eur_open_05.dts`.
- `kernel/APKBUILD`: pmaports `linux-postmarketos-exynos7870` plus that DTS
  (pkgrel 100+ so it replaces the pmaports build).
- `pmaports/device-samsung-gtaxllte/`: the postmarketOS device package
  (`deviceinfo`, kernel command line).

## Bring-up order

1. Boot plain postmarketOS (console), reach `ssh user@172.16.42.1` over USB.
2. Touch (STM FTS, i2c `0x49`, IRQ `gpa0-4`).
3. SD card, battery/charger (SM5703), Wi-Fi (Qualcomm SDIO), GPU (Panfrost).
4. Cheip OS on top (needs an aarch64 build job).

One change per boot. Nothing writes to the tablet without asking its owner.
