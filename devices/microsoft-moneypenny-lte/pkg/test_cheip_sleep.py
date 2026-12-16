"""python3 devices/microsoft-moneypenny-lte/pkg/test_cheip_sleep.py

Runs cheip-sleep with its /sys, /run, /var and /proc moved to a temporary
folder, fake mmcli, modprobe and pidof, and a fake sleep: each sleep takes
the next line of `naps` ("<seconds> [shell command run on waking]"), or the
whole time asked when there is none.
"""
import fcntl
import os
import shutil
import subprocess
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "cheip-sleep")
FREEZE = "echo freeze > /sys/power/state"

FAKE_FREEZE = """#!/bin/sh
T=%(t)s
asked=$(sed 's/^+//' $T/sys/class/rtc/rtc0/wakealarm)
echo "sleep $asked" >> $T/calls
line=$(head -n1 $T/naps 2>/dev/null); sed -i 1d $T/naps 2>/dev/null
s=${line%%%% *}; [ -n "$s" ] || s=$asked
[ "$s" -le "$asked" ] || s=$asked
echo $(($(cat $T/sys/class/rtc/rtc0/since_epoch) + s)) > $T/sys/class/rtc/rtc0/since_epoch
case "$line" in *" "*) sh -c "${line#* }" ;; esac
exit 0
"""


class Phone:
    def __init__(self):
        self.t = tempfile.mkdtemp()
        t = self.t
        for d in ("sys/class/rtc/rtc0", "sys/power", "sys/module", "sys/class/power_supply/battery",
                  "sys/class/power_supply/usb", "run", "var/log", "var/lib/cheip", "proc/device-tree/chosen",
                  "sys/class/udc/ci_hdrc.0", "bin"):
            os.makedirs(os.path.join(t, d))
        self.write("sys/class/rtc/rtc0/since_epoch", "1000\n")
        self.write("sys/class/rtc/rtc0/wakealarm", "0\n")
        self.write("sys/power/wakeup_count", "7\n")
        self.write("sys/power/sync_on_suspend", "1\n")
        self.write("sys/class/power_supply/battery/type", "Battery\n")
        self.write("sys/class/power_supply/usb/type", "USB\n")
        self.write("sys/class/power_supply/usb/online", "0\n")
        self.write("run/cheip-screen-off", "")
        self.write("sys/class/udc/ci_hdrc.0/state", "not attached\n")
        self.modem("registered")
        self.tool("mmcli", f'echo "modem.generic.state  : $(cat {t}/modem-state)"\n')
        self.tool("modprobe", f'echo "modprobe $*" >> {t}/calls\n'
                              f'[ -e {t}/modprobe-fails ] && {{ echo "modprobe: ERROR: Exec format error" >&2; exit 1; }}\n'
                              f'mkdir -p {t}/sys/module/$1\n')
        self.tool("pidof", "exit 1\n")
        self.tool("fake-freeze", FAKE_FREEZE.split("\n", 1)[1] % {"t": t})
        with open(SCRIPT) as f:
            text = f.read()
        assert text.count(FREEZE) == 1
        text = text.replace(FREEZE, "fake-freeze")
        for p in ("/sys/", "/run/", "/var/", "/proc/"):
            text = text.replace(p, t + p)
        assert text.count("AWAKE=5\n") == 1
        text = text.replace("AWAKE=5\n", "AWAKE=0\n")
        self.write("cheip-sleep", text)

    def write(self, path, text):
        with open(os.path.join(self.t, path), "w") as f:
            f.write(text)

    def read(self, path):
        try:
            with open(os.path.join(self.t, path)) as f:
                return f.read()
        except FileNotFoundError:
            return ""

    def tool(self, name, body):
        self.write("bin/" + name, "#!/bin/sh\n" + body)
        os.chmod(os.path.join(self.t, "bin", name), 0o755)

    def modem(self, state):
        self.write("modem-state", state + "\n")

    def pmic_usb(self, value):
        # the PMIC regmap in debugfs: one "rrrr: vv\n" line per register
        d = os.path.join(self.t, "sys/kernel/debug/regmap/0-00")
        os.makedirs(d, exist_ok=True)
        with open(os.path.join(d, "registers"), "wb") as f:
            f.seek(0x1310 * 9)
            f.write(f"1310: {value}\n".encode())

    def naps(self, *lines):
        self.write("naps", "".join(line + "\n" for line in lines))

    def run(self, secs="600"):
        env = dict(os.environ, PATH=os.path.join(self.t, "bin") + ":" + os.environ["PATH"])
        r = subprocess.run(["sh", os.path.join(self.t, "cheip-sleep"), secs],
                           env=env, capture_output=True, text=True, timeout=60)
        self.code, self.out = r.returncode, r.stdout + r.stderr
        return self

    def sleeps(self):
        return [int(line.split()[1]) for line in self.read("calls").splitlines() if line.startswith("sleep")]

    def modprobes(self):
        return [line for line in self.read("calls").splitlines() if line.startswith("modprobe")]

    def lock(self):
        return os.path.join(self.t, "run", "cheip-phone.lock")


