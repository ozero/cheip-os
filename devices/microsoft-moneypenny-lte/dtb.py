#!/usr/bin/env python3
"""Lumia 636 (RM-1027) device tree, from the kernel's Lumia 630 DTB.

Usage: dtb.py qcom-msm8226-microsoft-moneypenny.dtb out.dtb

The 636 is the MSM8926 (LTE) member of the Lumia 630/635/636/638 family
("moneypenny"): same board as the 630, the SoC of the Lumia 735. Starting
from the moneypenny DTB that linux-postmarketos-qcom-msm8226 ships:

1. Model and compatible: "Microsoft Lumia 636", MSM8926 added. The
   "microsoft,moneypenny" compatible stays first (lk1st and the OTA
   manifest know it).
2. Modem PIL as in msm8926.dtsi: "qcom,msm8926-mss-pil", no ext-bhs-reg.
3. Touchscreen reset: the ACPI table (TSC1) drives GPIO 16 high 2 ms after
   the supplies come up. Booted straight from the UEFI nothing releases it
   and the Synaptics controller never answers on I2C. A gpio-hog keeps it
   high.
4. Accelerometer mount matrix: the KX022 sits turned 180 degrees from the
   735's (landscape came out upside down), so x and y read the other way.
   The moneypenny tree carries the 735's matrix; this one is the 735's
   turned half round.
5. Vibrator: the motor runs from LDO28 (regulator-haptic), the PMIC
   vibrator node is off.
6. BLSP1 QUP4 removed: nothing on that bus on the 636, and the boot I2C
   scan hung on it.
7. Boot framebuffer without its power domain, so a suspend leaves the
   display pipe running (cheip-sleepd only sleeps with it gone).
8. Backlight: the PMIC WLED, with the settings the UEFI left in it (needs
   the qcom-wled module).

Then scripts/dtb-lumia.py adds what every MSM8x26 Lumia needs (SMP through
the parking protocol, GPU, Wi-Fi, audio). The parking mailboxes in the 636
ACPI MADT are the 735's (0x301000 + n * 0x1000).

The edits are made on the stock tree, before dtb-lumia.py: decompiling a
patched DTB turns cpu-release-addr into a string and the phone boots on
one core.

Needs dtc 1.7.1 or later. 1.7.0 writes a string list as one string with \0
escapes ("1\00\00\0-1..."), and compiling that back reads "\00" + "0" as
one octal escape: the accelerometer's mount-matrix loses its "0"s and the
kxcjk-1013 probe fails with -EINVAL.
"""
import os
import re
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
LUMIA = os.path.join(HERE, "..", "..", "scripts", "dtb-lumia.py")

HOG = (
    "\t\t\ttouchscreen-reset-hog {\n"
    "\t\t\t\tgpio-hog;\n"
    "\t\t\t\tgpios = <0x10 0x00>;\n"
    "\t\t\t\toutput-high;\n"
    '\t\t\t\tline-name = "touchscreen-reset";\n'
    "\t\t\t};\n\n"
)


def replace_once(dts, old, new):
    if dts.count(old) != 1:
        raise SystemExit(f"expected exactly one {old!r} in the moneypenny DTB")
    return dts.replace(old, new)


def check_dtc():
    out = subprocess.run(["dtc", "--version"], check=True, capture_output=True, text=True).stdout
    m = re.search(r"(\d+)\.(\d+)\.(\d+)", out)
    if not m or tuple(map(int, m.groups())) < (1, 7, 1):
        raise SystemExit(f"dtc 1.7.1 or later needed (found: {out.strip()}), see the note on top")


