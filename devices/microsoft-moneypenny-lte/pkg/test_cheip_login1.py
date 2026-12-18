"""python3 devices/microsoft-moneypenny-lte/pkg/test_cheip_login1.py

cheip-login1 on a private D-Bus (DBUS_SYSTEM_BUS_ADDRESS), with a fake
ModemManager that does what ModemManager's mm-sleep-monitor-systemd.c does:
takes a delay inhibitor when org.freedesktop.login1 gets an owner, lets it
go once it is ready to sleep (PrepareForSleep true), takes a new one on
PrepareForSleep false, and closes it when the owner goes away.
"""
import os
import select
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
import xml.etree.ElementTree as ET
from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPT = os.path.join(HERE, "cheip-login1")

FAKE_MM = r'''
import os, sys, gi
gi.require_version("Gio", "2.0")
from gi.repository import Gio, GLib
log, hold, who = sys.argv[1], float(sys.argv[2]), sys.argv[3]
fds = []

def note(s):
    with open(log, "a") as f:
        f.write(("" if who == "mm" else who + " ") + s + "\n")

# ModemManager owns its name; another listener of login1 (NetworkManager) does not.
# The connection is kept: dropped, it would close and take the name with it
BUS = Gio.bus_get_sync(Gio.BusType.SYSTEM, None)
if who == "mm":
    BUS.call_sync(
        "org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "RequestName",
        GLib.Variant("(su)", ("org.freedesktop.ModemManager1", 4)), None, Gio.DBusCallFlags.NONE, -1, None)

def inhibit(proxy):
    def done(p, res):
        try:
            _, fdl = p.call_with_unix_fd_list_finish(res)
            fds.append(fdl.get(0))
            note("inhibit")
        except GLib.Error:
            note("inhibit failed")
    proxy.call_with_unix_fd_list("Inhibit", GLib.Variant("(ssss)", ("sleep", "ModemManager", "test", "delay")),
                                 Gio.DBusCallFlags.NONE, -1, None, None, done)

def release():
    while fds:
        os.close(fds.pop())
    note("released")
    return False

def on_signal(proxy, sender, name, params):
    if name != "PrepareForSleep":
        return
    if params.unpack()[0]:
        note("sleep")
        if hold >= 0:
            GLib.timeout_add(int(hold * 1000), release)
    else:
        note("wake")
        if not fds:
            inhibit(proxy)

def on_owner(proxy, pspec):
    if proxy.get_name_owner():
        if not fds:
            inhibit(proxy)
    else:
        while fds:
            os.close(fds.pop())

def ready(src, res):
    proxy = Gio.DBusProxy.new_for_bus_finish(res)
    proxy.connect("notify::g-name-owner", on_owner)
    proxy.connect("g-signal", on_signal)
    if proxy.get_name_owner():
        inhibit(proxy)
    note("ready")
    globals()["keep"] = proxy

Gio.DBusProxy.new_for_bus(Gio.BusType.SYSTEM,
                          Gio.DBusProxyFlags.DO_NOT_AUTO_START | Gio.DBusProxyFlags.DO_NOT_LOAD_PROPERTIES,
                          None, "org.freedesktop.login1", "/org/freedesktop/login1",
                          "org.freedesktop.login1.Manager", None, ready)
GLib.MainLoop().run()
'''


def load():
    loader = SourceFileLoader("cheip_login1", SCRIPT)
    m = module_from_spec(spec_from_loader(loader.name, loader))
    loader.exec_module(m)
    return m


def fake_proc(root, *cmdlines):
    for i, argv in enumerate(cmdlines):
        d = os.path.join(root, str(100 + i))
        os.makedirs(d)
        with open(os.path.join(d, "cmdline"), "wb") as f:
            f.write(b"\0".join(a.encode() for a in argv) + b"\0")
    os.makedirs(os.path.join(root, "self"), exist_ok=True)
    return root


class MmMode(unittest.TestCase):
    def setUp(self):
        self.t = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.t)
        self.m = load()

    def test_mm_mode(self):
        quick = fake_proc(os.path.join(self.t, "a"), ["sh"], ["ModemManager", "--test-quick-suspend-resume"])
        full = fake_proc(os.path.join(self.t, "b"), ["/usr/sbin/ModemManager"], ["/usr/libexec/qmi-proxy"])
        none = fake_proc(os.path.join(self.t, "c"), ["/usr/libexec/qmi-proxy"])
        self.assertEqual(self.m.mm_mode(quick), "quick")
        self.assertEqual(self.m.mm_mode(full), "full")
        self.assertIsNone(self.m.mm_mode(none))


