#!/usr/bin/env python3
"""Lumia 636 (RM-1027) device tree, from the kernel's Lumia 630 DTB.

Usage: dtb.py qcom-msm8226-microsoft-moneypenny.dtb out.dtb
       dtb.py --charger in.dtb out.dtb   (step 10 only, on a finished tree)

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
   display pipe running (cheip-sleep only sleeps with it gone).
8. Backlight: the PMIC WLED, with the settings the UEFI left in it (needs
   the qcom-wled module).
9. Rear camera: SMIA/CCS 5 MP sensor on CCI bus 0 (0x10) with l19/l4/lvs1
   supplies and MCLK0 on GPIO 26, wired to MSM8226 CAMSS (csiphy0, 2 data
   lanes), rotation 270 for portrait.

Then scripts/dtb-lumia.py adds what every MSM8x26 Lumia needs (SMP through
the parking protocol, GPU, Wi-Fi, audio). The parking mailboxes in the 636
ACPI MADT are the 735's (0x301000 + n * 0x1000).

10. Charging as Nokia's BL-5H profile says (battery.json in the 636's UEFI
    partition: 850 mA, 4.20 V, maintenance from 4.10 V at 10-45 C) instead
    of the 735's values dtb-lumia.py writes. Done after dtb-lumia.py, in the
    binary tree, without changing its length (see below); --charger does
    only this, so it can be run on the tree a phone already boots.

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
import struct
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
LUMIA = os.path.join(HERE, "..", "..", "scripts", "dtb-lumia.py")

CHARGER = "/soc/spmi@fc4cf000/pm8226@0/charger@1000"
BL5H_CHARGER = {
    "qcom,fast-charge-high-threshold-voltage": 4200000,
    "qcom,auto-recharge-threshold-voltage": 4100000,
    "qcom,fast-charge-current-limit": 850000,
}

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
    # Rear camera (5 MP SMIA sensor on CCI bus 0, 0x10) and MSM8226 CAMSS.
    # Power: vana = L19 (2.85 V), vcore / CSI vdda = L4 (1.2 V), vio = LVS1
    # (1.8 V). MCLK0 on GPIO 26 at 19.2 MHz. Sensor mounted along the phone:
    # 270 degrees clockwise stands upright in portrait (owner check 12/12).
    mmcc_start = dts.index('\t\tclock-controller@fd8c0000 {\n')
    mmcc_end = dts.index('\t\t};\n', mmcc_start)
    mmcc_m = re.search(r'phandle = <0x([0-9a-f]+)>;', dts[mmcc_start:mmcc_end])
    if not mmcc_m:
        raise SystemExit("expected phandle on clock-controller@fd8c0000")
    ph_mmcc = int(mmcc_m.group(1), 16)
    ph_l4 = ph + 1
    ph_l19 = ph + 2
    ph_lvs1 = ph + 3
    ph_mclk0 = ph + 4
    ph_cam_ep = ph + 5
    ph_camss_ep = ph + 6
    dts = replace_once(dts, "\t\t\t\t\tl4 {\n", f"\t\t\t\t\tl4 {{\n\t\t\t\t\t\tphandle = <{ph_l4:#x}>;\n")
    dts = replace_once(dts, "\t\t\t\t\tl19 {\n", f"\t\t\t\t\tl19 {{\n\t\t\t\t\t\tphandle = <{ph_l19:#x}>;\n")
    dts = replace_once(
        dts,
        "\t\t\t\t\tl28 {\n",
        f"\t\t\t\t\tlvs1 {{\n\t\t\t\t\t\tphandle = <{ph_lvs1:#x}>;\n\t\t\t\t\t}};\n\n\t\t\t\t\tl28 {{\n",
    )
    cam_mclk_pin = (
        "\t\t\tcam-mclk0-default-state {\n"
        '\t\t\t\tpins = "gpio26";\n'
        '\t\t\t\tfunction = "cam_mclk0";\n'
        "\t\t\t\tdrive-strength = <0x02>;\n"
        f"\t\t\t\tphandle = <{ph_mclk0:#x}>;\n"
        "\t\t\t};\n\n"
    )
    cci_start = dts.index("\t\tcci@fda0c000 {\n")
    cci_end = dts.index("\n\t\t};\n", cci_start) + len("\n\t\t};\n")
    cci = dts[cci_start:cci_end]
    cci = replace_once(cci, '\t\t\tstatus = "disabled";\n', '\t\t\tstatus = "okay";\n')
    cam_node = (
        "\t\t\t\tcamera@10 {\n"
        '\t\t\t\t\tcompatible = "nokia,smia";\n'
        "\t\t\t\t\treg = <0x10>;\n"
        f"\t\t\t\t\tvana-supply = <{ph_l19:#x}>;\n"
        f"\t\t\t\t\tvcore-supply = <{ph_l4:#x}>;\n"
        f"\t\t\t\t\tvio-supply = <{ph_lvs1:#x}>;\n"
        f"\t\t\t\t\tclocks = <{ph_mmcc:#x} 0x4d>;\n"
        "\t\t\t\t\tclock-frequency = <0x124f800>;\n"
        '\t\t\t\t\tpinctrl-names = "default";\n'
        f"\t\t\t\t\tpinctrl-0 = <{ph_mclk0:#x}>;\n"
        "\t\t\t\t\torientation = <0x01>;\n"
        "\t\t\t\t\trotation = <0x10e>;\n"
        "\n"
        "\t\t\t\t\tport {\n"
        "\t\t\t\t\t\tendpoint {\n"
        "\t\t\t\t\t\t\tbus-type = <0x04>;\n"
        "\t\t\t\t\t\t\tdata-lanes = <0x01 0x02>;\n"
        "\t\t\t\t\t\t\tlink-frequencies = <0x00 0xc96a800 0x00 0xb71b000 0x00 0xa4cb800 0x00 0x927c000 0x00 0x5b8d800>;\n"
        f"\t\t\t\t\t\t\tphandle = <{ph_cam_ep:#x}>;\n"
        f"\t\t\t\t\t\t\tremote-endpoint = <{ph_camss_ep:#x}>;\n"
        "\t\t\t\t\t\t};\n"
        "\t\t\t\t\t};\n"
        "\t\t\t\t};\n"
    )
    cci = replace_once(cci, "\t\t\t};\n\t\t};\n", "\n" + cam_node + "\t\t\t};\n\t\t};\n")
    camss_clks = " ".join(
        f"{ph_mmcc:#x} {cid:#x}"
        for cid in (85, 70, 81, 82, 83, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 88, 66, 90, 91)
    )
    camss_node = (
        "\t\tcamss@fda00000 {\n"
        '\t\t\tcompatible = "qcom,msm8226-camss";\n'
        "\t\t\treg = <0xfda0ac00 0x200 0xfda00030 0x04 0xfda0b000 0x200 0xfda00038 0x04 "
        "0xfda08000 0x100 0xfda08400 0x100 0xfda0a000 0x500 0xfda00020 0x10 0xfda10000 0x1000>;\n"
        '\t\t\treg-names = "csiphy0", "csiphy0_clk_mux", "csiphy1", "csiphy1_clk_mux", '
        '"csid0", "csid1", "ispif", "csi_clk_mux", "vfe0";\n'
        "\t\t\tinterrupts = <0x00 0x4e 0x01 0x00 0x4f 0x01 0x00 0x33 0x01 0x00 0x34 0x01 0x00 0x37 0x01 0x00 0x39 0x01>;\n"
        '\t\t\tinterrupt-names = "csiphy0", "csiphy1", "csid0", "csid1", "ispif", "vfe0";\n'
        f"\t\t\tpower-domains = <{ph_mmcc:#x} 0x03>;\n"
        f"\t\t\tclocks = <{camss_clks}>;\n"
        '\t\t\tclock-names = "top_ahb", "ispif_ahb", "ahb", "csiphy0_timer", "csiphy1_timer", '
        '"csi0_ahb", "csi0", "csi0_phy", "csi0_pix", "csi0_rdi", '
        '"csi1_ahb", "csi1", "csi1_phy", "csi1_pix", "csi1_rdi", '
        '"vfe0", "csi_vfe0", "vfe_ahb", "vfe_axi";\n'
        f"\t\t\tvdda-supply = <{ph_l4:#x}>;\n"
        "\n"
        "\t\t\tports {\n"
        "\t\t\t\t#address-cells = <0x01>;\n"
        "\t\t\t\t#size-cells = <0x00>;\n"
        "\n"
        "\t\t\t\tport@0 {\n"
        "\t\t\t\t\treg = <0x00>;\n"
        "\n"
        "\t\t\t\t\tendpoint {\n"
        "\t\t\t\t\t\tclock-lanes = <0x01>;\n"
        "\t\t\t\t\t\tdata-lanes = <0x00 0x02>;\n"
        f"\t\t\t\t\t\tphandle = <{ph_camss_ep:#x}>;\n"
        f"\t\t\t\t\t\tremote-endpoint = <{ph_cam_ep:#x}>;\n"
        "\t\t\t\t\t};\n"
        "\t\t\t\t};\n"
        "\t\t\t};\n"
        "\t\t};\n\n"
    )
    dts = dts[:cci_start] + camss_node + cci + dts[cci_end:]
    anchor = "\t\t\ttouchscreen-default-state {"
    return replace_once(dts, anchor, cam_mclk_pin + HOG + anchor)


def set_u32(dtb, path, values):
    """The tree with the named one-cell values of node path changed, same length"""
    out = bytearray(dtb)
    off_struct, off_strings = struct.unpack_from(">II", dtb, 8)
    pos, stack, found = off_struct, [], None
    while True:
        token = struct.unpack_from(">I", dtb, pos)[0]
        pos += 4
        if token == 1:  # BEGIN_NODE, its name to the NUL, padded to 4
            end = dtb.index(b"\0", pos)
            stack.append(dtb[pos:end].decode())
            pos = (end + 4) & ~3
            if found is None and "/" + "/".join(stack[1:]) == path:
                found = set()
        elif token == 2:  # END_NODE
            stack.pop()
        elif token == 3:  # PROP: length, name offset, value padded to 4
            size, nameoff = struct.unpack_from(">II", dtb, pos)
            start = off_strings + nameoff
            name = dtb[start:dtb.index(b"\0", start)].decode()
            here = found is not None and "/" + "/".join(stack[1:]) == path
            if here and name in values:
                if size != 4:
                    raise ValueError(f"{path} {name} is {size} bytes long, not one cell")
                struct.pack_into(">I", out, pos + 8, values[name])
                found.add(name)
            pos += 8 + ((size + 3) & ~3)
        elif token == 4:  # NOP
            pass
        elif token == 9:  # END
            break
        else:
            raise ValueError(f"unknown token {token:#x} at {pos - 4:#x}")
    if found is None:
        raise ValueError(f"{path} not in the device tree")
    missing = sorted(set(values) - found)
    if missing:
        raise ValueError(f"{path} has no {', '.join(missing)}")
    return bytes(out)


def set_charger(src, dst):
    with open(src, "rb") as f:
        dtb = set_u32(f.read(), CHARGER, BL5H_CHARGER)
    with open(dst, "wb") as f:
        f.write(dtb)


def main():
    if sys.argv[1] == "--charger":
        set_charger(sys.argv[2], sys.argv[3])
        return
    src, dst = sys.argv[1], sys.argv[2]
    check_dtc()
    dts = subprocess.run(["dtc", "-q", "-I", "dtb", "-O", "dts", src],
                         check=True, capture_output=True, text=True).stdout
    with tempfile.TemporaryDirectory() as t:
        stock = os.path.join(t, "rm1027.dtb")
        subprocess.run(["dtc", "-q", "-I", "dts", "-O", "dtb", "-o", stock, "-"],
                       input=edit(dts), check=True, text=True)
        subprocess.run([sys.executable, LUMIA, stock, dst], check=True)
    set_charger(dst, dst)


if __name__ == "__main__":
    main()
