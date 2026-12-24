#!/bin/sh
# A kernel update writes a fresh DTB: fix the touchscreen, add the charger and the LEDs again, turn the front camera.
/usr/libexec/cheip/rolex-touch-dtb || true
/usr/libexec/cheip/rolex-charger-dtb || true
/usr/libexec/cheip/rolex-leds-dtb || true
/usr/libexec/cheip/rolex-camera-dtb || true
exit 0