class Policy(unittest.TestCase):
    def test_policy_lets_root_own_login1(self):
        root = ET.parse(os.path.join(HERE, "cheip-login1.conf")).getroot()
        allows = [a.attrib for p in root.findall("policy") if p.get("user") == "root" for a in p.findall("allow")]
        self.assertIn({"own": "org.freedesktop.login1"}, allows)
        self.assertIn({"send_destination": "org.freedesktop.login1"}, allows)


class Started(unittest.TestCase):
    """ModemManager listens to cheip-login1 only with the flag; it starts two ways."""

    def test_modemmanager_gets_quick_suspend_both_ways(self):
        def lines(name):
            with open(os.path.join(HERE, name)) as f:
                return [l.strip() for l in f if l.strip() and not l.lstrip().startswith("#")]

        # OpenRC: /etc/init.d/modemmanager passes ${modemmanager_opts}
        self.assertEqual(lines("modemmanager.confd"), ['modemmanager_opts="--test-quick-suspend-resume"'])
        # D-Bus activation, which starts it first on the 636
        service = lines("org.freedesktop.ModemManager1.service")
        self.assertEqual(service[0], "[D-BUS Service]")
        self.assertEqual(sorted(service[1:]), [
            "Exec=/usr/sbin/ModemManager --test-quick-suspend-resume",
            "Name=org.freedesktop.ModemManager1",
            "SystemdService=dbus-org.freedesktop.ModemManager1.service",
            "User=root",
        ])
        with open(os.path.join(HERE, "APKBUILD")) as f:
            apkbuild = f.read()
        source = apkbuild.split('source="', 1)[1].split('"', 1)[0].split()
        self.assertIn("modemmanager.confd", source)
        self.assertIn("org.freedesktop.ModemManager1.service", source)
        self.assertIn('"$srcdir"/modemmanager.confd "$pkgdir"/etc/conf.d/modemmanager', apkbuild)
        self.assertIn('"$srcdir"/org.freedesktop.ModemManager1.service "$pkgdir"'
                      '/usr/local/share/dbus-1/system-services/org.freedesktop.ModemManager1.service', apkbuild)

    def test_abuild_lets_the_package_use_usr_local(self):
        # abuild's postcheck stops a package with files under /usr/local
        # ("Packages must not put anything under /usr/local") unless its
        # options have !fhs; D-Bus reads /usr/local/share before /usr/share
        with open(os.path.join(HERE, "APKBUILD")) as f:
            apkbuild = f.read()
        self.assertIn('"$pkgdir"/usr/local/', apkbuild)
        options = apkbuild.split('\noptions="', 1)[1].split('"', 1)[0].split()
        self.assertIn("!fhs", options)


