# Google Pixel 3a XL (`google-bonito`)

SDM670 (Snapdragon 670), 4 GB RAM, 64 GB storage, Adreno 615, 1080×2160
OLED, A/B slots, no microSD. 64-bit (aarch64). The kernel is the
postmarketOS mainline one (`linux-postmarketos-qcom-sdm670`), with no
patches here. The stock bootloader starts the boot image directly: no lk2nd.

Status: `port` (12/2026), tried on one phone. The screen, touch, buttons,
vibration, the flashlight, Wi-Fi, both speakers, wired headphones, the
microphone and hardware video decoding (Venus, used by the browser) work.
Recordings start with a short click (a setting the kernel's device tree
lacks). Both
cameras give pictures, but upside down (a Camera app bug,
[#265](https://github.com/cheipstudio-cmyk/cheip-os/issues/265)) and only
for a while (see Known problems). Sleep works when started by hand; the shell
has not yet put the phone to sleep through the helper below. Calls, SMS and
mobile data (4G) work with a SIM card. Android apps (Waydroid) open and
answer touches, drawn with software graphics, but have no sound and no
video picture: Cheip OS has neither yet
([#295](https://github.com/cheipstudio-cmyk/cheip-os/issues/295)). Their message
boxes and menus show only with the shell fix in
[#294](https://github.com/cheipstudio-cmyk/cheip-os/pull/294). The light, motion and
proximity sensors work: adaptive brightness and auto-rotate follow them.
Nothing in Cheip OS reads the proximity sensor yet, and there is no compass
(see Sensors below). Bluetooth works: a headset pairs and plays music from
Cheip OS's own apps, but the shell follows it only after a restart, and web
pages play no sound to it
([#297](https://github.com/cheipstudio-cmyk/cheip-os/issues/297)).

**Two screens.** The phone was sold with a Samsung (`sofef00`) or a Tianma
(`nt37700f`) screen, each with its own kernel. This port builds the Samsung
one. To see which one a phone has, start any Nura boot image from memory and
read `msm_drm.dsi_display0` in `/proc/cmdline` from its debug shell
([Nura wiki](https://wiki.postmarketos.org/wiki/Google_Pixel_3a_XL_(google-bonito))).

## Install

Cheip OS replaces Android: everything on the phone is erased. Back up
first. Never write to the `modem`, `persist` or bootloader partitions.

1. Unlock the bootloader: Developer options, *OEM unlocking*, then
   `fastboot flashing unlock`. Phones sold by Verizon cannot be unlocked.
2. Start fastboot: with the phone off, hold Volume Down + Power.
3. Unpack the system (`xz -dk google-bonito.img.xz`) and write both files:

   ```
   fastboot flash boot google-bonito-boot.img
   fastboot flash userdata google-bonito.img
   fastboot reboot
   ```

Back to Android: flash Google's
[factory image](https://developers.google.com/android/images#bonito).

No login and a black screen? Hold Volume Up while the phone starts: that
gives the postmarketOS debug shell over USB (`telnet 172.16.42.1`).

## What's here

- [`device.json`](device.json): status and what works.
- [`build.sh`](build.sh): picks the Samsung-screen kernel for the image.
- [`install.json`](install.json): the same install steps, for the web installer.
- [`pkg/`](pkg): the `cheip-device-google-bonito` package. At the first
  start it grows the file system to the whole storage (in some images Nura's
  startup grows only the partition). At every start it switches the sound on
  and then follows the headphone plug: music always goes to both outputs, and
  the speakers are off while a plug is in, so a song carries on. Ringtones and
  alarms then play only in the headphones. One volume moves everything, one
  app can play at a time. The package also brings OpenRC in before the shell:
  without that, the Cheip services are installed but never start.
- Sensors: they sit behind the audio DSP. The package pulls in
  `iio-sensor-proxy` (with `libssc`, which talks to the DSP's sensor core)
  and its install scripts start it at boot. postmarketOS's own rule offers
  it the light sensor and the compass;
  [`pkg/81-bonito-sensors.rules`](pkg/81-bonito-sensors.rules) adds the
  motion and proximity sensors (their axes need no mount matrix). The
  shell's adaptive brightness and auto-rotate follow them. The proximity
  sensor answers (near, far), but nothing in Cheip OS reads it yet. No
  compass: `iio-sensor-proxy` asks the DSP for a rotation vector (`rotv`),
  which this setup does not offer. On a phone that gets the package as an
  update, the sensors show up after the next restart (the rules need the
  DSP device found again). Not tried yet: the sensors after sleep, when
  `cheip-sleep` has stopped `hexagonrpcd`.
- [`pkg/shell.env`](pkg/shell.env): tells the shell that it draws with the GPU
  (`CHEIP_RENDERER=gpu`; its linuxkms-femtovg backend does not say so). Without
  it apps' pictures go through the processor and Cheip Web drew everything on
  the CPU: YouTube stuttered full screen. With it, videos play smoothly.
- [`pkg/bonito-android.start`](pkg/bonito-android.start): what Android apps
  need here, at every start. It tells the shell that the GPU's memory is the
  RAM (`/run/cheip-vram`): with the Lumia's 64 MB the shell took its own
  300 MB of GPU buffers for a full memory and shut Android down. It keeps
  Android on software graphics (`/var/lib/cheip/android-soft`): on the GPU
  its windows never show up in the shell. And it gives Android a start-up
  line with `androidboot.mode=normal`: switched on by its charger, the phone
  says `charger`, and Android then shows only a charging screen.
- Cameras: the package pulls in libcamera, whose software ISP does the
  colours on the GPU. Rear Sony IMX363: photos 4024×3024; front IMX355:
  3272×2464; the viewfinder runs at about 30 frames a second, video
  (960×1280, H.264 on the processor) at about 16. No autofocus: the lens
  motor (LC898219XI) answers, libcamera has no focus for it. The white
  balance needs about two seconds after each start of a camera, so a photo
  taken at once is greenish. The Camera app turns the picture clockwise by the
  sensor's `rotation`, which the kernel defines counter-clockwise: both
  cameras show it upside down until
  [#265](https://github.com/cheipstudio-cmyk/cheip-os/issues/265) is fixed.
- [`pkg/cheip-sleep`](pkg/cheip-sleep): the automatic sleep (suspend-to-idle)
  the shell asks for after 30 s with the screen off. The alarm clock chip
  wakes the phone; the power button and the cable are wake-up sources too,
  not tried yet. Two things it takes care of: the sensors live in the audio DSP and talk to `hexagonrpcd`, which
  stops before sleeping (frozen, it made the DSP crash on waking, and the
  sound card was gone until a restart); and waking turns the panel back on
  at full brightness, so the helper turns it off again unless the power
  button woke the phone. It stays awake on a cable, with a SIM card in
  (whether a call can wake the phone has not been tried), while sound plays
  or the flashlight is on. Log: `/var/log/cheip-sleep.log`.

## Known problems

- After a restart the battery's charging status is wrong until the cable is
  plugged in or pulled out once: "discharging" on the cable, "charging" on
  the battery. The fuel gauge driver (`qcom_fg`) takes the charger's status
  only from the charger's first change, and before that it guesses from the
  current with the sign the wrong way round for this PMIC. Reading the
  charger's status once when the driver starts should fix it (not tried:
  it needs a kernel built here or a fixed postmarketOS kernel). Reported:
  [sdm670-mainline#13](https://gitlab.com/sdm670-mainline/linux/-/work_items/13).
- The camera picture stops after some seconds to a minute or two inside the
  Camera app; leaving the app and opening it again brings it back. All four
  raw buffers then stay queued in the kernel's camera driver (camss VFE 17x),
  which never looks at the overflow and violation bits it reads. Alone,
  without the app's drawing, the same pipeline ran 2 × 90 s without a stall.
  Reported: [sdm670-mainline#14](https://gitlab.com/sdm670-mainline/linux/-/work_items/14).
- At full charge the gauge shows 99% (the charger stops at 4.40 V).
- At start-up a Cheip OS script scans every I2C bus, the two camera buses
  too: the kernel log gets a burst of `i2c-qcom-cci ... timeout` lines.
  Harmless.
