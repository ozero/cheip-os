"""python3 devices/microsoft-moneypenny-lte/pkg/test_cheip_modem_setup.py"""
import contextlib
import io
import os
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader

sys.dont_write_bytecode = True
loader = SourceFileLoader("modem_setup", os.path.join(os.path.dirname(os.path.abspath(__file__)), "cheip-modem-setup"))
m = module_from_spec(spec_from_loader(loader.name, loader))
loader.exec_module(m)

WIFI = "[connection]\nid=Home\ntype=wifi\n\n[wifi]\nssid=Home\n"


def mobile(gsm, name="Mobile data", connection_extra=""):
    return f"[connection]\nid={name}\ntype=gsm\n{connection_extra}\n[gsm]\n{gsm}\n"


class SavedApn(unittest.TestCase):
    def saved(self, *files):
        with tempfile.TemporaryDirectory() as d:
            for i, text in enumerate(files):
                with open(os.path.join(d, f"{i}.nmconnection"), "w") as f:
                    f.write(text)
            return m.saved_gsm(d)

    def test_reads_the_mobile_connection(self):
        self.assertEqual(self.saved(WIFI, mobile("apn=example.jp"))["apn"], "example.jp")

    def test_prefers_the_one_the_shell_made(self):
        got = self.saved(mobile("apn=other", "Work"), mobile("apn=mine"))
        self.assertEqual(got["apn"], "mine")

    def test_duplicate_names_use_the_last_activated_connection(self):
        stale = mobile("apn=mopera.ne.jp")
        active = mobile("apn=rakuten.jp", connection_extra="timestamp=1797088543")
        self.assertEqual(self.saved(stale, active)["apn"], "rakuten.jp")
        self.assertEqual(self.saved(active, stale)["apn"], "rakuten.jp")
        newer = mobile("apn=newer.jp", connection_extra="timestamp=1797088999")
        self.assertEqual(self.saved(active, newer)["apn"], "newer.jp")

    def test_nothing_saved(self):
        self.assertIsNone(self.saved(WIFI))
        self.assertIsNone(m.saved_gsm("/nonexistent"))

    def test_skips_a_broken_file(self):
        self.assertEqual(self.saved("no section\n", mobile("apn=ok"))["apn"], "ok")


class Profile(unittest.TestCase):
    def test_no_user_means_no_auth_and_no_empty_user(self):
        # the modem refuses an empty user name (QMI error 81)
        self.assertEqual(m.profile_arg({"apn": "example.jp"}), "3gpp,1,apn=example.jp,pdp-type=IPV4V6,auth=NONE")

    def test_user_and_password(self):
        self.assertEqual(
            m.profile_arg({"apn": "a.jp", "username": "me@isp", "password": "pw"}),
            "3gpp,1,apn=a.jp,pdp-type=IPV4V6,auth=BOTH,username=me@isp,password=pw",
        )

    def test_user_without_a_password(self):
        self.assertEqual(m.profile_arg({"apn": "a.jp", "username": "me"}),
                         "3gpp,1,apn=a.jp,pdp-type=IPV4V6,auth=BOTH,username=me")

    def test_leaves_the_modem_alone_without_a_usable_apn(self):
        for gsm in (None, {}, {"apn": ""}, {"apn": "a,disabled=yes"}, {"apn": "a b"},
                    {"apn": "a.jp", "username": "x,y", "password": "p"}):
            self.assertIsNone(m.profile_arg(gsm), gsm)


class Log(unittest.TestCase):
    def test_a_timeout_does_not_print_the_password(self):
        def slow():
            raise subprocess.TimeoutExpired(["qmicli", "password=secret"], 20)
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            self.assertFalse(m.step("APN", slow))
        self.assertIn("TimeoutExpired", err.getvalue())
        self.assertNotIn("secret", err.getvalue())


