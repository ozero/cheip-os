#!/usr/bin/env python3
"""Makes the device tree table (DTBH) Samsung's bootloader wants in a boot image.

    mkdtbh.py OUT        (needs dtc)

S-Boot looks for an entry of the phone's board in this table, copies its device
tree to memory, fills in /chosen and starts the kernel. The shim in front of our
kernel brings the real device tree: from S-Boot's it only reads why the phone
was started. So this one holds no more than S-Boot looks for, and nothing has to
come from a Samsung boot image.
"""
import struct
import subprocess
import sys

PAGE = 2048
# what S-Boot compares: chip Exynos 8895, "android", "samsung" (as the numbers
# Samsung's dtbTool makes of those two names), board revisions from 0 to 255
CHIP, PLATFORM, SUBTYPE, REV, REV_END = 0x22BF, 0x50A6, 0x217584DA, 0x00, 0xFF

# memory and "ect" (where S-Boot leaves the clock and voltage tables) as on the phone
DTS = """/dts-v1/;
/memreserve/ 0xe0000000 0x1900000;
/ {
	#address-cells = <2>;
	#size-cells = <1>;
	compatible = "samsung,dreamlte", "samsung,EXYNOS8895";
	model = "Galaxy S8, for S-Boot only";
	model_info-chip = <0x%x>;
	model_info-platform = "android";
	model_info-subtype = "samsung";
	model_info-hw_rev = <0x%x>;
	model_info-hw_rev_end = <0x%x>;

	reserved-memory {
		#address-cells = <2>;
		#size-cells = <1>;
		ranges;
	};
	memory@80000000 { device_type = "memory"; reg = <0 0x80000000 0x3c800000>; };
	memory@C0000000 { device_type = "memory"; reg = <0 0xc0000000 0x40000000>; };
	memory@880000000 { device_type = "memory"; reg = <8 0x80000000 0x80000000>; };
	chosen { bootargs = ""; linux,initrd-start = <0x82000000>; linux,initrd-end = <0x820fffff>; };
	ect { parameter_address = <0xa0000000>; parameter_size = <0x19000>; };
};
""" % (CHIP, REV, REV_END)


def main():
    # room for what S-Boot adds to /chosen
    dtb = subprocess.run(["dtc", "-q", "-I", "dts", "-O", "dtb", "-p", "16384", "-"],
                         input=DTS.encode(), stdout=subprocess.PIPE, check=True).stdout
    size = (len(dtb) + PAGE - 1) // PAGE * PAGE
    head = b"DTBH" + struct.pack("<2I", 2, 1)
    head += struct.pack("<8I", CHIP, PLATFORM, SUBTYPE, REV, REV_END, PAGE, size, 0x20) + struct.pack("<I", 0)
    with open(sys.argv[1], "wb") as f:
        f.write(head.ljust(PAGE, b"\0") + dtb.ljust(size, b"\0"))


main()