def edit(dts):
    dts = replace_once(dts, 'model = "Nokia Lumia 630";', 'model = "Microsoft Lumia 636";')
    dts = replace_once(dts, 'compatible = "microsoft,moneypenny", "qcom,msm8226";',
                       'compatible = "microsoft,moneypenny", "qcom,msm8926", "qcom,msm8226";')
    dts = replace_once(dts, '"qcom,msm8226-mss-pil"', '"qcom,msm8926-mss-pil"')
    dts = replace_once(dts, "\t\t\tqcom,ext-bhs-reg = <0x4c 0x194>;\n", "")
    dts = replace_once(dts, 'mount-matrix = "1", "0", "0", "0", "-1", "0", "0", "0", "1";',
                       'mount-matrix = "-1", "0", "0", "0", "1", "0", "0", "0", "1";')
    # Vibrator: the motor hangs on PMIC LDO28, not on the PMIC's vibrator
    # output (the pm8xxx-vib driver sets its registers and the motor never
    # moves). Windows votes L28 at 1.81-2.0 V, 150 mA, to vibrate (ACPI PEP0,
    # \_SB.VIBP); regulator-haptic switches L28 on at 2.0 V instead
    ph = max(int(x, 16) for x in re.findall(r"phandle = <0x([0-9a-f]+)>", dts)) + 1
    dts = replace_once(dts, "\t\t\t\t\tl28 {\n", f"\t\t\t\t\tl28 {{\n\t\t\t\t\t\tphandle = <{ph:#x}>;\n")
    vib = dts.index("\t\t\t\tvibrator@c000 {")
    end = dts.index("\t\t\t\t};\n", vib)
    dts = dts[:vib] + dts[vib:end].replace('status = "okay";', 'status = "disabled";') + dts[end:]
    # Backlight: the PMIC's WLED (PM8226 at 0xd800, as ACPI's PMICWLED), so
    # Linux can dim it and switch it off with the screen; without it the
    # backlight stayed on as the UEFI left it, asleep too. The values are
    # the ones the UEFI set, read from the registers (12/11): boost limit
    # 525 mA, OVP 27 V, 800 kHz, two strings at 25 mA, CABC, 0x999 bright
    dts = replace_once(dts, "\t\t\t\tvibrator@c000 {",
                       "\t\t\t\twled@d800 {\n"
                       "\t\t\t\t\tcompatible = \"qcom,pm8941-wled\";\n"
                       "\t\t\t\t\treg = <0xd800>;\n"
                       "\t\t\t\t\tlabel = \"backlight\";\n"
                       "\t\t\t\t\tqcom,current-boost-limit = <0x20d>;\n"
                       "\t\t\t\t\tqcom,current-limit = <0x19>;\n"
                       "\t\t\t\t\tqcom,ovp = <0x1b>;\n"
                       "\t\t\t\t\tqcom,switching-freq = <0x320>;\n"
                       "\t\t\t\t\tqcom,num-strings = <0x02>;\n"
                       "\t\t\t\t\tqcom,cabc;\n"
                       "\t\t\t\t\tdefault-brightness = <0x999>;\n"
                       "\t\t\t\t};\n\n"
                       "\t\t\t\tvibrator@c000 {")
    dts = replace_once(dts, "\tsoc {\n",
                       "\tvibrator {\n\t\tcompatible = \"regulator-haptic\";\n"
                       f"\t\thaptic-supply = <{ph:#x}>;\n"
                       "\t\tmin-microvolt = <0x1e8480>;\n\t\tmax-microvolt = <0x1e8480>;\n\t};\n\n\tsoc {\n")
    # BLSP1 QUP4: dtb-lumia.py turns it on for the 735's light and proximity
    # sensor. The 636 has none there (ACPI lists only an unused PM3P stub),
    # and the first read on that bus never returns: the boot I2C scan hung in
    # qup_i2c_wait_for_complete for good. Without the node it stays off
    # (dtb-lumia.py then prints "i2c f9926000 not enabled")
    start = dts.index("\t\ti2c@f9926000 {\n")
    end = dts.index("\n\t\t};\n", start) + len("\n\t\t};\n")
    dts = dts[:start] + dts[end:]
    # Boot framebuffer: no power domain. Its MDSS domain is the one the
    # screen runs on (the pipe the UEFI left running), and with the
    # framebuffer in it the kernel switched it off in every suspend: the
    # display pipe and DSI lost their setup and the screen stayed black
    # after waking (12/11). Without a device in it the domain stays on
    # (pd_ignore_unused keeps it on at boot as well)
    fb = dts.index("\t\tframebuffer@3200000 {\n\t\t\tcompatible = \"simple-framebuffer\";")
    end = dts.index("\t\t};\n", fb)
    if dts[fb:end].count("\t\t\tpower-domains = <0x02 0x01>;\n") != 1:
        raise SystemExit("expected the MDSS power domain in the boot framebuffer node")
    dts = dts[:fb] + dts[fb:end].replace("\t\t\tpower-domains = <0x02 0x01>;\n", "") + dts[end:]
    anchor = "\t\t\ttouchscreen-default-state {"
    return replace_once(dts, anchor, HOG + anchor)


def main():
    src, dst = sys.argv[1], sys.argv[2]
    check_dtc()
    dts = subprocess.run(["dtc", "-q", "-I", "dtb", "-O", "dts", src],
                         check=True, capture_output=True, text=True).stdout
    with tempfile.TemporaryDirectory() as t:
        stock = os.path.join(t, "rm1027.dtb")
        subprocess.run(["dtc", "-q", "-I", "dts", "-O", "dtb", "-o", stock, "-"],
                       input=edit(dts), check=True, text=True)
        subprocess.run([sys.executable, LUMIA, stock, dst], check=True)


if __name__ == "__main__":
    main()
