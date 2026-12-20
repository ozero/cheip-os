"""python3 system/test_cheip_charge.py

Runs cheip-charge with its /sys, /var and /proc moved to a temporary folder
and the PMIC's regmap file in debugfs replaced by a log (every write is
appended to it, as "register value"), until the test stops it.
"""
import os
import shutil
import subprocess
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "cheip-charge")
REGS = "/sys/kernel/debug/regmap/0-00/registers"


class Charge(unittest.TestCase):
    def setUp(self):
        self.t = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.t)
        t = self.t
        for d in ("sys/kernel/debug/regmap/0-00", "sys/class/power_supply/smbb-bif", "var/log",
                  "var/lib/cheip", "proc/device-tree", "bin"):
            os.makedirs(os.path.join(t, d))
        self.write("proc/device-tree/compatible", "qcom,msm8926\0")
        self.write("sys/class/power_supply/smbb-bif/status", "Discharging\n")
        self.write("sys/class/power_supply/smbb-bif/type", "Battery\n")
        self.write(REGS[1:], "")
        # nothing to mount in the temporary folder
        for tool in ("mountpoint", "mount"):
            self.write("bin/" + tool, "#!/bin/sh\nexit 0\n")
            os.chmod(os.path.join(t, "bin", tool), 0o755)
        with open(SCRIPT) as f:
            text = f.read()
        # the regmap file takes one register write per line, each one kept
        assert text.count('> "$REGS"') == 1
        text = text.replace('> "$REGS"', '>> "$REGS"')
        for p in ("/sys/", "/var/", "/proc/"):
            text = text.replace(p, t + p)
        self.write("cheip-charge", text)

    def write(self, path, text):
        with open(os.path.join(self.t, path), "w") as f:
            f.write(text)

    def read(self, path):
        with open(os.path.join(self.t, path)) as f:
            return f.read()

    def run_it(self, seconds=2):
        env = dict(os.environ, PATH=os.path.join(self.t, "bin") + ":" + os.environ["PATH"])
        try:
            subprocess.run(["sh", os.path.join(self.t, "cheip-charge")], env=env,
                           capture_output=True, timeout=seconds)
        except subprocess.TimeoutExpired:
            pass
        return [line for line in self.read(REGS[1:]).splitlines() if line]

    def test_watchdog_time_is_the_longest_the_register_takes(self):
        # 20 Dec: 0x1062 holds 7 bits; 7f is 127 s. A phone that sleeps
        # between pets (cheip-sleep) needs the most time it can get
        writes = self.run_it()
        self.assertEqual(writes.count("1062 7f"), 1, writes)

    def test_the_other_start_writes_are_still_there(self):
        writes = self.run_it()
        for w in ("1293 00", "10ed 00", "10e3 00", "10ee 00"):
            self.assertIn(w, writes)


if __name__ == "__main__":
    unittest.main()
