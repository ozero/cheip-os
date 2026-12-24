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
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "cheip-sleep")
FREEZE = "echo freeze > /sys/power/state"

FAKE_FREEZE = """#!/bin/sh
T=%(t)s
asked=$(sed 's/^+//' $T/sys/class/rtc/rtc0/wakealarm)
echo "sleep $asked" >> $T/calls
echo "pets $(grep -a -c '^1064 80' $T/sys/kernel/debug/regmap/0-00/registers 2>/dev/null)" >> $T/calls
line=$(head -n1 $T/naps 2>/dev/null); sed -i 1d $T/naps 2>/dev/null
s=${line%%%% *}; [ -n "$s" ] || s=$asked
[ "$s" -le "$asked" ] || s=$asked
echo $(($(cat $T/sys/class/rtc/rtc0/since_epoch) + s)) > $T/sys/class/rtc/rtc0/since_epoch
case "$line" in *" "*) sh -c "${line#* }" ;; esac
exit 0
"""


def rpm_text(count, ticks):
    return (f"Count: {count}\nLast Entered At: 0\nLast Exited At: 0\n"
            f"Accumulated Duration: {ticks}\nClient Votes: 0x0\n")


def master_text(name, count, shutdown, bringup):
    return (f"{name}:\n\tLast shutdown @ {shutdown}\n\tLast bringup req @ {bringup}\n"
            f"\tLast bringup ack @ {bringup + 5}\n\tLast wakeup idx: 0\n\tLast XO shutdown enter @ 0\n"
            f"\tLast XO shutdown exit @ 0\n\tXO total duration: 0\n\tLast sleep transition duration: 0\n"
            f"\tLast wake transition duration: 0\n\tXO shutdown count: 0\n\tWakeup reason: 0x0\n"
            f"\tShutdown count: {count}\n\tActive cores bitmask: 0x1\n")


INTERRUPTS = """           CPU0       CPU1       CPU2       CPU3       
 18:       {t}       {t}       {t}       {t}     GIC-0  27 Level     arch_timer
 19:          {m}          0          0          0     GIC-0  35 Edge      arch_mem_timer
 41:          {s}          1          0          0     GIC-0  57 Edge      qcom-smd
 55:          {r}          0          0          0   pm8226  61 Edge      pm8xxx_rtc_alarm
 60:          1          1          0          0     GIC-0  59 Edge      smp2p modem
IPI0:         {i}         {i}         {i}         {i}       Rescheduling interrupts
Err:          0
"""

