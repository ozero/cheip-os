"""python3 devices/microsoft-moneypenny-lte/test_dtb.py"""
import os
import struct
import subprocess
import sys
import tempfile
import unittest
from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
loader = SourceFileLoader("dtb", os.path.join(HERE, "dtb.py"))
m = module_from_spec(spec_from_loader(loader.name, loader))
loader.exec_module(m)

OLD = {
    "qcom,fast-charge-high-threshold-voltage": 4300000,
    "qcom,auto-recharge-threshold-voltage": 4200000,
    "qcom,fast-charge-current-limit": 1000000,
}


def u32(v):
    return struct.pack(">I", v)


def fdt(tree):
    """A flattened device tree from (name, [(prop, bytes)], [children])"""
    strings = bytearray()
    offsets = {}
    body = bytearray()

    def pad(b):
        b.extend(b"\0" * (-len(b) % 4))

    def node(name, props, children):
        body.extend(u32(1) + name.encode() + b"\0")
        pad(body)
        for prop, value in props:
            if prop not in offsets:
                offsets[prop] = len(strings)
                strings.extend(prop.encode() + b"\0")
            body.extend(u32(3) + u32(len(value)) + u32(offsets[prop]) + value)
            pad(body)
        body.extend(u32(4))  # a NOP, as dtc leaves after an edit
        for child in children:
            node(*child)
        body.extend(u32(2))

    node(*tree)
    body.extend(u32(9))
    rsv = b"\0" * 16
    off_struct = 40 + len(rsv)
    off_strings = off_struct + len(body)
    total = off_strings + len(strings)
    header = struct.pack(">10I", 0xD00DFEED, total, off_struct, off_strings, 40, 17, 16, 0,
                         len(strings), len(body))
    return header + rsv + bytes(body) + bytes(strings)


def tree(charger=OLD, other=None, drop=None, charger_name="charger@1000"):
    props = [("compatible", b"qcom,pm8226-charger\0")]
    props += [(k, u32(v)) for k, v in charger.items() if k != drop]
    props.append(("qcom,minimum-input-voltage", u32(4300000)))
    elsewhere = [("other@2000", [("qcom,fast-charge-current-limit", u32(other or 1000000))], [])]
    pm = ("pm8226@0", [("reg", u32(0))], [(charger_name, props, []), *elsewhere])
    return ("", [("model", b"Microsoft Lumia 636\0")],
            [("soc", [], [("spmi@fc4cf000", [], [pm])])])


class Charger(unittest.TestCase):
    def test_sets_the_bl5h_charger_values(self):
        self.assertEqual(m.BL5H_CHARGER, {
            "qcom,fast-charge-high-threshold-voltage": 4200000,
            "qcom,auto-recharge-threshold-voltage": 4100000,
            "qcom,fast-charge-current-limit": 850000,
        })
        old = fdt(tree())
        new = m.set_u32(old, m.CHARGER, m.BL5H_CHARGER)
        self.assertEqual(len(new), len(old))
        self.assertEqual(new, fdt(tree(m.BL5H_CHARGER)))

    def test_same_name_elsewhere_untouched(self):
        new = m.set_u32(fdt(tree(other=1234567)), m.CHARGER, m.BL5H_CHARGER)
        self.assertEqual(new, fdt(tree(m.BL5H_CHARGER, other=1234567)))

    def test_missing_node_is_an_error(self):
        with self.assertRaises(ValueError) as e:
            m.set_u32(fdt(tree(charger_name="charger@1001")), m.CHARGER, m.BL5H_CHARGER)
        self.assertIn("charger@1000", str(e.exception))

    def test_missing_value_is_an_error(self):
        name = "qcom,auto-recharge-threshold-voltage"
        with self.assertRaises(ValueError) as e:
            m.set_u32(fdt(tree(drop=name)), m.CHARGER, m.BL5H_CHARGER)
        self.assertIn(name, str(e.exception))

    def test_value_of_another_length_is_an_error(self):
        with self.assertRaises(ValueError) as e:
            m.set_u32(fdt(tree()), m.CHARGER, {"compatible": 1})
        self.assertIn("compatible", str(e.exception))

    def test_charger_mode_on_files(self):
        with tempfile.TemporaryDirectory() as t:
            a, b = os.path.join(t, "a.dtb"), os.path.join(t, "b.dtb")
            with open(a, "wb") as f:
                f.write(fdt(tree()))
            subprocess.run([sys.executable, os.path.join(HERE, "dtb.py"), "--charger", a, b], check=True)
            with open(a, "rb") as f:
                self.assertEqual(f.read(), fdt(tree()))
            with open(b, "rb") as f:
                self.assertEqual(f.read(), fdt(tree(m.BL5H_CHARGER)))


if __name__ == "__main__":
    unittest.main()
