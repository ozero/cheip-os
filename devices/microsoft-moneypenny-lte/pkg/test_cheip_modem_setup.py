"""python3 devices/microsoft-moneypenny-lte/pkg/test_cheip_modem_setup.py"""
import contextlib
import io
import os
import subprocess
import sys
import tempfile
import unittest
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


if __name__ == "__main__":
    unittest.main()
