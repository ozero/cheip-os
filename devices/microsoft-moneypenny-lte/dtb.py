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
