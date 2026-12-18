"""python3 system/test_charge_current.py

The charge current cheip-shell.initd puts back every 10 s comes from the
device tree: 1 A for the Lumia 735's BV-T5A, 850 mA for the 636's BL-5H
(dtb-lumia.py writes both)."""
import os
import re
import subprocess
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
INITD = os.path.join(HERE, "cheip-shell.initd")


def initd():
    with open(INITD) as f:
        return f.read()


def charge_ua(dt_dir):
    m = re.search(r"^charge_ua\(\) \{\n.*?^\}\n", initd(), re.M | re.S)
    assert m, "charge_ua() not in cheip-shell.initd"
    script = f'CHARGER_DT="{dt_dir}"\n' + m.group(0) + "charge_ua\n"
    return subprocess.run(["sh", "-c", script], capture_output=True, text=True, check=True).stdout.strip()


class ChargeCurrent(unittest.TestCase):
    def test_from_the_device_tree(self):
        with tempfile.TemporaryDirectory() as d:
            prop = os.path.join(d, "qcom,fast-charge-current-limit")
            with open(prop, "wb") as f:
                f.write((850000).to_bytes(4, "big"))
            self.assertEqual(charge_ua(d), "850000")
            with open(prop, "wb") as f:
                f.write((1000000).to_bytes(4, "big"))
            self.assertEqual(charge_ua(d), "1000000")

    def test_without_the_device_tree(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertEqual(charge_ua(os.path.join(d, "missing")), "1000000")

    def test_the_loop_puts_it_back(self):
        text = initd()
        loop = text[text.index("f=/sys/class/power_supply/smbb-bif/current_max"):]
        loop = loop[:loop.index("\n", loop.index("echo"))]
        self.assertIn('echo "$ua" > "$f"', loop)
        self.assertNotIn("1000000", loop)


if __name__ == "__main__":
    unittest.main()