class Sleep(unittest.TestCase):
    def setUp(self):
        self.p = Phone()
        self.addCleanup(shutil.rmtree, self.p.t)

    def test_registered_and_the_module_loads_it_sleeps(self):
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.modprobes(), ["modprobe cheip_wake"])
        self.assertEqual(self.p.sleeps(), [600])

    def test_registered_without_the_module_it_stays_awake(self):
        open(os.path.join(self.p.t, "modprobe-fails"), "w").close()
        self.p.run()
        self.assertEqual(self.p.code, 3)
        self.assertEqual(self.p.sleeps(), [])
        self.assertIn("cannot wake the phone", self.p.read("var/log/cheip-sleep.txt"))
        self.assertIn("Exec format error", self.p.read("var/log/cheip-sleep.txt"))

    def test_module_already_loaded_is_not_loaded_again(self):
        os.makedirs(os.path.join(self.p.t, "sys/module/cheip_wake"))
        self.p.run()
        self.assertEqual(self.p.modprobes(), [])
        self.assertEqual(self.p.sleeps(), [600])

    def test_modem_not_in_use_no_module_needed(self):
        self.p.modem("disabled")
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.modprobes(), [])
        self.assertEqual(self.p.sleeps(), [600])

    def test_call_on_it_stays_awake(self):
        with open(self.p.lock(), "w") as f:
            fcntl.flock(f, fcntl.LOCK_EX)
            self.p.run()
        self.assertEqual(self.p.code, 3)
        self.assertIn("call", self.p.out)
        self.assertEqual(self.p.sleeps(), [])

    def test_lock_left_by_a_program_that_ended_does_not_count(self):
        open(self.p.lock(), "w").close()
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.sleeps(), [600])

    def test_woken_for_nothing_it_sleeps_again_for_the_time_left(self):
        self.p.naps("100", "200")
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.sleeps(), [600, 500, 300])

    def test_screen_on_ends_it(self):
        self.p.naps(f"100 rm {self.p.t}/run/cheip-screen-off")
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.sleeps(), [600])

    def test_call_after_waking_ends_it(self):
        # held before the phone wakes, as a call would be
        lock = self.p.lock()
        self.p.naps(f"100 flock -x {lock} sleep 3 & while flock -n -s {lock} true; do sleep 0.05; done")
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.sleeps(), [600])

    def test_cable_after_waking_ends_it(self):
        self.p.naps(f"100 echo 1 > {self.p.t}/sys/class/power_supply/usb/online")
        self.p.run()
        self.assertEqual(self.p.sleeps(), [600])

    def test_computer_on_usb_counts_as_a_cable(self):
        # the charger driver misses a cable put back in (no usb-valid
        # interrupt on the 636): the USB controller still sees the computer
        self.p.write("sys/class/udc/ci_hdrc.0/state", "configured\n")
        self.p.run()
        self.assertEqual(self.p.code, 3)
        self.assertIn("plugged in", self.p.out)
        self.assertEqual(self.p.sleeps(), [])

    def test_unplugged_usb_controller_lets_it_sleep(self):
        # with the cable out the 636's controller says "suspended", never
        # "not attached" (it is not told that the cable went, 12/15)
        self.p.write("sys/class/udc/ci_hdrc.0/state", "suspended\n")
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.sleeps()[:1], [600])

    def test_usb_cable_in_after_waking_ends_it(self):
        self.p.naps(f"100 echo powered > {self.p.t}/sys/class/udc/ci_hdrc.0/state")
        self.p.run()
        self.assertEqual(self.p.sleeps(), [600])

    def test_controller_stuck_configured_but_no_usb_power_sleeps(self):
        # 16 Dec: the cable pulled out of a computer, the controller kept
        # saying "configured" and the phone stayed awake for 70 minutes.
        # The PMIC's usb-valid line (0x1310 bit 1) says there is no cable
        self.p.write("sys/class/udc/ci_hdrc.0/state", "configured\n")
        self.p.pmic_usb("01")
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.sleeps()[:1], [600])
        self.assertIn("no power on USB", self.p.read("var/log/cheip-sleep.txt"))

    def test_usb_power_confirms_the_cable(self):
        self.p.write("sys/class/udc/ci_hdrc.0/state", "configured\n")
        self.p.pmic_usb("03")
        self.p.run()
        self.assertEqual(self.p.code, 3)
        self.assertIn("plugged in", self.p.out)

    def test_charger_says_online_but_no_usb_power_sleeps(self):
        self.p.write("sys/class/power_supply/usb/online", "1\n")
        self.p.pmic_usb("00")
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.sleeps()[:1], [600])

    def test_no_alarm_left_behind(self):
        self.p.naps("100", "200")
        self.p.run()
        self.assertEqual(self.p.read("sys/class/rtc/rtc0/wakealarm").strip(), "0")


if __name__ == "__main__":
    unittest.main()
