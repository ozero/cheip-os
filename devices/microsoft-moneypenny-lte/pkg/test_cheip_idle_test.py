"""python3 devices/microsoft-moneypenny-lte/pkg/test_cheip_idle_test.py

Runs cheip-idle-test with its /sys, /proc, /dev, /run and /var moved to a
temporary folder, a fake modprobe (makes the cores' cpuidle states, as
cheip_idle does), rmmod, dmesg and taskset (each task a core runs counts as
one more SPC entry, unless the core never idles or is stuck), no wait
between rounds, and no endless wait for the watchdog after a failure.
"""
import os
import shutil
import signal
import subprocess
import tempfile
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "cheip-idle-test")
WAIT = "while :; do sleep 60; done # wait for the watchdog"
STALL = "rcu: INFO: rcu_sched detected stalls on CPUs/tasks:"


class Phone:
    def __init__(self):
        self.t = tempfile.mkdtemp()
        t = self.t
        for d in ("sys/devices/system/cpu", "sys/module", "sys/fs/pstore", "proc", "dev", "run",
                  "var/log", "bin"):
            os.makedirs(os.path.join(t, d))
        self.write("proc/kallsyms", "c0100000 T _stext\nc0ffee00 T kallsyms_lookup_name\n")
        self.tool("modprobe", f'''echo "modprobe $*" >> {t}/calls
[ -e {t}/modprobe-fails ] && {{ echo "modprobe: ERROR: could not insert 'cheip_idle': Invalid argument" >&2; exit 1; }}
for a in "$@"; do case "$a" in cpus=*) mask=$((${{a#cpus=}})) ;; esac; done
mkdir -p {t}/sys/module/cheip_idle
for c in 0 1 2 3; do
	[ $((mask & (1 << c))) -ne 0 ] || continue
	d={t}/sys/devices/system/cpu/cpu$c/cpuidle/state1
	mkdir -p $d
	echo SPC > $d/name; echo 0 > $d/usage; echo 0 > $d/time; echo 1 > $d/disable
done
''')
        # as the kernel does, unloading takes the cores' cpuidle states away;
        # what disable held at that moment stays in disable-N
        self.tool("rmmod", f'''echo "rmmod $*" >> {t}/calls
for c in 0 1 2 3; do
	d={t}/sys/devices/system/cpu/cpu$c/cpuidle/state1
	[ -e $d ] && cp $d/disable {t}/disable-$c
done
rm -rf {t}/sys/module/$1 {t}/sys/devices/system/cpu/cpu*/cpuidle/state1
''')
        self.tool("dmesg", f'''n=$(($(cat {t}/dmesg-calls 2>/dev/null || echo 0) + 1)); echo $n > {t}/dmesg-calls
echo "[    1.000000] Booting Linux"
[ -e {t}/stall ] && [ $n -ge 3 ] && echo "[  100.000000] {STALL}"
exit 0
''')
        self.tool("taskset", f'''c=$2
n=$(($(cat {t}/runs-$c 2>/dev/null || echo 0) + 1)); echo $n > {t}/runs-$c
[ -e {t}/stuck-$c ] && [ $n -ge 3 ] && exit 1
d={t}/sys/devices/system/cpu/cpu$c/cpuidle/state1
if [ ! -e {t}/noidle-$c ] && [ "$(cat $d/disable)" = 0 ]; then
	echo $(($(cat $d/usage) + 1)) > $d/usage
	echo $(($(cat $d/time) + 5000000)) > $d/time
fi
shift 2; exec "$@"
''')
        with open(SCRIPT) as f:
            text = f.read()
        assert text.count(WAIT) == 1
        text = text.replace(WAIT, "exit 1")
        assert text.count("TICK=5\n") == 1
        text = text.replace("TICK=5\n", "TICK=0\n")
        for p in ("/sys/", "/proc/", "/dev/", "/run/", "/var/"):
            text = text.replace(p, t + p)
        self.write("cheip-idle-test", text)

    def write(self, path, text):
        with open(os.path.join(self.t, path), "w") as f:
            f.write(text)

    def read(self, path):
        try:
            with open(os.path.join(self.t, path)) as f:
                return f.read()
        except FileNotFoundError:
            return None

    def tool(self, name, body):
        self.write("bin/" + name, "#!/bin/sh\n" + body)
        os.chmod(os.path.join(self.t, "bin", name), 0o755)

    def env(self):
        return dict(os.environ, PATH=os.path.join(self.t, "bin") + ":" + os.environ["PATH"])

    def run(self, *args):
        r = subprocess.run(["sh", os.path.join(self.t, "cheip-idle-test"), *args],
                           env=self.env(), capture_output=True, text=True, timeout=120)
        self.code, self.out = r.returncode, r.stdout + r.stderr
        return self

    def calls(self):
        return (self.read("calls") or "").splitlines()

    def disable(self, cpu):
        """disable of the core's SPC: at unloading if unloaded, else now"""
        now = self.read(f"disable-{cpu}") or self.read(f"sys/devices/system/cpu/cpu{cpu}/cpuidle/state1/disable")
        return (now or "").strip()

    def log(self):
        return self.read("var/log/cheip-idle-test.txt") or ""


