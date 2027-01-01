# Samsung Galaxy Nexus (GT-I9250, samsung-maguro)

Cheip OS port of the Samsung Galaxy Nexus (GT-I9250, maguro, TI OMAP4460).
The folder contains the kernel patches, the pmaports device package and the
Cheip device package.

## Hardware

- TI OMAP4460: 2x Cortex-A9 at 1.2 GHz, PowerVR SGX540.
- 1 GB RAM, 16 or 32 GB eMMC (no microSD), 720x1280 Super AMOLED.
- TWL6030 PMIC and regulators, MAX17040 fuel gauge (shows full once the
  charger stops by itself at 4.15 V or more).
- Melfas MMS144 touchscreen on i2c3 (0x48).
- Broadcom BCM4330 Wi-Fi/Bluetooth on mmc5 (SDIO).
- CSR GSD4t GPS on UART1 (host-based: the host loads its code).
- Intel XMM6260 modem, Samsung S6E8AA0 panel.

## Kernel

`linux-postmarketos-omap` (mainline 7.1.x) plus:

- `kernel/0012-ARM-dts-omap4-add-Samsung-Galaxy-Nexus-maguro.patch`:
  the device tree. It keeps the `simple-framebuffer` that LK leaves at
  `0xbea70000` and disables the DSS target module so Linux does not
  reset the display. Boot with `clk_ignore_unused pd_ignore_unused`
  (already in `deviceinfo`).
- `kernel/0013-Input-mms114-add-MMS144-support.patch`: extends the
  mainline `mms114` driver with the MMS144 (6-byte events, reset shared
  with the IRQ, register-0 wake).
- `kernel/0014-brcmfmac-report-port-authorized.patch`: backport that
  reports `port_authorized` on BCM4330 4-way handshake offload so
  wpa_supplicant 2.12 completes WPA2-PSK connections.
- `kernel/0015-gnss-sirf-match-the-CSR-GSD4t.patch`: matches the CSR
  GSD4t in `gnss-sirf` (the port itself keeps UART1 as a plain tty:
  opening `/dev/gnss0` through `gnss-sirf` deadlocks on this chip).
- `kernel/config-additions`: simpledrm, MAX17040/GPIO charger, sensors,
  pstore/ramoops, USB configfs, syscon reboot mode and restart power-off.

The boot partition is **8 MiB**, so `boot.img` (kernel + DTB + initramfs)
must fit. `deviceinfo` sets `deviceinfo_create_initfs_extra="true"`:
`boot.img` carries only the minimal initramfs, and the extra one (udev,
fsck tools, on-screen keyboard, splash) lives in the `pmOS_boot`
partition inside `userdata`, where the first-stage init extracts it.
The rootfs itself goes to `userdata`, like other fastboot ports.

## Display

There is no free GPU driver for the SGX540. The shell uses
`SLINT_BACKEND=linuxkms-software` over the simpledrm device; expect slow
rendering at 720x1280.

## Touch

The MMS144 firmware (`mms144_ts_rev31.fw` / `rev32.fw`) is not packaged:
the vendor driver only reflashes when the version mismatches, so the
controller's own firmware should be enough for the first test.

## Wi-Fi

`firmware-samsung-maguro` provides the vendor NVRAM (`bcmdhd.cal`); the
Cheip device package exposes it under the `brcmfmac4330-sdio*.txt` names
that the mainline driver asks for. The firmware binary comes from the
AOSP Broadcom firmware package.

## GNSS

The CSR GSD4t (SiRFstarIV, host-based) is on UART1 (`/dev/ttyS0`). The
device tree routes RX on `mcspi1_cs1`, TX on `uart3_cts_rctx`, CTS/RTS on
`mcspi1_cs2`/`mcspi1_cs3` as the stock kernel does, and leaves
`GPS_PWR_EN` (GPIO 137, active low: 0 powers the receiver) and `GPS_nRST`
(GPIO 136) to userspace. The receiver is silent with plain power/reset and
UART reads: the GSD4t ROM waits for the host software to download the
tracker code over UART with CSR's proprietary protocol. There is no free
implementation of that host stack, so GPS does not work yet. Notes from
the stock HAL: 460800 baud with CRTSCTS, the RTS pad is pulled high as a
boot strap during reset, and the TWL6030 CLK32KG 32 kHz clock is on for
the receiver.

## Power off

OMAP4 cannot cut its own power; the TWL6030 rails are controlled by the
LOKE bootloader. The stock kernel writes a reboot flag to the last word
of the first SAR RAM bank (`0x4a326ff4`), then warm-resets the SoC.
The DTS describes the SAR RAM as a syscon with `syscon-reboot-mode`
(`"POFF"` on power off, `"NORM"` on restart) and `restart-poweroff`
does the reset. LOKE powers the phone off, or enters charger mode when
USB is connected.

## Missing

GNSS (proprietary host software), modem, camera, GPU (SGX540), sensors,
flashlight and the real panel backlight have no mainline driver or no free
userspace stack. Suspend and hardware video decoding are untested.
Calls/SMS are not expected.

## Build

With pmbootstrap set up:

```sh
PMOS_PASSWORD=... sh devices/samsung-maguro/build.sh
```

The script applies the patches to `linux-postmarketos-omap`, adds the
config options, copies the device package, builds the armv7 Cheip
packages when they are present and exports `boot.img` and
`samsung-maguro.img`.

The existing `Port images` workflow only builds aarch64 shells. In a
fork, `.github/workflows/samsung-maguro.yml` builds the armv7 shell,
the patched OMAP kernel and the image in GitHub Actions, and uploads
`boot.img` and the compressed rootfs. Run it from Actions > Samsung
Galaxy Nexus (armv7). The upstream pull request should carry only
`devices/samsung-maguro/` (and `site/devices.json`), not this workflow.

## Notes

Bring-up notes and the extracted stock firmware live outside the repo,
in `../samsung-maguro-dump/` (`PORT-NOTES.md`, `forward-port/`).