class OnTheBus(unittest.TestCase):
    def setUp(self):
        self.t = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, self.t)
        self.bus = subprocess.Popen(["dbus-daemon", "--session", "--nofork", "--print-address=1"],
                                    stdout=subprocess.PIPE, text=True)
        self.addCleanup(self.stop, self.bus)
        address = self.bus.stdout.readline().strip()
        self.env = dict(os.environ, DBUS_SYSTEM_BUS_ADDRESS=address, DBUS_SESSION_BUS_ADDRESS=address)
        self.events = os.path.join(self.t, "events")
        self.proc(["ModemManager", "--test-quick-suspend-resume"])

    def stop(self, p):
        if p.poll() is None:
            p.kill()
        p.wait()
        if p.stdout:
            p.stdout.close()

    def proc(self, argv):
        """The fake /proc the helper reads: ModemManager started with argv"""
        d = os.path.join(self.t, "proc")
        shutil.rmtree(d, ignore_errors=True)
        fake_proc(d, argv)
        with open(SCRIPT) as f:
            text = f.read()
        assert text.count('PROC = "/proc"\n') == 1
        with open(os.path.join(self.t, "cheip-login1"), "w") as f:
            f.write(text.replace('PROC = "/proc"\n', f'PROC = "{d}"\n'))

    def mm(self, hold=0.3, who="mm"):
        with open(os.path.join(self.t, "fake_mm.py"), "w") as f:
            f.write(FAKE_MM)
        p = subprocess.Popen([sys.executable, os.path.join(self.t, "fake_mm.py"), self.events, str(hold), who],
                             env=self.env)
        self.addCleanup(self.stop, p)
        ready = "ready" if who == "mm" else who + " ready"
        self.wait_for(lambda: ready in self.seen(), 10)
        return p

    def helper(self, pid=None, *args):
        p = subprocess.Popen([sys.executable, os.path.join(self.t, "cheip-login1"), "--pid", str(pid or os.getpid()), *args],
                             env=self.env, stdout=subprocess.PIPE, text=True)
        self.addCleanup(self.stop, p)
        return p

    def line(self, p, timeout=15):
        r, _, _ = select.select([p.stdout], [], [], timeout)
        return p.stdout.readline().strip() if r else None

    def seen(self):
        try:
            with open(self.events) as f:
                return [l.strip() for l in f if l.strip()]
        except FileNotFoundError:
            return []

    def wait_for(self, cond, timeout):
        end = time.time() + timeout
        while time.time() < end:
            if cond():
                return True
            time.sleep(0.05)
        return False

    def test_tells_modemmanager_and_waits_for_it(self):
        self.mm()
        h = self.helper()
        self.assertEqual(self.line(h), "quiet")
        self.assertEqual(self.seen(), ["ready", "inhibit", "sleep", "released"])

    def test_wakes_modemmanager_on_term(self):
        self.mm()
        h = self.helper()
        self.assertEqual(self.line(h), "quiet")
        h.send_signal(signal.SIGTERM)
        self.assertEqual(h.wait(timeout=3), 0)
        self.assertTrue(self.wait_for(lambda: self.seen()[-2:] == ["wake", "inhibit"], 3), self.seen())

    def test_wakes_when_the_pid_is_gone(self):
        self.mm()
        short = subprocess.Popen(["sleep", "1"])
        h = self.helper(short.pid)
        self.assertEqual(self.line(h), "quiet")
        short.wait()
        self.assertEqual(h.wait(timeout=12), 0)
        self.assertTrue(self.wait_for(lambda: self.seen()[-2:] == ["wake", "inhibit"], 3), self.seen())

    def test_only_modemmanager_hears_of_the_sleep(self):
        # NetworkManager takes logind's inhibitor too and, told of a sleep,
        # turns Wi-Fi and mobile data off (seen on the 636, 19 Dec 2026)
        self.mm(who="nm")
        self.mm()
        h = self.helper()
        self.assertEqual(self.line(h), "quiet")
        h.send_signal(signal.SIGTERM)
        self.assertEqual(h.wait(timeout=3), 0)
        self.assertTrue(self.wait_for(lambda: self.seen()[-2:] == ["wake", "inhibit"], 3), self.seen())
        nm = [e for e in self.seen() if e.startswith("nm ")]
        self.assertIn("nm inhibit", nm)
        self.assertNotIn("nm sleep", nm)
        self.assertNotIn("nm wake", nm)

    def test_modemmanager_not_on_the_bus(self):
        self.mm(who="nm")
        h = self.helper()
        self.assertEqual(self.line(h), "left alone: ModemManager not on the bus")
        self.assertEqual(h.wait(timeout=5), 0)
        self.assertNotIn("nm sleep", self.seen())

    def test_modemmanager_that_never_releases(self):
        self.mm(hold=-1)
        h = self.helper(None, "--settle", "1")
        self.assertEqual(self.line(h), "no answer")

    def test_leaves_full_suspend_modemmanager_alone(self):
        self.proc(["/usr/sbin/ModemManager"])
        self.mm()
        h = self.helper()
        self.assertEqual(self.line(h), "left alone: ModemManager without --test-quick-suspend-resume")
        self.assertEqual(h.wait(timeout=5), 0)
        time.sleep(0.5)
        self.assertNotIn("sleep", self.seen())
        self.assertNotIn("inhibit", self.seen())

    def test_logind_already_there(self):
        from gi.repository import Gio, GLib
        conn = Gio.DBusConnection.new_for_address_sync(
            self.env["DBUS_SYSTEM_BUS_ADDRESS"],
            Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT | Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION, None, None)
        conn.call_sync("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "RequestName",
                       GLib.Variant("(su)", ("org.freedesktop.login1", 4)), None, Gio.DBusCallFlags.NONE, -1, None)
        h = self.helper()
        self.assertEqual(self.line(h), "left alone: logind is running")
        self.assertEqual(h.wait(timeout=5), 0)
        conn.close_sync(None)


if __name__ == "__main__":
    unittest.main()