class IdleTest(unittest.TestCase):
    def setUp(self):
        self.p = Phone()
        self.addCleanup(shutil.rmtree, self.p.t)

    def test_pass_unloads_and_closes_the_watchdog(self):
        self.p.run("1", "3")
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertEqual(self.p.calls(), ["modprobe cheip_idle lookup=0xc0ffee00 cpus=0x8", "rmmod cheip_idle"])
        self.assertEqual(self.p.disable(3), "1")
        wd = self.p.read("dev/watchdog")
        self.assertTrue(wd.startswith("1") and wd.endswith("V"), wd)
        self.assertIn("PASS", self.p.log())
        self.assertIn("cpu3", self.p.log())

    def test_pass_counts_spc_before_unloading(self):
        self.p.run("1", "3")
        # 12 rounds in a minute; the fake core enters SPC once a round, only
        # while disable is 0; the counts are gone once the module is unloaded
        self.assertIn("cpu3 12 times 60.0 s", self.p.log())

    def test_stuck_core_stops_the_pings(self):
        open(os.path.join(self.p.t, "stuck-3"), "w").close()
        self.p.run("1", "1", "2", "3")
        self.assertEqual(self.p.code, 1, self.p.out)
        self.assertIn("FAIL cpu 3", self.p.log())
        wd = self.p.read("dev/watchdog")
        self.assertNotIn("V", wd)
        self.assertEqual(len(wd), 2, wd)  # two rounds answered, then silence
        self.assertNotIn("rmmod cheip_idle", self.p.calls())

    def test_rcu_stall_fails(self):
        open(os.path.join(self.p.t, "stall"), "w").close()
        self.p.run("1", "3")
        self.assertEqual(self.p.code, 1, self.p.out)
        self.assertIn("FAIL", self.p.log())
        self.assertIn("stall", self.p.log())
        self.assertNotIn("V", self.p.read("dev/watchdog"))

    def test_zero_address_refused(self):
        self.p.write("proc/kallsyms", "00000000 T _stext\n00000000 T kallsyms_lookup_name\n")
        self.p.run("1", "3")
        self.assertEqual(self.p.code, 2, self.p.out)
        self.assertEqual(self.p.calls(), [])
        self.assertIsNone(self.p.read("dev/watchdog"))

    def test_module_refused_leaves_the_watchdog_alone(self):
        open(os.path.join(self.p.t, "modprobe-fails"), "w").close()
        self.p.run("1", "3")
        self.assertEqual(self.p.code, 2, self.p.out)
        self.assertIsNone(self.p.read("dev/watchdog"))
        self.assertIn("Invalid argument", self.p.log())

    def test_module_already_loaded_refused(self):
        os.makedirs(os.path.join(self.p.t, "sys/module/cheip_idle"))
        self.p.run("1", "3")
        self.assertEqual(self.p.code, 2, self.p.out)
        self.assertEqual(self.p.calls(), [])
        self.assertIsNone(self.p.read("dev/watchdog"))

    def test_killed_cleans_up(self):
        proc = subprocess.Popen(["sh", os.path.join(self.p.t, "cheip-idle-test"), "1000", "3"],
                                env=self.p.env(), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        deadline = time.time() + 30
        while not (self.p.read("dev/watchdog") or "") and time.time() < deadline:
            time.sleep(0.05)
        proc.send_signal(signal.SIGTERM)
        proc.wait(timeout=30)
        self.assertEqual(self.p.disable(3), "1")
        self.assertIn("rmmod cheip_idle", self.p.calls())
        self.assertTrue(self.p.read("dev/watchdog").endswith("V"))

    def test_ctrl_c_to_the_whole_group_cleans_up(self):
        # Ctrl-C or a dropped ssh signals the whole group: the check that is
        # running dies too, and must not be taken for a stuck core
        for sig in (signal.SIGINT, signal.SIGHUP):
            with self.subTest(sig=sig.name):
                p = Phone()
                self.addCleanup(shutil.rmtree, p.t)
                proc = subprocess.Popen(["sh", os.path.join(p.t, "cheip-idle-test"), "1000", "3"],
                                        env=p.env(), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                        start_new_session=True)
                deadline = time.time() + 30
                while len(p.read("dev/watchdog") or "") < 3 and time.time() < deadline:
                    time.sleep(0.05)
                os.killpg(proc.pid, sig)
                proc.wait(timeout=30)
                self.assertNotIn("FAIL", p.log())
                self.assertIn("stopped by a signal", p.log())
                self.assertEqual(p.disable(3), "1")
                self.assertIn("rmmod cheip_idle", p.calls())
                self.assertTrue(p.read("dev/watchdog").endswith("V"))

    def test_core_never_in_spc_is_reported(self):
        open(os.path.join(self.p.t, "noidle-3"), "w").close()
        self.p.run("1", "3")
        self.assertEqual(self.p.code, 3, self.p.out)
        self.assertIn("NOSPC cpu 3", self.p.log())
        self.assertIn("rmmod cheip_idle", self.p.calls())
        self.assertTrue(self.p.read("dev/watchdog").endswith("V"))

    def test_bad_core_refused(self):
        self.p.run("1", "4")
        self.assertEqual(self.p.code, 2, self.p.out)
        self.assertEqual(self.p.calls(), [])

    def test_no_arguments_shows_the_log_and_pstore(self):
        self.p.write("var/log/cheip-idle-test.txt", "2026-12-17 20:00:00 PASS cpu3\n")
        self.p.write("sys/fs/pstore/console-ramoops-0", "last words\n")
        self.p.run()
        self.assertEqual(self.p.code, 0, self.p.out)
        self.assertIn("PASS cpu3", self.p.out)
        self.assertIn("console-ramoops-0", self.p.out)


if __name__ == "__main__":
    unittest.main()