class LteOnly(unittest.TestCase):
    def test_japanese_home_networks(self):
        self.assertTrue(m.wants_lte_only(440))
        self.assertTrue(m.wants_lte_only(441))
        self.assertFalse(m.wants_lte_only(222))
        self.assertFalse(m.wants_lte_only(None))

    def test_mode_preference_tlv(self):
        self.assertEqual(m.lte_only_payload(), bytes([0x11, 0x02, 0x00, 0x10, 0x00]))

    def test_reads_the_home_mcc(self):
        self.assertEqual(m.parse_home_mcc({0x01: struct.pack("<HHB", 440, 11, 0)}), 440)
        self.assertIsNone(m.parse_home_mcc({}))
        self.assertIsNone(m.parse_home_mcc({0x01: struct.pack("<H", 440)}))


class HomeNetwork(unittest.TestCase):
    def test_waits_for_the_sim(self):
        # at boot the modem answers "unknown" for a while after the SIM is
        # activated: one boot on the 636 (19 Dec 2026) still did after 5 tries
        answers = [None] * 9 + [{0x01: struct.pack("<HHB", 440, 11, 0)}]
        err = io.StringIO()
        with mock.patch.object(m, "nas_call", side_effect=answers), \
                mock.patch.object(m.time, "sleep") as sleep, contextlib.redirect_stderr(err):
            self.assertEqual(m.home_mcc("/dev/x"), 440)
        self.assertEqual(sleep.call_count, 9)
        self.assertIn("home network read on try 10", err.getvalue())


class Main(unittest.TestCase):
    def run_main(self, mcc, lte_ok=True, lte_run=True):
        with tempfile.NamedTemporaryFile() as dev, \
                mock.patch.object(sys, "argv", ["cheip-modem-setup", "-d", dev.name] + (["--lte-only"] if lte_run else [])), \
                mock.patch.object(m, "saved_gsm", return_value={"apn": "example.jp"}), \
                mock.patch.object(m, "set_profile", return_value=True) as profile, \
                mock.patch.object(m, "set_data_centric", return_value=True), \
                mock.patch.object(m, "home_mcc", return_value=mcc) as home, \
                mock.patch.object(m, "set_lte_only", return_value=lte_ok) as lte, \
                mock.patch.object(m, "spawn_lte_only") as spawn:
            out = io.StringIO()
            with contextlib.redirect_stdout(out):
                rc = m.main()
            self.device = dev.name
        self.profile, self.home, self.spawn = profile, home, spawn
        return rc, out.getvalue().splitlines(), lte

    def test_main_hands_lte_only_to_a_background_run(self):
        # 4G only needs no radio off, and the home network may take a while
        # at boot: APN and usage are written, then a run of its own waits
        rc, lines, lte = self.run_main(440, lte_run=False)
        self.spawn.assert_called_once_with(self.device)
        self.home.assert_not_called()
        lte.assert_not_called()
        self.assertIn("modem setup: data centric: ok", lines)
        self.assertEqual(rc, 0)

    def test_lte_only_run_waits_two_minutes(self):
        self.run_main(440)
        self.home.assert_called_once_with(self.device, tries=60)
        self.profile.assert_not_called()

    def test_main_sets_lte_only_in_japan(self):
        rc, lines, lte = self.run_main(440)
        lte.assert_called_once()
        self.assertIn("modem setup: 4G only: ok", lines)
        self.assertEqual(rc, 0)
        rc, lines, _ = self.run_main(441, lte_ok=False)
        self.assertIn("modem setup: 4G only: refused", lines)
        self.assertEqual(rc, 1)

    def test_main_leaves_modes_alone_abroad(self):
        rc, lines, lte = self.run_main(222)
        lte.assert_not_called()
        self.assertIn("modem setup: home network not in Japan, modes stay", lines)
        self.assertFalse(any("222" in l for l in lines))
        self.assertEqual(rc, 0)

    def test_main_home_network_unknown(self):
        rc, lines, lte = self.run_main(None)
        lte.assert_not_called()
        self.assertIn("modem setup: home network unknown, modes stay", lines)
        self.assertEqual(rc, 0)


if __name__ == "__main__":
    unittest.main()
