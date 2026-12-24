# Lenovo ZUK Z2 Plus (`zuk-z2-plus`, Z2131/Z2132)

Cheip OS port for the Lenovo ZUK Z2 Plus (`qcom,msm8996`, Snapdragon 820, 4 GB RAM, Adreno 530).

## Companion Repositories

- **Mainline kernel (`msm8996-stable-6.19.y`):** `zuk-z2_plus-mainline-linux`
- **Pristine Alpine rootfs & initramfs builder (Cheip OS only, no Phosh/pmOS):** `zuk-z2_plus-alpine-rootfs`
- **Cheip OS shell & device integration:** this repository (`devices/zuk-z2-plus/`)

## Working Hardware

- **Display:** 1080×1920 @ 60 Hz Tianma OTM1901A DSI video-mode panel (`rotation = <180>`), full DRM DPMS power-off/on (`card0-DSI-1/dpms = Off`, DSI/MDP5/GPU suspended on sleep)
- **Backlight:** PMI8994 LPG channel 4 (`0xb400`) PWM on `MPP1` (`pwm-backlight` in 6.19 DTS, with GPIO fallback on `pmic@2:mpps@a000` line 0 in `cheip-helper`)
- **GPU:** Adreno 530 (`freedreno` / Mesa Gallium) driving `cheip-shell` at 60 Hz via `SLINT_BACKEND=linuxkms-skia-opengl` (`SLINT_SCALE_FACTOR=3`)
- **Touchscreen:** Goodix GT915L (`goodix,gt9110` @ `0x5d`, 10-point multitouch)
- **Buttons:** Power (`pm8941_pwrkey`), Volume Down (`pm8941_resin`), Volume Up & Home (`gpio-keys`)
- **Wi-Fi:** QCA6174 PCIe (`ath10k_pci`) via NetworkManager + `wpa_supplicant`
- **Battery & Charging:** PMI8996 rev3 fuel gauge (`qcom-battery`) and SMBCHG USB charger
- **Browser:** `cheip-web` (GTK4 + WebKitGTK 6.0) with the WebKit `bwrap` sandbox automatically disabled by `run-cheip.sh` when unprivileged user namespaces fail (chroot)
- **USB:** DWC3 peripheral gadget (CDC-ACM serial console + ECM Ethernet)

## Building & Staging (`aarch64-unknown-linux-musl`)

```sh
# Cross-compile cheip-shell with Skia OpenGL (default) or FemtoVG (FEATURES=device)
./devices/zuk-z2-plus/build-cheip-shell.sh

# Stage a root-owned tarball ready to extract into the Alpine rootfs
./devices/zuk-z2-plus/stage-cheip-bundle.sh
```

## Device-specific changes to shared code

Nothing outside `devices/zuk-z2-plus/` is modified for this port:

- `patches/0001-shell-drm-dpms-panel-power.patch` adds DRM DPMS panel power-off/on to `shell/` (linuxkms backend and `system::set_screen`). `build-cheip-shell.sh` applies every `patches/*.patch` to a private copy of `shell/` in the build directory before compiling.
- The `cheip-web` sandbox fallback lives in `run-cheip.sh`, which exports `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1` when `bwrap` cannot create a user namespace.
