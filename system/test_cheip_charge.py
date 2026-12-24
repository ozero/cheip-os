"""python3 system/test_cheip_charge.py

Runs cheip-charge with its /sys, /var and /proc moved to a temporary folder
and the PMIC's regmap file in debugfs replaced by a log (every write is
appended to it, as "register value"), until the test stops it.
"""
import os
import shutil
import time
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
        for d in ("sys/kernel/debug/regmap/0-00", "sys/class/power_supply/smbb-bif",
                  "sys/class/power_supply/smbb-usbin", "sys/bus/iio/devices/iio:device2", "var/log",
                  "var/lib/cheip", "proc/device-tree", "run", "usr/libexec/cheip", "bin"):
            os.makedirs(os.path.join(t, d))
        self.write("proc/device-tree/compatible", "qcom,msm8926\0")
        self.write("sys/class/power_supply/smbb-bif/status", "Discharging\n")
        self.write("sys/class/power_supply/smbb-bif/type", "Battery\n")
        self.write("sys/class/power_supply/smbb-usbin/type", "USB\n")
        self.write("sys/class/power_supply/smbb-usbin/online", "0\n")
        self.write("proc/loadavg", "0.10 0.10 0.10 1/100 1\n")
        self.battery(3900)
        self.write(REGS[1:], "")
        # nothing to mount in the temporary folder
        for tool in ("mountpoint", "mount"):
            self.tool(tool, "exit 0\n")
        self.tool("poweroff", f'echo poweroff >> {t}/calls\n')
        self.tool("top", "echo top-line\n")
        # the phone's sleep helper: said what it did, as the real one prints a reason
        self.write("usr/libexec/cheip/cheip-sleep", f'#!/bin/sh\necho "cheip-sleep $*" >> {t}/calls\n'
                                                    'echo "the helper says: nothing needs the phone awake"\n')
        os.chmod(os.path.join(t, "usr/libexec/cheip/cheip-sleep"), 0o755)
        with open(SCRIPT) as f:
            text = f.read()
        # the regmap file takes one register write per line, each one kept
        assert text.count('> "$REGS"') == 1
        text = text.replace('> "$REGS"', '>> "$REGS"')
        for p in ("/sys/", "/var/", "/proc/", "/run/", "/usr/"):
            text = text.replace(p, t + p)
        # a tick of the unplugged loop in a tenth of a second
        assert text.count("sleep 10\n") == 1
        text = text.replace("sleep 10\n", "sleep 0.1\n")
        self.write("cheip-charge", text)

    def tool(self, name, body):
        self.write("bin/" + name, "#!/bin/sh\n" + body)
        os.chmod(os.path.join(self.t, "bin", name), 0o755)

    def battery(self, mv):
        """The PMIC ADC as cheip-charge reads it: mV = 3 x the raw value here"""
        for name, raw in (("in_voltage6_raw", mv // 3), ("in_voltage14_raw", 0), ("in_voltage10_raw", 1250)):
            self.write(f"sys/bus/iio/devices/iio:device2/{name}", f"{raw}\n")

    def aged(self, path, seconds):
        full = os.path.join(self.t, path)
        then = time.time() - seconds
        os.utime(full, (then, then))

    def calls(self):
        try:
            return self.read("calls").splitlines()
        except FileNotFoundError:
            return []

    def write(self, path, text):
        with open(os.path.join(self.t, path), "w") as f:
            f.write(text)

    def read(self, path):
        with open(os.path.join(self.t, path)) as f:
            return f.read()

    def run_it(self, seconds=1.5):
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

    # --- 20 Dec: the battery runs out on its own, nobody is told, the phone is never off ---

    def test_empty_battery_off_the_cable_powers_off(self):
        # about 3% of the BL-5H (3549 mV at rest in the shell's table, the
        # terminals read lower under load): off, cleanly, not on until the PMIC cuts
        self.battery(3489)
        self.run_it()
        self.assertIn("poweroff", self.calls())
        self.assertIn("powering off", self.read("var/log/cheip-charge.txt"))

    def test_one_low_reading_is_not_enough(self):
        self.battery(3489)
        self.tool("sleep", f'echo 3900 > /dev/null; [ -e {self.t}/ticks ] || {{ : > {self.t}/ticks; '
                           f'cp {self.t}/ok-battery {self.t}/sys/bus/iio/devices/iio:device2/in_voltage6_raw; }}\n'
                           'exec /bin/sleep "$@"\n')
        self.write("ok-battery", "1300\n")
        self.run_it()
        self.assertNotIn("poweroff", self.calls())

    def test_battery_above_the_limit_stays_on(self):
        self.battery(3501)
        self.run_it()
        self.assertNotIn("poweroff", self.calls())

    def test_no_reading_stays_on(self):
        self.battery(0)
        self.run_it()
        self.assertNotIn("poweroff", self.calls())

    def test_on_a_cable_stays_on(self):
        self.battery(3489)
        self.write("sys/class/power_supply/smbb-usbin/online", "1\n")
        self.write("sys/class/power_supply/smbb-bif/status", "Charging\n")
        self.run_it()
        self.assertNotIn("poweroff", self.calls())

    def test_a_call_is_not_cut(self):
        import fcntl
        self.battery(3489)
        with open(os.path.join(self.t, "run/cheip-phone.lock"), "w") as f:
            fcntl.flock(f, fcntl.LOCK_EX)
            self.run_it()
        self.assertNotIn("poweroff", self.calls())

    def test_power_off_switched_off_by_a_file(self):
        self.battery(3489)
        self.write("var/lib/cheip/no-lowbat-off", "")
        self.run_it()
        self.assertNotIn("poweroff", self.calls())

    # --- the screen off for half an hour on the battery, never asleep ---

    def screen_off_for(self, seconds):
        self.write("run/cheip-screen-off", "")
        self.aged("run/cheip-screen-off", seconds)

    def test_screen_off_half_an_hour_without_a_sleep_says_why_and_sleeps(self):
        self.screen_off_for(2000)
        self.write("run/cheip-sleep-why", "a call is on\n")
        self.run_it()
        self.assertEqual(self.calls().count("cheip-sleep 600"), 1, self.calls())
        log = self.read("var/log/cheip-charge.txt")
        self.assertIn("screen off", log)
        self.assertIn("a call is on", log)
        self.assertIn("the helper says", log)

    def test_the_forced_sleep_is_not_repeated_at_once(self):
        self.screen_off_for(2000)
        self.run_it()
        self.assertEqual(self.calls().count("cheip-sleep 600"), 1, self.calls())

    def test_screen_on_nothing(self):
        self.run_it()
        self.assertNotIn("cheip-sleep 600", self.calls())

    def test_a_recent_sleep_nothing(self):
        self.screen_off_for(2000)
        self.write("run/cheip-sleep-last", "")
        self.aged("run/cheip-sleep-last", 300)
        self.run_it()
        self.assertNotIn("cheip-sleep 600", self.calls())

    def test_screen_off_only_ten_minutes_nothing(self):
        self.screen_off_for(600)
        self.run_it()
        self.assertNotIn("cheip-sleep 600", self.calls())

    def test_on_a_cable_nothing(self):
        self.screen_off_for(2000)
        self.write("sys/class/power_supply/smbb-usbin/online", "1\n")
        self.write("sys/class/power_supply/smbb-bif/status", "Charging\n")
        self.run_it()
        self.assertNotIn("cheip-sleep 600", self.calls())


if __name__ == "__main__":
    unittest.main()
