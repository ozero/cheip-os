<h1 align="center">Cheip OS on the Samsung Galaxy S8</h1>

<p align="center"><code>samsung-dreamlte</code> · SM-G950F · Exynos 8895 · Mali-G71 · 4 GB RAM</p>

<p align="center">
  <img src="screens/home.webp" width="23%" alt="Home screen on the Galaxy S8">
  <img src="screens/shade.webp" width="23%" alt="Quick settings and notifications">
  <img src="screens/settings.webp" width="23%" alt="Settings: battery 70 %, charging, 50 GB of storage">
  <img src="screens/about.webp" width="23%" alt="About phone: Cheip OS 0.6.46, Samsung Galaxy S8 (SM-G950F)">
</p>

<p align="center"><i>Taken from the phone's own display buffer.</i></p>

A 2017 flagship on Linux 7.4. Cheip OS starts by itself from Samsung's bootloader, the kernel drives the panel at
1440×2960 and the interface runs on the GPU.

> [!NOTE]
> There is no image to download yet: [`build.sh`](build.sh) builds the kernel, the rescue system and the root filesystem.
> The chips' firmware is not in them: the phone takes it from its own system partition.

## What works

| | Hardware | Notes |
|:-:|---|---|
| ✅ | Boot, display, touch | 1440×2960 at 60 Hz, about 25 s from restart to the network |
| ✅ | GPU | Mali-G71, panfrost, OpenGL ES 3.1 |
| ✅ | Wi-Fi | BCM4361, 5 GHz, the phone's own factory address |
| ✅ | Bluetooth | turns on and finds devices, factory address; audio not tried |
| ✅ | Speaker, microphone, volume | a tone played by the phone, measured with its own microphone |
| ✅ | Cameras | rear S5K2L2 and front S5K3H1, 30 frames per second through libcamera's software ISP; rear autofocus |
| ✅ | Sensors | accelerometer, light, proximity and pressure behind the BCM4774 hub |
| ✅ | Battery, charging, USB network, Power key | |
| ✅ | Wireless charging | Qi at 5 V, 0.9 A in, 0.6 A when the battery is at 38 °C; no 9 V fast mode |
| ☑️ | Vibration, video decoder, USB-C DisplayPort, notification light, Home key under the screen | have drivers, not tried through Cheip OS |
| ☑️ | Auto-rotate, adaptive brightness | the shell gets the sensors, the result is not checked |
| ❌ | Android apps | the kernel has no binder yet: in 7.4 it is written in Rust |
| ❌ | Calls, messages, mobile data, GPS | no driver for the Shannon modem |
| ❌ | Deep sleep, headphone jack, fingerprint, NFC, flashlight in the shell | not done |

✅ checked under Cheip OS · ☑️ there, not yet checked through the Cheip OS apps · ❌ missing

## Install

Draft: **there is no image to download yet**, and it was done only on the porter's phone, which already ran Linux. The
Heimdall step and a first install on a phone with Android are not tested. Everything on the phone is erased, and an
unlocked bootloader trips Knox for good. Only the Exynos **SM-G950F**.

1. Back up the `EFS` partition (the IMEI and the addresses of the radios) and charge to at least 50 %.
2. Unlock the bootloader: *OEM unlock* in the developer options.
3. Build, as root on aarch64 Alpine (a container is fine, the command is at the top of
   `build.sh`):

   ```sh
   LOCAL=<dir with authorized_keys> sh devices/samsung-dreamlte/build.sh out
   ```

4. Download mode: with the phone off, hold Volume Down + Bixby + Power, then Volume Up.

   ```sh
   heimdall flash --BOOT out/boot.img --RECOVERY out/recovery.img
   ```

5. Start the recovery: Volume Up + Bixby + Power. It is a small system of its own, reachable over the cable with the key
   you gave as `authorized_keys`: `ssh root@192.168.7.2`.
6. The system is a file on `USERDATA`, `linux/rootfs-cheip.img`: an ext4 image with `rootfs.tar.gz` unpacked in it. On a
   computer with Linux:

   ```sh
   truncate -s 16G rootfs-cheip.img && mkfs.ext4 -L cheip rootfs-cheip.img
   mount -o loop rootfs-cheip.img /mnt && tar --numeric-owner -xzf rootfs.tar.gz -C /mnt && umount /mnt
   ```

   `USERDATA` must be an unencrypted ext4 filesystem.
