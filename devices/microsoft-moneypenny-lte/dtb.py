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

Then scripts/dtb-lumia.py adds what every MSM8x26 Lumia needs (SMP through
the parking protocol, GPU, Wi-Fi, audio). The parking mailboxes in the 636
ACPI MADT are the 735's (0x301000 + n * 0x1000).

The edits are made on the stock tree, before dtb-lumia.py: decompiling a
patched DTB turns cpu-release-addr into a string and the phone boots on
one core.
"""
import os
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


def edit(dts):
    dts = replace_once(dts, 'model = "Nokia Lumia 630";', 'model = "Microsoft Lumia 636";')
    dts = replace_once(dts, 'compatible = "microsoft,moneypenny\\0qcom,msm8226";',
                       'compatible = "microsoft,moneypenny\\0qcom,msm8926\\0qcom,msm8226";')
    dts = replace_once(dts, '"qcom,msm8226-mss-pil"', '"qcom,msm8926-mss-pil"')
    dts = replace_once(dts, "\t\t\tqcom,ext-bhs-reg = <0x4c 0x194>;\n", "")
    anchor = "\t\t\ttouchscreen-default-state {"
    return replace_once(dts, anchor, HOG + anchor)


def main():
    src, dst = sys.argv[1], sys.argv[2]
    dts = subprocess.run(["dtc", "-q", "-I", "dtb", "-O", "dts", src],
                         check=True, capture_output=True, text=True).stdout
    with tempfile.TemporaryDirectory() as t:
        stock = os.path.join(t, "rm1027.dtb")
        subprocess.run(["dtc", "-q", "-I", "dts", "-O", "dtb", "-o", stock, "-"],
                       input=edit(dts), check=True, text=True)
        subprocess.run([sys.executable, LUMIA, stock, dst], check=True)


if __name__ == "__main__":
    main()