# the wake interrupts of the 636: smd-edge is one per remote processor
WAKE_IRQS = """           CPU0       CPU1       CPU2       CPU3       
 35:          1          0          0          0   pm8226  61 Edge      pm8xxx_rtc_alarm
 55:         10          0          0          0     GIC-0 200 Edge      smd-edge
102:        900          0          0          0     GIC-0  57 Edge      smd-edge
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
                              f'[ -e {t}/modprobe-fails-$1 ] && {{ echo "modprobe: ERROR: could not insert \'$1\': Invalid argument" >&2; exit 1; }}\n'
                              f'mkdir -p {t}/sys/module/$1\n')
        self.tool("pidof", "exit 1\n")
        self.tool("poweroff", f'echo poweroff >> {t}/calls\n')
        self.tool("sync", f'echo sync >> {t}/calls\n')
        self.tool("fake-freeze", FAKE_FREEZE.split("\n", 1)[1] % {"t": t})
        # cheip-login1: says the line in login1-line, ends on TERM
        self.write("login1-line", "quiet\n")
        self.tool("cheip-login1", f'echo "login1 start $*" >> {t}/calls\n'
                                  f'[ -e {t}/login1-screen-on ] && rm -f {t}/run/cheip-screen-off\n'
                                  f'trap \'echo "login1 term" >> {t}/calls; [ -e {t}/login1-slow ] && sleep 0.5; echo "login1 exited" >> {t}/calls; exit 0\' TERM\n'
                                  f'cat {t}/login1-line\n'
                                  'while :; do sleep 30 & wait $!; done\n')
        with open(SCRIPT) as f:
            text = f.read()
        assert text.count(FREEZE) == 1
        text = text.replace(FREEZE, "fake-freeze")
        # /proc/sys/ (the boot id) holds "/sys/": moved once, as a whole
        text = text.replace("/proc/sys/", "\0procsys\0")
        for p in ("/sys/", "/run/", "/var/", "/proc/"):
            text = text.replace(p, t + p)
        text = text.replace("\0procsys\0", t + "/proc/sys/")
        assert text.count("AWAKE=5\n") == 1
        text = text.replace("AWAKE=5\n", "AWAKE=0\n")
        assert text.count("LOGIN1=/usr/libexec/cheip/cheip-login1\n") == 1
        text = text.replace("LOGIN1=/usr/libexec/cheip/cheip-login1\n", f"LOGIN1={t}/bin/cheip-login1\n")
        assert text.count("LOWBAT_RECHECK=2\n") == 1
        text = text.replace("LOWBAT_RECHECK=2\n", "LOWBAT_RECHECK=0\n")
        assert text.count("LOGIN1_WAIT=50\n") == 1
        text = text.replace("LOGIN1_WAIT=50\n", "LOGIN1_WAIT=5\n")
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

    def usb(self, udc=None, online=None, pmic=None):
        """What the 636 says about its USB connector: the controller's state,
        the charger driver's online, the PMIC's usb-valid register (0x1310)"""
        if udc is not None:
            self.write("sys/class/udc/ci_hdrc.0/state", udc + "\n")
        if online is not None:
            self.write("sys/class/power_supply/usb/online", f"{online}\n")
        if pmic is not None:
            self.pmic_usb(pmic)

    def data_link(self):
        """A computer that has set the phone's USB gadget up"""
        return self.usb("configured", 1, "03")

    def pets(self):
        """How many charger watchdog pets (0x1064 = 80) were written when each sleep began"""
        return [int(line.split()[1]) for line in self.read("calls").splitlines()
                if line.startswith("pets ") and line.split()[1].isdigit()]

    def naps(self, *lines):
        self.write("naps", "".join(line + "\n" for line in lines))

    def run(self, secs="600"):
        # busybox timeout leaves its watcher up to a second after the command,
        # holding the lock it inherited: wait for it, as the shell's next ask
        # (half a minute later) would
        lock = os.path.join(self.t, "run", "cheip-sleep.lock")
        for _ in range(50):
            if not os.path.exists(lock):
                break
            with open(lock) as f:
                try:
                    fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    break
                except BlockingIOError:
                    time.sleep(0.1)
        env = dict(os.environ, PATH=os.path.join(self.t, "bin") + ":" + os.environ["PATH"])
        r = subprocess.run(["sh", os.path.join(self.t, "cheip-sleep"), secs],
                           env=env, capture_output=True, text=True, timeout=60)
        self.code, self.out = r.returncode, r.stdout + r.stderr
        return self

    def sleeps(self):
        return [int(line.split()[1]) for line in self.read("calls").splitlines() if line.startswith("sleep")]

    def syncs(self):
        return [line for line in self.read("calls").splitlines() if line == "sync"]

    def modprobes(self):
        return [line for line in self.read("calls").splitlines() if line.startswith("modprobe")]

    def lock(self):
        return os.path.join(self.t, "run", "cheip-phone.lock")

    def rpm(self, name, count, ticks):
        os.makedirs(os.path.join(self.t, "sys/kernel/debug/qcom_stats"), exist_ok=True)
        self.write("sys/kernel/debug/qcom_stats/" + name, rpm_text(count, ticks))

    def master(self, name, count, shutdown, bringup):
        """One file of the kernel's rpm_master_stats, as the 636 shows it"""
        d = os.path.join(self.t, "sys/kernel/debug/qcom_rpm_master_stats")
        os.makedirs(d, exist_ok=True)
        self.write("sys/kernel/debug/qcom_rpm_master_stats/" + name, master_text(name, count, shutdown, bringup))

    def cpuidle(self, cpu, state, name, usage, time):
        d = f"sys/devices/system/cpu/cpu{cpu}/cpuidle/state{state}"
        os.makedirs(os.path.join(self.t, d), exist_ok=True)
        self.write(d + "/name", name + "\n")
        self.write(d + "/usage", f"{usage}\n")
        self.write(d + "/time", f"{time}\n")

    def later(self, path, text):
        """A shell command for a nap line: the file gets this text while asleep"""
        # one file each: two naps can change the same file
        fd, staged = tempfile.mkstemp(dir=self.t, prefix="staged-")
        with os.fdopen(fd, "w") as f:
            f.write(text)
        return f"cp {staged} {self.t}/{path}"

    def summaries(self, regulators, clocks):
        for d in ("sys/kernel/debug/regulator", "sys/kernel/debug/clk"):
            os.makedirs(os.path.join(self.t, d), exist_ok=True)
        self.write("sys/kernel/debug/regulator/regulator_summary", regulators)
        self.write("sys/kernel/debug/clk/clk_summary", clocks)

    def awake_lines(self):
        return [l for l in self.read("var/log/cheip-sleep.txt").splitlines() if "awake after" in l]

    def awake_line(self):
        lines = self.awake_lines()
        return lines[0] if lines else ""

    def tracing(self):
        """tracefs as the 636's kernel has it: kprobe_events and instances/"""
        os.makedirs(os.path.join(self.t, "sys/kernel/tracing/instances"))
        self.write("sys/kernel/tracing/kprobe_events", "")

    def irq(self, n, name, hwirq):
        d = f"sys/kernel/irq/{n}"
        os.makedirs(os.path.join(self.t, d), exist_ok=True)
        self.write(d + "/actions", name + "\n")
        self.write(d + "/hwirq", f"{hwirq}\n")

    def trace(self, *events):
        """A shell command for a nap line: what the kernel traced during that
        sleep, (time, task, event, text) as the 636 writes them"""
        lines = "".join(f"{task:>16}     [000] d.h2. {ts:.6f}: {ev}: {text}\n" for ts, task, ev, text in events)
        return self.later("sys/kernel/tracing/instances/cheip-sleep/trace",
                          "# tracer: nop\n#\n" + lines)

    def run_args(self, *args):
        env = dict(os.environ, PATH=os.path.join(self.t, "bin") + ":" + os.environ["PATH"])
        r = subprocess.run(["sh", os.path.join(self.t, "cheip-sleep"), *args],
                           env=env, capture_output=True, text=True, timeout=60)
        self.code, self.out = r.returncode, r.stdout + r.stderr
        return self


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

    def test_syncs_once_per_series(self):
        self.p.naps("100", "100")
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(len(self.p.sleeps()), 3)
        self.assertEqual(len(self.p.syncs()), 1)

    def test_each_run_syncs_again(self):
        self.p.naps("100")
        self.p.run()
        self.p.naps("100")
        self.p.run()
        self.assertEqual(len(self.p.syncs()), 2)

    def calls(self):
        return self.p.read("calls").splitlines()

    def test_tells_modemmanager_once_per_series(self):
        self.p.naps("100", "100")
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(len(self.p.sleeps()), 3)
        self.assertEqual(len([c for c in self.calls() if c.startswith("login1 start --pid ")]), 1, self.calls())
        log = self.p.read("var/log/cheip-sleep.txt")
        self.assertEqual(log.count("modem notices: quiet"), 1, log)

    def test_wakes_modemmanager_when_the_series_ends(self):
        self.p.naps("100")
        self.p.run()
        calls = self.calls()
        self.assertIn("login1 term", calls)
        last_sleep = max(i for i, c in enumerate(calls) if c.startswith("sleep"))
        self.assertGreater(calls.index("login1 term"), last_sleep)

    def test_helper_gone_before_cheip_sleep_ends(self):
        self.p.write("login1-slow", "")
        self.p.naps("100")
        self.p.run()
        self.assertIn("login1 exited", self.calls())

    def test_sleeps_without_the_helper(self):
        os.remove(os.path.join(self.p.t, "bin", "cheip-login1"))
        self.p.naps("100")
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(len(self.p.sleeps()), 2)
        self.assertNotIn("modem notices", self.p.read("var/log/cheip-sleep.txt"))

    def test_helper_that_says_nothing(self):
        self.p.write("login1-line", "")
        self.p.naps("100")
        self.p.run()
        self.assertEqual(len(self.p.sleeps()), 2)
        self.assertIn("modem notices: -", self.p.read("var/log/cheip-sleep.txt"))

    def test_refused_first_nap_wakes_modemmanager(self):
        self.p.write("login1-screen-on", "")
        self.p.run()
        self.assertEqual(self.p.sleeps(), [])
        self.assertIn("login1 term", self.calls())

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

    # --- a computer on USB keeps it awake; a charger does not (20/12) ---
    # 20 Dec: the cable out at 00:57, the phone said "plugged in" all night
    # (the controller stuck on "configured", the PMIC line taken as yes when it
    # could not be read) and the battery ran out. Awake only with a data link
    # to a computer, and only when the controller, the charger driver and the
    # PMIC all say so; charging alone is no reason to stay awake

    def test_computer_with_a_data_link_keeps_it_awake(self):
        self.p.data_link()
        self.p.run()
        self.assertEqual(self.p.code, 3)
        self.assertIn("computer", self.p.out)
        self.assertEqual(self.p.sleeps(), [])

    def test_no_data_link_unless_all_three_say_so(self):
        for udc, online, pmic, what in (
                ("configured", 0, "03", "the charger driver says no cable"),
                ("configured", 1, "01", "the PMIC says no power"),
                ("configured", 1, "04", "the PMIC says no power (unplugged, 20/12)"),
                ("configured", 1, "07", "the PMIC says unplugged: bit 1 stays set, bit 2 is set (20/12 12:48)"),
                ("configured", 1, None, "the PMIC cannot be read"),
                ("not attached", 1, "03", "the controller says nothing is attached"),
        ):
            with self.subTest(what):
                p = Phone()
                self.addCleanup(shutil.rmtree, p.t)
                p.usb(udc, online, pmic)
                p.run()
                self.assertEqual(p.code, 0, p.out)
                # the nap is the short one only when the charger driver sees a cable
                self.assertEqual(p.sleeps()[:1], [100 if online else 600], p.out)

    def test_charger_without_a_computer_lets_it_sleep(self):
        # any state but "configured": a wall charger or a power bank (powered),
        # a computer that sleeps (suspended), one still setting up (default,
        # addressed)
        for udc in ("powered", "suspended", "default", "addressed"):
            with self.subTest(udc):
                p = Phone()
                self.addCleanup(shutil.rmtree, p.t)
                p.usb(udc, 1, "03")
                p.run()
                self.assertEqual(p.code, 0, p.out)
                self.assertEqual(p.sleeps()[:1], [100])

    def test_data_link_ignored_for_testing(self):
        self.p.data_link()
        self.p.write("var/lib/cheip/sleep-plugged", "")
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)

    def test_data_link_after_waking_ends_it(self):
        self.p.pmic_usb("03")
        self.p.naps(f"100 echo configured > {self.p.t}/sys/class/udc/ci_hdrc.0/state; "
                    f"echo 1 > {self.p.t}/sys/class/power_supply/usb/online")
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.sleeps(), [600])

    def test_charger_alone_after_waking_does_not_end_it(self):
        self.p.naps(f"100 echo 1 > {self.p.t}/sys/class/power_supply/usb/online")
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.sleeps()[0], 600)
        self.assertGreater(len(self.p.sleeps()), 1)

    def test_controller_stuck_configured_sleeps_and_says_so_once(self):
        # 16 Dec: the cable pulled out of a computer, the controller kept
        # saying "configured" and the phone stayed awake for 70 minutes
        self.p.usb("configured", 0, "04")
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.sleeps()[:1], [600])
        self.assertEqual(self.p.read("var/log/cheip-sleep.txt").count("taken as out"), 1)
        self.p.run()
        self.assertEqual(self.p.read("var/log/cheip-sleep.txt").count("taken as out"), 1)

    # --- charging while it sleeps (20/12) ---
    # The charger's watchdog (0x1062: 127 s at most) stops the charge when
    # nobody pets it (0x1064 = 80), and cheip-charge only pets while awake: on
    # a charger the naps are shorter than that and each starts with a pet

    def test_on_a_charger_each_nap_is_shorter_than_the_charger_watchdog(self):
        self.p.usb("powered", 1, "03")
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(len(self.p.sleeps()), 6)
        self.assertTrue(all(s <= 100 for s in self.p.sleeps()), self.p.sleeps())

    def test_on_a_charger_the_watchdog_is_petted_before_each_sleep(self):
        self.p.usb("powered", 1, "03")
        self.p.run()
        self.assertEqual(self.p.pets(), [1, 2, 3, 4, 5, 6])

    def test_charger_known_from_the_charger_driver_alone(self):
        # the PMIC cannot be read (no regmap): the charger driver still says so
        self.p.usb("powered", 1)
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(len(self.p.sleeps()), 6)
        self.assertTrue(all(s <= 100 for s in self.p.sleeps()), self.p.sleeps())

    def test_the_pmic_alone_is_not_a_charger(self):
        # 20 Dec 12:48: the cable out, the PMIC's 0x1310 read 07 (bit 1 set)
        # while the charger driver said offline and cheip-charge "cable out":
        # only the charger driver decides whether there is power to pet for
        for pmic in ("03", "07"):
            with self.subTest(pmic):
                p = Phone()
                self.addCleanup(shutil.rmtree, p.t)
                p.usb("suspended", 0, pmic)
                p.run()
                self.assertEqual(p.code, 0, p.out)
                self.assertEqual(p.sleeps(), [600])
                self.assertEqual(p.pets(), [0])
                self.assertNotIn("; charge", p.awake_line())

    def test_on_a_charger_the_record_says_whether_it_was_still_charging(self):
        # the charge stopped during a sleep shows here: the watchdog bit
        self.p.usb("powered", 1, "03")
        self.p.write("sys/class/power_supply/battery/voltage_now", "3912000\n")
        self.p.write("sys/class/power_supply/battery/status", "Charging\n")
        self.p.run()
        self.assertTrue(self.p.awake_line().endswith("; battery 3912 mV; charge Charging"), self.p.awake_line())
        self.p.write("sys/class/power_supply/battery/status", "Discharging\n")
        self.p.run()
        self.assertTrue(self.p.awake_lines()[-1].endswith("; charge Discharging"), self.p.awake_lines()[-1])

    def test_unplugged_the_record_has_no_charge_field(self):
        self.p.usb("not attached", 0, "04")
        self.p.write("sys/class/power_supply/battery/voltage_now", "3912000\n")
        self.p.write("sys/class/power_supply/battery/status", "Discharging\n")
        self.p.run()
        self.assertTrue(self.p.awake_line().endswith("; battery 3912 mV"), self.p.awake_line())

    def test_unplugged_it_sleeps_long_and_pets_nothing(self):
        self.p.usb("not attached", 0, "04")
        self.p.run()
        self.assertEqual(self.p.sleeps(), [600])
        self.assertEqual(self.p.pets(), [0])

    def test_charger_comes_after_waking_naps_get_short(self):
        self.p.pmic_usb("04")
        self.p.naps(f"100 echo 1 > {self.p.t}/sys/class/power_supply/usb/online")
        self.p.run()
        self.assertEqual(self.p.sleeps()[:2], [600, 100])

    def test_a_full_log_is_kept_as_the_older_one(self):
        # 20 Dec: the log reached its size and the sleeps of the minutes
        # before, the ones being checked, were gone with it
        old = "2026-12-20 13:00:00 the oldest line\n" + "x" * 199990 + "\n"
        self.p.write("var/log/cheip-sleep.txt", old)
        self.p.run()
        self.assertEqual(self.p.read("var/log/cheip-sleep.txt.1"), old)
        self.assertNotIn("the oldest line", self.p.read("var/log/cheip-sleep.txt"))
        self.assertIn("sleeping", self.p.read("var/log/cheip-sleep.txt"))

    # --- never asleep for good without anyone knowing, never to the end of the battery (20/12) ---

    def aged(self, path, seconds):
        """The file as it was the given seconds ago"""
        full = os.path.join(self.p.t, path)
        then = time.time() - seconds
        os.utime(full, (then, then))

    def test_stay_awake_reason_is_said_again_every_ten_minutes(self):
        # 20 Dec: "awake: plugged in" once, then ten hours of nothing
        self.p.data_link()
        self.p.run()
        self.p.run()
        log = self.p.read("var/log/cheip-sleep.txt")
        self.assertEqual(log.count("awake: connected to a computer"), 1, log)
        self.aged("run/cheip-sleep-why", 700)
        self.p.run()
        log = self.p.read("var/log/cheip-sleep.txt")
        self.assertEqual(log.count("awake: connected to a computer"), 2, log)
        self.assertIn("still", log.splitlines()[-1])

    def test_a_fresh_stay_awake_reason_is_not_said_again(self):
        self.p.data_link()
        self.p.run()
        self.aged("run/cheip-sleep-why", 300)
        self.p.run()
        self.assertEqual(self.p.read("var/log/cheip-sleep.txt").count("awake: connected"), 1)

    def test_each_nap_leaves_the_time_of_the_last_sleep(self):
        self.p.run()
        self.assertTrue(os.path.exists(os.path.join(self.p.t, "run/cheip-sleep-last")))

    def test_no_nap_no_time_of_the_last_sleep(self):
        self.p.data_link()
        self.p.run()
        self.assertFalse(os.path.exists(os.path.join(self.p.t, "run/cheip-sleep-last")))

    def low_battery(self, mv="3489", online=0):
        self.p.write("sys/class/power_supply/battery/voltage_now", f"{mv}000\n")
        self.p.usb("not attached", online, "04")

    def test_empty_battery_off_the_charger_powers_off_instead_of_sleeping(self):
        # about 3% of the BL-5H (the shell's table: 3549 mV at rest, the
        # terminals read lower under load); nothing is left to sleep on
        self.low_battery("3489")
        self.p.run()
        self.assertEqual(self.p.code, 3, self.p.out)
        self.assertEqual(self.p.sleeps(), [])
        self.assertIn("poweroff", self.p.read("calls").splitlines())
        self.assertIn("battery", self.p.read("var/log/cheip-sleep.txt").splitlines()[-1])
        self.assertIn("3489", self.p.read("var/log/cheip-sleep.txt").splitlines()[-1])

    def test_low_battery_on_a_charger_sleeps_as_usual(self):
        self.low_battery("3489", online=1)
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertNotIn("poweroff", self.p.read("calls").splitlines())

    def test_battery_above_the_limit_sleeps(self):
        self.low_battery("3501")
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertNotIn("poweroff", self.p.read("calls").splitlines())

    def test_unreadable_battery_does_not_power_off(self):
        self.p.usb("not attached", 0, "04")
        self.p.run()
        self.assertNotIn("poweroff", self.p.read("calls").splitlines())

    def test_a_call_is_not_cut_for_the_battery(self):
        self.low_battery("3489")
        with open(self.p.lock(), "w") as f:
            fcntl.flock(f, fcntl.LOCK_EX)
            self.p.run()
        self.assertNotIn("poweroff", self.p.read("calls").splitlines())

    def test_a_computer_on_usb_is_not_cut_for_the_battery(self):
        self.p.data_link()
        self.p.write("sys/class/power_supply/battery/voltage_now", "3489000\n")
        self.p.run()
        self.assertNotIn("poweroff", self.p.read("calls").splitlines())

    def test_a_reading_that_recovers_does_not_power_off(self):
        # read again before acting (a load spike, a bad ADC value)
        self.low_battery("3489")
        self.p.tool("sleep", f'echo 3600000 > {self.p.t}/sys/class/power_supply/battery/voltage_now\n'
                              'exec /bin/sleep "$@"\n')
        self.p.run()
        self.assertNotIn("poweroff", self.p.read("calls").splitlines())

    def test_poweroff_switched_off_by_a_file(self):
        self.low_battery("3489")
        self.p.write("var/lib/cheip/no-lowbat-off", "")
        self.p.run()
        self.assertNotIn("poweroff", self.p.read("calls").splitlines())

    def test_no_alarm_left_behind(self):
        self.p.naps("100", "200")
        self.p.run()
        self.assertEqual(self.p.read("sys/class/rtc/rtc0/wakealarm").strip(), "0")


    # --- the record of each sleep (stage 0 of the deep sleep design) ---

    def test_record_shows_rpm_deep_sleep(self):
        self.p.rpm("vmin", 2, 192000000)
        self.p.rpm("xosd", 0, 0)
        self.p.naps("600 " + self.p.later("sys/kernel/debug/qcom_stats/vmin", rpm_text(5, 7680000000)))
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertIn("; vmin 3 390 s; xosd 0 0 s;", self.p.awake_line())

    def test_record_without_rpm_stats_still_sleeps(self):
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.sleeps(), [600])
        self.assertIn("; vmin -; xosd -;", self.p.awake_line())

    def test_record_counts_spc(self):
        cmds = []
        for cpu in range(4):
            self.p.cpuidle(cpu, 0, "WFI", 7, 7000)
            self.p.cpuidle(cpu, 1, "SPC", 0, 0)
            cmds.append(self.p.later(f"sys/devices/system/cpu/cpu{cpu}/cpuidle/state1/usage", "10\n"))
            cmds.append(self.p.later(f"sys/devices/system/cpu/cpu{cpu}/cpuidle/state1/time", "500000000\n"))
            cmds.append(self.p.later(f"sys/devices/system/cpu/cpu{cpu}/cpuidle/state0/usage", "99\n"))
        self.p.naps("600 " + "; ".join(cmds))
        self.p.run()
        self.assertIn("; spc 40 2000 s on 4 cpus;", self.p.awake_line())

    def clocks(self, boot, mono_ns):
        """/proc/uptime (boot time, counts the frozen sleep) and the monotonic
        clock in /proc/timer_list (stops while frozen), as on the 636"""
        return (self.p.later("proc/uptime", f"{boot} 100.00\n") + "; " +
                self.p.later("proc/timer_list", f"Timer List Version: v0.10\nHRTIMER_MAX_CLOCK_BASES: 8\nnow at {mono_ns} nsecs\n"))

    def test_record_counts_spc_while_frozen(self):
        # in s2idle the kernel counts SPC in state1/s2idle/usage, and its
        # clock stops: a core that entered once stayed in SPC until the wake.
        # The 636 on 17/12: 1 entry a core, uptime minus monotonic 3204 s
        cmds = [self.clocks("8704.16", 5500586840401)]
        for cpu in range(4):
            self.p.cpuidle(cpu, 0, "WFI", 7, 7000)
            self.p.cpuidle(cpu, 1, "SPC", 100, 900000000)
            os.makedirs(os.path.join(self.p.t, f"sys/devices/system/cpu/cpu{cpu}/cpuidle/state1/s2idle"))
            self.p.write(f"sys/devices/system/cpu/cpu{cpu}/cpuidle/state1/s2idle/usage", "5\n")
            cmds.append(self.p.later(f"sys/devices/system/cpu/cpu{cpu}/cpuidle/state1/usage", "304\n"))
            cmds.append(self.p.later(f"sys/devices/system/cpu/cpu{cpu}/cpuidle/state1/time", "907250000\n"))
            if cpu < 3:
                cmds.append(self.p.later(f"sys/devices/system/cpu/cpu{cpu}/cpuidle/state1/s2idle/usage",
                                         "7\n" if cpu == 0 else "6\n"))
        self.p.write("proc/uptime", "5492.54 100.00\n")
        self.p.write("proc/timer_list", "Timer List Version: v0.10\nnow at 5492536840401 nsecs\n")
        self.p.naps("600 " + "; ".join(cmds))
        self.p.run()
        self.assertIn("; spc 816 29 s on 4 cpus; frozen 3204 s, spc 4 entries on 3 cpus;", self.p.awake_line())

    def test_record_frozen_without_spc(self):
        self.p.write("proc/uptime", "5492.54 100.00\n")
        self.p.write("proc/timer_list", "now at 5492536840401 nsecs\n")
        self.p.naps("600 " + self.clocks("8704.16", 5500586840401))
        self.p.run()
        self.assertIn("; spc -; frozen 3204 s;", self.p.awake_line())

    def test_record_without_spc_says_so(self):
        self.p.cpuidle(0, 0, "WFI", 7, 7000)
        self.p.run()
        self.assertIn("; spc -; frozen -;", self.p.awake_line())

    def test_record_names_the_interrupts(self):
        self.p.write("proc/interrupts", INTERRUPTS.format(t=1000, m=5, s=2, r=0, i=10))
        self.p.naps("600 " + self.p.later("proc/interrupts", INTERRUPTS.format(t=1500, m=9, s=5, r=1, i=110)))
        self.p.run()
        line = self.p.awake_line()
        self.assertIn("; irqs qcom-smd 3, pm8xxx_rtc_alarm 1;", line)
        for name in ("arch_timer", "arch_mem_timer", "Rescheduling", "modem"):
            self.assertNotIn(name, line)

    # --- the firmware cache off before sleeping (stage 4, first step) ---

    KALLSYMS = "c0008000 T stext\nc0210cf8 T kallsyms_lookup_name\nc0210d90 T kallsyms_lookup\n"

    def fwcache_probes(self):
        return [m for m in self.p.modprobes() if "cheip_fwcache" in m]

    def test_turns_the_firmware_cache_off(self):
        # 18/12: without this the kernel read 43 MB of firmware again before
        # every sleep, 2.3 s each time
        self.p.write("proc/kallsyms", self.KALLSYMS)
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.modprobes(), ["modprobe cheip_wake", "modprobe cheip_fwcache lookup=0xc0210cf8"])
        self.assertEqual(self.p.sleeps(), [600])

    def test_firmware_cache_already_off(self):
        self.p.write("proc/kallsyms", self.KALLSYMS)
        os.makedirs(os.path.join(self.p.t, "sys/module/cheip_fwcache"))
        self.p.run()
        self.assertEqual(self.fwcache_probes(), [])
        self.assertEqual(self.p.sleeps(), [600])

    def test_firmware_cache_off_without_the_modem(self):
        self.p.modem("disabled")
        self.p.write("proc/kallsyms", self.KALLSYMS)
        self.p.run()
        self.assertEqual(self.p.modprobes(), ["modprobe cheip_fwcache lookup=0xc0210cf8"])

    def test_sleeps_when_the_firmware_cache_stays_on(self):
        self.p.write("proc/kallsyms", self.KALLSYMS)
        open(os.path.join(self.p.t, "modprobe-fails-cheip_fwcache"), "w").close()
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.sleeps(), [600, 600])
        notes = [l for l in self.p.read("var/log/cheip-sleep.txt").splitlines() if "firmware cache stays on:" in l]
        self.assertEqual(len(notes), 1, notes)
        self.assertIn("Invalid argument", notes[0])

    def test_no_kernel_addresses(self):
        # kptr_restrict, or not root: every address reads 0
        self.p.write("proc/kallsyms", "00000000 T stext\n00000000 T kallsyms_lookup_name\n")
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.fwcache_probes(), [])
        self.assertEqual(self.p.sleeps(), [600])
        self.assertIn("firmware cache stays on:", self.p.read("var/log/cheip-sleep.txt"))

    # --- a cable plugged in wakes the phone (19/12) ---

    CHARGER = "proc/device-tree/soc/spmi@fc4cf000/pm8226@0/charger@1000"

    def plug_probes(self):
        return [m for m in self.p.modprobes() if "cheip_plug" in m]

    def test_cable_wakes_the_phone(self):
        # 19/12: qcom_smbb arms no interrupt, a cable plugged in during sleep
        # went unseen until the power key; cheip_plug arms chg-gone/usb-valid
        os.makedirs(os.path.join(self.p.t, self.CHARGER))
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.plug_probes(), ["modprobe cheip_plug"])
        self.assertEqual(self.p.sleeps(), [600])

    def test_cable_wake_already_on(self):
        os.makedirs(os.path.join(self.p.t, self.CHARGER))
        os.makedirs(os.path.join(self.p.t, "sys/module/cheip_plug"))
        self.p.run()
        self.assertEqual(self.plug_probes(), [])
        self.assertEqual(self.p.sleeps(), [600])

    def test_no_charger_no_cable_wake(self):
        self.p.run()
        self.assertEqual(self.plug_probes(), [])
        self.assertEqual(self.p.sleeps(), [600])

    def test_sleeps_when_the_cable_cannot_wake_it(self):
        os.makedirs(os.path.join(self.p.t, self.CHARGER))
        open(os.path.join(self.p.t, "modprobe-fails-cheip_plug"), "w").close()
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.sleeps(), [600, 600])
        notes = [l for l in self.p.read("var/log/cheip-sleep.txt").splitlines() if "will not wake the phone:" in l]
        self.assertEqual(len(notes), 1, notes)
        self.assertIn("Invalid argument", notes[0])

    # --- what woke the phone (stage 4, first step) ---

    def asleep(self, *events, start=100.0, frozen=300.0):
        """A sleep as the 636 traces it: prep 0.12 s, then frozen from
        start + 0.3 to start + frozen; events are (time, event, text)"""
        sh = "cheip-sleep-18818"
        out = [(start, sh, "suspend_resume", "suspend_enter[1] begin"),
               (start + 0.12, sh, "suspend_resume", "freeze_processes[0] begin"),
               (start + 0.124, sh, "suspend_resume", "freeze_processes[0] end"),
               (start + 0.3, sh, "suspend_resume", "machine_suspend[1] begin"),
               (start + frozen + 0.001, sh, "suspend_resume", "machine_suspend[1] end")]
        out += [(t, "<idle>-0", ev, text) for t, ev, text in events]
        return self.p.trace(*sorted(out))

    def woken_by_irq(self, n, t=399.999):
        return (t, "wake_irq", f"(pm_system_irq_wakeup+0x0/0x80) irq={n}")

    def qmi(self, t, svc, f, m, b0=1, probe="qmi", where="rpmsg_wwan_ctrl_callback+0x0/0x6c"):
        return (t, probe, f"({where}) len=40 b0={b0} svc={svc} f={f} m={m} mc={(m & 0xff) << 8}")

    def modem_irqs(self):
        self.p.tracing()
        self.p.irq(102, "smd-edge", 57)
        self.p.irq(35, "pm8xxx_rtc_alarm", 61)
        self.p.write("proc/interrupts", WAKE_IRQS)

    def test_record_defines_the_probes_once(self):
        self.p.tracing()
        os.makedirs(os.path.join(self.p.t, "sys/kernel/tracing/events/cheip_sleep/qrtr"))
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.read("sys/kernel/tracing/kprobe_events").splitlines(), [
            "p:cheip_sleep/wake_irq pm_system_irq_wakeup irq=%r0:u32",
            "p:cheip_sleep/qmi rpmsg_wwan_ctrl:rpmsg_wwan_ctrl_callback len=%r2 b0=+0(%r1):u8 svc=+4(%r1):u8 f=+6(%r1):u8 m=+9(%r1):u16 mc=+8(%r1):u16",
            "p:cheip_sleep/ept rpmsg_ept_cb len=%r2 b0=+0(%r1):u8 svc=+4(%r1):u8 f=+6(%r1):u8 m=+9(%r1):u16 mc=+8(%r1):u16",
        ])
        self.assertEqual(self.p.read("sys/kernel/tracing/instances/cheip-sleep/buffer_size_kb"), "64\n")
        # recorded only while asleep
        self.assertEqual(self.p.read("sys/kernel/tracing/instances/cheip-sleep/tracing_on"), "0\n")

    def test_record_names_what_woke_the_phone(self):
        # the 636 on 18/12: the modem's smd-edge (one of four) and two NAS
        # indications in the second after the wake
        self.modem_irqs()
        self.p.naps("600 " + self.asleep(self.woken_by_irq(102),
                                         self.qmi(400.010, 3, 4, 36), self.qmi(400.020, 3, 4, 79)))
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertIn("; woke smd-edge/57: nas 0x0024 ind, nas 0x004f ind; prep 0.1 s;", self.p.awake_line())

    def test_record_wake_by_the_alarm(self):
        self.modem_irqs()
        self.p.naps("600 " + self.asleep(self.woken_by_irq(35)))
        self.p.run()
        self.assertIn("; woke pm8xxx_rtc_alarm; prep 0.1 s;", self.p.awake_line())

    def test_record_decodes_phone_qrtr_and_at(self):
        self.modem_irqs()
        self.p.naps("600 " + self.asleep(
            self.woken_by_irq(102),
            self.qmi(400.010, 1, 4, 34, probe="ept", where="rpmsg_ept_cb+0x0/0x50"),
            (400.020, "qrtr", "(qcom_smd_qrtr_callback+0x0/0x70) len=48 type=1 port=16390 f=4 m=34"),
            self.qmi(400.030, 0, 0, 0, b0=65),
            self.qmi(400.040, 3, 4, 36)))
        self.p.run()
        self.assertIn("; woke smd-edge/57: phone:wds 0x0022 ind, qrtr 16390 0x0022 ind, at; prep",
                      self.p.awake_line())

    def test_record_decodes_requests_responses_and_control(self):
        self.modem_irqs()
        self.p.naps("600 " + self.asleep(
            self.woken_by_irq(102),
            (400.010, "qmi", "(rpmsg_wwan_ctrl_callback+0x0/0x6c) len=20 b0=1 svc=0 f=2 m=0 mc=39"),
            self.qmi(400.020, 0x24, 2, 0x20),
            (400.030, "qrtr", "(qcom_smd_qrtr_callback+0x0/0x70) len=20 type=6 port=16390 f=0 m=0")))
        self.p.run()
        self.assertIn("; woke smd-edge/57: ctl 0x0027 ind, pdc 0x0020 resp, qrtr ctl 6; prep",
                      self.p.awake_line())

    def test_record_wake_without_an_interrupt(self):
        # the RTC's own wakeup source comes after the wake (ksoftirqd, 18/12):
        # not the cause
        self.modem_irqs()
        self.p.naps("600 " + self.asleep(
            (250.0, "wakeup_source_activate", "alarmtimer state=0x2a50001"),
            (400.004, "wakeup_source_activate", "fc4cf000.spmi:pm8226@0:rtc@6000 state=0x440001")))
        self.p.run()
        self.assertIn("; woke ws alarmtimer; prep", self.p.awake_line())

    def test_record_ignores_messages_before_the_sleep(self):
        # ModemManager talking while the phone gets ready, and a message more
        # than a second after the wake: neither woke it
        self.modem_irqs()
        self.p.naps("600 " + self.asleep(self.qmi(100.2, 3, 4, 36), self.woken_by_irq(35),
                                         self.qmi(401.5, 3, 4, 79)))
        self.p.run()
        self.assertIn("; woke pm8xxx_rtc_alarm; prep 0.1 s;", self.p.awake_line())

    def test_each_nap_has_its_own_cause(self):
        self.modem_irqs()
        self.p.naps("100 " + self.asleep(self.woken_by_irq(35)),
                    "100 " + self.asleep(self.woken_by_irq(102, 799.999), self.qmi(800.01, 3, 4, 36), start=500.0))
        self.p.run()
        lines = self.p.awake_lines()
        self.assertEqual(len(lines), 3, lines)
        self.assertIn("; woke pm8xxx_rtc_alarm; prep 0.1 s;", lines[0])
        self.assertIn("; woke smd-edge/57: nas 0x0024 ind; prep 0.1 s;", lines[1])
        # nothing traced in the third: nothing left over from the others
        self.assertIn("; woke -; prep -;", lines[2])

    def test_record_without_tracefs(self):
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.sleeps(), [600])
        self.assertIn("; frozen -; rpm -; woke -; prep -; irqs", self.p.awake_line())

    def test_battery_from_the_pmic_adc(self):
        # the 636: smbb-bif has no voltage; the shell's sys::vbat_mv() reads
        # pm8226 VADC channel 6 (vbat_sns) raw against 14 (ground) and 10
        # (1.25 V), prescale 1/3. Values read on the 636, 17/12, charging
        adc = "sys/bus/iio/devices/iio:device2/"
        for d in ("sys/bus/iio/devices/iio:device0", adc):
            os.makedirs(os.path.join(self.p.t, d))
        self.p.write("sys/bus/iio/devices/iio:device0/name", "kx023-1025\n")
        self.p.write(adc + "name", "fc4cf000.spmi:pm8226@0:adc@3100\n")
        for f, v in (("in_voltage6_raw", 39140), ("in_voltage14_raw", 24789),
                     ("in_voltage10_raw", 37531), ("in_voltage10_input", 1251970)):
            self.p.write(adc + f, f"{v}\n")
        self.p.run()
        self.assertTrue(self.p.awake_line().endswith("; battery 4230 mV"), self.p.awake_line())

    def test_battery_in_the_record(self):
        self.p.write("sys/class/power_supply/battery/voltage_now", "3912000\n")
        self.p.run()
        self.assertTrue(self.p.awake_line().endswith("; battery 3912 mV"), self.p.awake_line())

    def test_state_snapshot_once_per_series(self):
        self.p.summaries(" regulator  use open\n s4   1   1   0 unknown  1800mV\n",
                         "                                 enable  prepare  protect\n"
                         "   clock                          count    count    count        rate\n"
                         "------------------------------------------------------------------\n"
                         " xo_board                            5        5        0        19200000\n"
                         " gcc_off_clk                         0        0        0        100000\n")
        self.p.naps("100 " + self.p.later("sys/kernel/debug/regulator/regulator_summary", "changed-line\n"), "200")
        self.p.run()
        self.assertEqual(len(self.p.sleeps()), 3)
        state = self.p.read("var/log/cheip-sleep-state.txt")
        self.assertIn("== regulators", state)
        self.assertIn("s4", state)
        self.assertIn("== clocks on", state)
        self.assertIn("xo_board", state)
        self.assertNotIn("gcc_off_clk", state)
        self.assertNotIn("changed-line", state)

    def test_report_sums_since_the_marker(self):
        self.p.write("var/log/cheip-sleep.txt",
                     "2026-12-17 20:00:00 awake after 100 s (status 0); vmin 1 50 s; xosd 0 0 s; spc 4 90 s on 4 cpus; irqs qcom-smd 2; battery 3950 mV\n"
                     "2026-12-17 21:00:00 report start\n"
                     "2026-12-17 21:10:00 sleeping (at most 600 s)\n"
                     "2026-12-17 21:20:00 awake after 600 s (status 0); vmin 3 300 s; xosd 1 100 s; spc 40 2000 s on 4 cpus; irqs qcom-smd 3, pm8xxx_rtc_alarm 1; battery 3912 mV\n"
                     "2026-12-17 21:30:00 awake after 400 s (status 0); vmin 0 0 s; xosd 0 0 s; spc -; irqs qcom-smd 1; battery 3900 mV\n")
        self.p.run_args("report")
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.out.splitlines(), [
            "since 2026-12-17 21:00:00",
            "2 sleeps, 1000 s asleep",
            "vmin: 300 s (30%), xosd: 100 s (10%)",
            "cores in SPC: 2000 s of 2400 (83%)",
            "rpm sleeps: -",
            "awake through a whole sleep: -",
            "woken by: -",
            "prep: -",
            "interrupts while asleep: qcom-smd 4, pm8xxx_rtc_alarm 1",
            "battery: 3912 mV -> 3900 mV",
        ])

    def test_report_counts_the_frozen_spc(self):
        # the 636, 17/12: one sleep of 3212 s with SPC on all four cores
        self.p.write("var/log/cheip-sleep.txt",
                     "2026-12-17 16:56:14 report start\n"
                     "2026-12-17 17:52:36 awake after 3212 s (status 0); vmin 0 0 s; xosd 0 0 s; spc 816 29 s on 4 cpus; frozen 3204 s, spc 4 entries on 4 cpus; irqs mmc0 64, mmc1 57, smd-edge 39; battery 4031 mV\n"
                     "2026-12-17 18:52:36 awake after 100 s (status 0); vmin 0 0 s; xosd 0 0 s; spc 10 5 s on 4 cpus; frozen 90 s, spc 2 entries on 2 cpus; irqs -; battery 4030 mV\n")
        self.p.run_args("report")
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertIn("cores in SPC: 13030 s of 13248 (98%)", self.p.out.splitlines())

    def report_lines(self, *tails):
        """Log lines after a "report start": each tail is what follows "frozen" """
        self.p.write("var/log/cheip-sleep.txt",
                     "2026-12-18 09:00:00 awake after 50 s (status 0); vmin -; xosd -; spc -; frozen -; woke irq 9: nas 0x0001 ind; prep 9.9 s; irqs -; battery 4100 mV\n"
                     "2026-12-18 10:00:00 report start\n" +
                     "".join(f"2026-12-18 10:{i:02d}:00 awake after 100 s (status 0); vmin -; xosd -; spc -; frozen 90 s; {t}; irqs smd-edge 1; battery 4000 mV\n"
                             for i, t in enumerate(tails)))
        self.p.run_args("report")
        self.assertEqual(self.p.code, 0, self.p.out)
        return self.p.out.splitlines()

    def test_report_counts_the_wake_causes(self):
        out = self.report_lines("woke smd-edge/57: nas 0x0024 ind; prep 2.3 s",
                                "woke pm8xxx_rtc_alarm; prep 2.3 s",
                                "woke smd-edge/57: nas 0x004f ind, nas 0x0024 ind; prep 2.3 s",
                                "woke -; prep -",
                                "woke smd-edge/57: nas 0x0024 ind; prep 2.3 s")
        self.assertIn("woken by: smd-edge/57 nas 0x0024 ind 2, pm8xxx_rtc_alarm 1, smd-edge/57 nas 0x004f ind 1", out)

    def test_report_names_five_causes_at_most(self):
        out = self.report_lines(*[f"woke irq {n}; prep -" for n in (1, 2, 2, 3, 4, 5, 6, 6, 6)])
        self.assertIn("woken by: irq 6 3, irq 2 2, irq 1 1, irq 3 1, irq 4 1", out)

    def test_report_prep_average(self):
        out = self.report_lines("woke -; prep 0.1 s", "woke -; prep 0.3 s", "woke -; prep -")
        self.assertIn("prep: 0.2 s on average (2 sleeps)", out)
        self.assertIn("woken by: -", out)

    def test_report_start_appends_the_marker(self):
        self.p.write("var/log/cheip-sleep.txt", "2026-12-17 20:00:00 awake after 100 s (status 0)\n")
        self.p.run_args("report", "start")
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertTrue(self.p.read("var/log/cheip-sleep.txt").splitlines()[-1].endswith(" report start"))
        self.assertEqual(self.p.sleeps(), [])

    # --- which processors told the RPM they slept (before stage 3, 19/12) ---

    MASTERS_DT = "proc/device-tree/remoteproc/master-stats"

    def test_record_rpm_masters(self):
        # the 636, 19/12: the apps never sleep, the ADSP stayed awake for hours
        self.p.master("APSS", 0, 0, 0)
        self.p.master("MPSS", 100, 1000, 2000)
        self.p.master("LPSS", 33, 614323494188, 614445803041)
        self.p.master("PRONTO", 5, 9000, 8000)
        self.p.naps("600 " + self.p.later("sys/kernel/debug/qcom_rpm_master_stats/MPSS",
                                          master_text("MPSS", 150, 5000, 6000)))
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertIn("; rpm apss 0, mpss 50, lpss 0, pronto 0; awake through: apss, lpss;", self.p.awake_line())

    def test_record_rpm_master_missing(self):
        self.p.master("APSS", 0, 0, 0)
        self.p.master("MPSS", 7, 100, 200)
        self.p.run()
        self.assertIn("; rpm apss 0, mpss 0, lpss -, pronto -; awake through: apss, mpss;", self.p.awake_line())

    def test_record_without_master_stats(self):
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertIn("; rpm -; woke", self.p.awake_line())

    def test_loads_master_stats_where_the_tree_has_them(self):
        os.makedirs(os.path.join(self.p.t, self.MASTERS_DT))
        self.p.run()
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.modprobes(), ["modprobe cheip_wake", "modprobe rpm_master_stats"])
        self.assertEqual(self.p.sleeps(), [600, 600])

    def test_no_master_stats_without_the_tree(self):
        self.p.run()
        self.assertEqual([m for m in self.p.modprobes() if "rpm_master_stats" in m], [])

    def test_master_stats_not_loaded_said_once(self):
        os.makedirs(os.path.join(self.p.t, self.MASTERS_DT))
        open(os.path.join(self.p.t, "modprobe-fails-rpm_master_stats"), "w").close()
        self.p.run()
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.sleeps(), [600, 600])
        notes = [l for l in self.p.read("var/log/cheip-sleep.txt").splitlines() if "RPM master stats not shown:" in l]
        self.assertEqual(len(notes), 1, notes)
        self.assertIn("Invalid argument", notes[0])

    def test_report_rpm_masters(self):
        out = self.report_lines("rpm apss 0, mpss 50, lpss 0, pronto 2; awake through: apss, lpss; woke -; prep -",
                                "rpm apss 0, mpss 30, lpss 1, pronto -; awake through: apss; woke -; prep -",
                                "rpm -; woke -; prep -")
        self.assertIn("rpm sleeps: apss 0, mpss 80, lpss 1, pronto 2 (2 sleeps)", out)
        self.assertIn("awake through a whole sleep: apss 2, lpss 1 of 2", out)

    def test_report_rpm_nobody_awake_through(self):
        out = self.report_lines("rpm apss 3, mpss 50, lpss 1, pronto 2; awake through: -; woke -; prep -")
        self.assertIn("awake through a whole sleep: nobody of 1", out)

    # --- the cores power down (SPC) while asleep: stage 2 (19/12) ---

    SAW_DT = "proc/device-tree/soc/power-manager@f9089000"
    BOOT = "4f9d0c1e-6a7b-4c2d-9e8f-0a1b2c3d4e5f"

    def spc_states(self):
        """cheip_idle's states on the four cores (SPC off), the 636's tree,
        this boot's id, kallsyms; sync and each nap note what they see"""
        t = self.p.t
        for cpu in range(4):
            self.p.cpuidle(cpu, 0, "WFI", 7, 7000)
            self.p.cpuidle(cpu, 1, "SPC", 0, 0)
            self.p.write(f"sys/devices/system/cpu/cpu{cpu}/cpuidle/state1/disable", "1\n")
        os.makedirs(os.path.join(t, self.SAW_DT))
        os.makedirs(os.path.join(t, "proc/sys/kernel/random"))
        self.p.write("proc/sys/kernel/random/boot_id", self.BOOT + "\n")
        self.p.write("proc/kallsyms", self.KALLSYMS)
        self.p.tool("sync", f'echo "sync guard=$(cat {t}/var/lib/cheip/spc-sleeping 2>/dev/null)" >> {t}/calls\n')

    def seen_asleep(self):
        """A nap command: the SPC switches and the guard as they are while asleep"""
        t = self.p.t
        return (f"echo \"asleep disable=$(cat {t}/sys/devices/system/cpu/cpu[0-3]/cpuidle/state1/disable | tr -d '\\n')"
                f" guard=$(cat {t}/var/lib/cheip/spc-sleeping 2>/dev/null)\" >> {t}/calls")

    def disables(self):
        return "".join(self.p.read(f"sys/devices/system/cpu/cpu{c}/cpuidle/state1/disable").strip() for c in range(4))

    def idle_probes(self):
        return [m for m in self.p.modprobes() if "cheip_idle" in m]

    def notes(self, text):
        return [l for l in self.p.read("var/log/cheip-sleep.txt").splitlines() if text in l]

    def test_spc_on_only_while_frozen(self):
        self.spc_states()
        self.p.naps("300 " + self.seen_asleep(), "300 " + self.seen_asleep())
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.idle_probes(), ["modprobe cheip_idle lookup=0xc0210cf8"])
        asleep = [l for l in self.p.read("calls").splitlines() if l.startswith("asleep")]
        self.assertEqual(len(asleep), 2, asleep)
        for line in asleep:
            self.assertIn("disable=0000 ", line)
        self.assertEqual(self.disables(), "1111")

    def test_spc_guard_written_before_the_sync_and_removed(self):
        self.spc_states()
        self.p.naps("600 " + self.seen_asleep())
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertIn("sync guard=" + self.BOOT, self.p.read("calls").splitlines())
        self.assertFalse(os.path.exists(os.path.join(self.p.t, "var/lib/cheip/spc-sleeping")))

    def test_spc_off_after_a_boot_that_ended_asleep(self):
        # stuck asleep with SPC and restarted with the keys (or out of battery)
        self.spc_states()
        self.p.write("var/lib/cheip/spc-sleeping", "0a0a0a0a-old-boot\n")
        self.p.naps("300 " + self.seen_asleep())
        self.p.run()
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        # asked: 600, then the 300 left; the second run 600
        self.assertEqual(self.p.sleeps(), [600, 300, 600])
        self.assertEqual(self.idle_probes(), [])
        self.assertIn("disable=1111 ", [l for l in self.p.read("calls").splitlines() if l.startswith("asleep")][0])
        self.assertTrue(os.path.exists(os.path.join(self.p.t, "var/lib/cheip/spc-off")))
        self.assertFalse(os.path.exists(os.path.join(self.p.t, "var/lib/cheip/spc-sleeping")))
        notes = self.notes("SPC off")
        self.assertEqual(len(notes), 1, notes)
        self.assertIn("the boot before ended asleep with it (stuck, or the battery ran out)", notes[0])
        self.assertIn("var/lib/cheip/spc-off to use it again", notes[0])

    def test_spc_off_file_keeps_it_off(self):
        self.spc_states()
        self.p.write("var/lib/cheip/spc-off", "2026-12-19 off\n")
        self.p.run()
        self.p.run()
        self.assertEqual(self.p.sleeps(), [600, 600])
        self.assertEqual(self.idle_probes(), [])
        self.assertEqual(len(self.notes("SPC off (")), 1)
        self.assertEqual(self.disables(), "1111")

    def test_same_boot_guard_is_not_a_crash(self):
        # left by a run of this boot that was killed: not a stuck sleep
        self.spc_states()
        self.p.write("var/lib/cheip/spc-sleeping", self.BOOT + "\n")
        self.p.naps("600 " + self.seen_asleep())
        self.p.run()
        self.assertEqual(self.idle_probes(), ["modprobe cheip_idle lookup=0xc0210cf8"])
        self.assertIn("disable=0000 ", self.p.read("calls"))
        self.assertFalse(os.path.exists(os.path.join(self.p.t, "var/lib/cheip/spc-off")))

    def test_no_spc_when_the_module_will_not_load(self):
        self.spc_states()
        open(os.path.join(self.p.t, "modprobe-fails-cheip_idle"), "w").close()
        self.p.run()
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.sleeps(), [600, 600])
        notes = self.notes("cores without SPC:")
        self.assertEqual(len(notes), 1, notes)
        self.assertIn("Invalid argument", notes[0])
        self.assertNotIn("sync guard=" + self.BOOT, self.p.read("calls"))

    def test_no_spc_state_after_loading(self):
        self.spc_states()
        for cpu in range(4):
            shutil.rmtree(os.path.join(self.p.t, f"sys/devices/system/cpu/cpu{cpu}/cpuidle/state1"))
        self.p.run()
        self.assertEqual(self.p.sleeps(), [600])
        self.assertEqual(len(self.notes("cores without SPC:")), 1)
        self.assertNotIn("sync guard=" + self.BOOT, self.p.read("calls"))

    def test_spc_back_off_when_ended_by_a_signal(self):
        self.spc_states()
        # TERM to cheip-sleep (the parent of the freeze) while asleep
        self.p.naps("300 " + self.seen_asleep() + "; kill -TERM $(awk '{print $4}' /proc/$PPID/stat)", "300")
        self.p.run()
        self.assertEqual(self.p.code, 3, self.p.out)
        self.assertEqual(self.p.sleeps(), [600])
        self.assertIn("disable=0000 ", self.p.read("calls"))
        self.assertEqual(self.disables(), "1111")
        self.assertFalse(os.path.exists(os.path.join(self.p.t, "var/lib/cheip/spc-sleeping")))
        self.assertIn("login1 term", self.p.read("calls"))

    def test_no_spc_without_the_saw_node(self):
        self.spc_states()
        shutil.rmtree(os.path.join(self.p.t, self.SAW_DT))
        self.p.run()
        self.assertEqual(self.idle_probes(), [])
        self.assertEqual(self.disables(), "1111")

if __name__ == "__main__":
    unittest.main()