7. Press Power in the recovery: Cheip OS starts.

Never write to `BOOTLOADER`, `PARAM`, `EFS`, `CPEFS` or `RADIO`, and leave `SYSTEM` as it is. Back to Android: flash the stock firmware from Download
mode.

### When it does not start

BOOT's initramfs restarts into the recovery when it cannot mount the system. There, `mount-system` checks both
filesystems and mounts them, Power starts the system, Volume Down turns the phone off.

## Firmware

The firmware of the chips is Samsung's and Broadcom's, so it is not in the images. Every S8 has it in its own `SYSTEM`
partition, which the installation leaves alone: at the first start `s8-firmware` copies Wi-Fi, Bluetooth, sound, video and
camera files from there, before the drivers load. The paths are those of the stock system and of LineageOS (tried with
LineageOS 20). **Do not erase `SYSTEM`.**

Two files are not in `SYSTEM` but inside Samsung's kernel: the sensor hub's program and the CPU clock plugin. `rootfs.sh`
takes them from Samsung's published kernel source, by commit and hash.

Not every S8 is the same inside:

- **Wi-Fi and Bluetooth module**, Semco or Murata in several revisions, each with a calibration of its own. The driver
  reads the module's id and takes the file that belongs to it (0085), as Samsung's does. Tried on module `8233` (Semco
  r02j); the others follow Samsung's table and wait for a phone that has one: `dmesg | grep module-` shows the id.
- **Cameras.** Rear Samsung S5K2L2 and front Samsung S5K3H1 work. Phones with a Sony IMX333 or IMX320 have no driver for
  it yet.

`build.sh` needs nothing from a phone. For an image of your own, `LOCAL=<dir>` adds `authorized_keys` (your ssh key),
`*.nmconnection` (Wi-Fi networks) and `cheip-skia/` (below).

## Kernel

Linux 7.4 with [`kernel/`](kernel) in order and `config-samsung-dreamlte.aarch64`. Patches 0001 to 0053 are from the
Galaxy S8+ port [exynos8895-mainline](https://github.com/proshiv85-byte/exynos8895-mainline) by proshiv85-byte, brought to
7.4; `build.sh` also takes the shim for Samsung's bootloader from there. The rest is for the S8: touchscreen, microphone,
DisplayPort, sensor hub, vibration, both cameras.

### Likely useful on other Exynos 8895 phones (S8+, Note 8)

- **A core turned off does not come back.** After `CPU_OFF` it is lost until the next restart, and `cheip-helper` turns
  cores off with the screen. The kernel offers no `online` files here (0082).
- **The bootloader takes a restart for a power-off** unless a register says otherwise: on battery the phone stays off
  (0083).
- **A touchscreen with a key on it** is taken for a keypad by the shell, and touches do not reset the screen timeout
  (0084).
- **No scan of the I2C buses.** The shell probes every address 40 s after its start. Here that is minutes of bus timeouts
  next to the PMIC and the charger: `s8-fix-helper` turns it off after every update.

Samsung's bootloader wants a table with a device tree (DTBH) in every boot image. `boot/mkdtbh.py` makes one with no more
than it looks for; the kernel uses its own device tree.

## GPU

The released 64-bit shell draws with FemtoVG. Page flips on the home screen at 1440×2960:

| | quick settings | pages |
|---|---|---|
| released shell | 30 | 38 to 52 |
| shell built with Skia (`--features device-skia`) and the patches used on the Redmi 9A port | 60 | 56 to 60 |

`shell.env` uses a Skia build from `/opt/cheip-skia/cheip-shell` when `/opt/cheip-skia/version` names the installed
version, so an update never leaves an old shell running.

## What the folder adds to the system

`rootfs.sh` puts [`overlay/`](overlay) over the packages: `s8-power` (memory and bus speed, keeps the battery between 40
and 80 %), `s8-sensorhubd` with `s8-sensor-proxy` (the hub's sensors as `net.hadess.SensorProxy`), `s8-firmware` (above), `s8-mac` (the factory
Wi-Fi and Bluetooth addresses, read from this phone's own EFS at every start, never written), `s8-audio`. It is not a
`cheip-device` package yet, so these files do not come with system updates.

## Known traps

- The battery is kept between 40 and 80 %: plugged in at 60 % the phone runs from the cable and does not charge.
- The memory clock must stay at or below 1794 MHz: the next level hangs the phone.
