"""python3 devices/microsoft-moneypenny-lte/pkg/test_cheip_xtra.py"""
import os
import sys
import tempfile
import unittest
from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader

sys.dont_write_bytecode = True
loader = SourceFileLoader("cheip_xtra", os.path.join(os.path.dirname(os.path.abspath(__file__)), "cheip-xtra"))
m = module_from_spec(spec_from_loader(loader.name, loader))
loader.exec_module(m)

NOW = 1797300000  # 2026-12-15 about 01:40 UTC
# the start of a file this modem reads (xtra3gr.bin from xtrapath2, 12/15),
# 23038 bytes like it
HEAD = bytes([0x01, 0x32, 0x08, 0x0A, 0x00, 0x1E, 0x03])
FILE = HEAD + bytes(range(256)) * 89 + b"x" * 247
# the format the modem takes in but never dates (start 1980) or refuses
OLD = bytes([0x01, 0x34, 0x08, 0x0A, 0x00, 0x1E, 0x02]) + FILE[7:]
BIG = HEAD + b"x" * 34328  # 34335 bytes: the modem refuses it at the end


class FakeModem:
    def __init__(self, validity=None, refuse_part=None, refuse_time=False, after=(NOW - 3600, 168)):
        self.valid = validity
        self.after = after
        self.refuse_part = refuse_part
        self.refuse_time = refuse_time
        self.times = []
        self.parts = []

    def validity(self):
        return self.valid

    def inject_time(self, ms):
        if self.refuse_time:
            raise m.ModemError("time refused")
        self.times.append(ms)

    def inject(self, total, chunks):
        for n, c in enumerate(chunks, 1):
            if n == self.refuse_part:
                raise m.ModemError(f"part {n} refused")
            self.parts.append((total, n, len(chunks), c))
        self.valid = self.after


class Web:
    def __init__(self, answers):
        self.answers = list(answers)
        self.asked = []

    def __call__(self, url):
        self.asked.append(url)
        a = self.answers.pop(0)
        if isinstance(a, Exception):
            raise a
        return a


class Decisions(unittest.TestCase):
    def test_hours_left(self):
        self.assertEqual(m.hours_left((NOW - 3600, 168), NOW), 167)
        self.assertEqual(m.hours_left((NOW - 200 * 3600, 168), NOW), -32)

    def test_loads_when_less_than_a_day_is_left(self):
        self.assertFalse(m.need_load((NOW, 168), NOW, force=False))
        self.assertTrue(m.need_load((NOW - 145 * 3600, 168), NOW, force=False))
        self.assertTrue(m.need_load(None, NOW, force=False))
        self.assertTrue(m.need_load((NOW, 168), NOW, force=True))

    def test_parts_of_960_bytes(self):
        # the modem never answers a part of 962 bytes or more (12/15)
        self.assertEqual(len(FILE), 23038)
        p = m.parts(FILE)
        self.assertEqual(len(p), 24)
        self.assertEqual([len(x) for x in p[:23]], [960] * 23)
        self.assertEqual(len(p[-1]), 23038 - 23 * 960)
        self.assertEqual(b"".join(p), FILE)

    def test_only_a_file_the_modem_reads(self):
        self.assertTrue(m.readable(FILE))
        self.assertFalse(m.readable(OLD))
        self.assertFalse(m.readable(BIG))
        self.assertFalse(m.readable(b"short"))

    def test_a_start_in_1980_is_no_data(self):
        # what the modem says after a file it took in but cannot use
        self.assertIsNone(m.dated((315964800, 168)))
        self.assertIsNone(m.dated((NOW, 0)))
        self.assertIsNone(m.dated(None))
        self.assertEqual(m.dated((NOW, 168)), (NOW, 168))

    def test_clock_must_be_set(self):
        self.assertTrue(m.clock_ok(NOW))
        self.assertFalse(m.clock_ok(86400 * 365))


class Run(unittest.TestCase):
    def setUp(self):
        self.d = tempfile.mkdtemp()
        self.cache = os.path.join(self.d, "xtra2.bin")
        self.log = os.path.join(self.d, "log.txt")

    def run_it(self, modem, web, force=False, now=NOW):
        return m.run(modem, web, now=now, force=force, cache=self.cache, log=self.log)

    def test_nothing_to_do_with_days_left(self):
        modem, web = FakeModem((NOW - 3600, 168)), Web([])
        self.assertEqual(self.run_it(modem, web), 0)
        self.assertEqual(web.asked, [])
        self.assertEqual(modem.parts, [])

    def test_downloads_and_loads_time_then_file(self):
        modem, web = FakeModem((NOW - 160 * 3600, 168)), Web([FILE])
        self.assertEqual(self.run_it(modem, web), 0)
        self.assertEqual(web.asked, [m.URLS[0]])
        self.assertEqual(modem.times, [NOW * 1000])
        self.assertEqual(len(modem.parts), 24)
        self.assertEqual(modem.parts[0][:3], (23038, 1, 24))
        self.assertEqual(open(self.cache, "rb").read(), FILE)
        self.assertIn("loaded", open(self.log).read())

    def test_next_server_when_one_fails(self):
        modem, web = FakeModem(None), Web([OSError("no route"), b"short", FILE])
        self.assertEqual(self.run_it(modem, web), 0)
        self.assertEqual(web.asked, m.URLS)

    def test_a_file_the_modem_cannot_read_is_passed_over(self):
        modem, web = FakeModem(None), Web([OLD, BIG, FILE])
        self.assertEqual(self.run_it(modem, web), 0)
        self.assertEqual(web.asked, m.URLS)
        self.assertEqual(modem.parts[0][3], FILE[:960])

    def test_the_modem_not_dating_it_is_a_failure(self):
        modem, web = FakeModem(None, after=(315964800, 168)), Web([FILE])
        self.assertEqual(self.run_it(modem, web), 1)
        self.assertIn("did not take", open(self.log).read())
        self.assertFalse(os.path.exists(self.cache))

    def test_no_server_answers(self):
        modem, web = FakeModem(None), Web([OSError("a"), OSError("b"), OSError("c")])
        self.assertEqual(self.run_it(modem, web), 1)
        self.assertEqual(modem.parts, [])
        self.assertIn("no satellite data", open(self.log).read())

    def test_a_fresh_copy_is_not_downloaded_again(self):
        with open(self.cache, "wb") as f:
            f.write(FILE)
        os.utime(self.cache, (NOW - 3600, NOW - 3600))
        modem, web = FakeModem(None), Web([])
        self.assertEqual(self.run_it(modem, web), 0)
        self.assertEqual(web.asked, [])
        self.assertEqual(len(modem.parts), 24)

    def test_a_copy_the_modem_cannot_read_is_downloaded_again(self):
        with open(self.cache, "wb") as f:
            f.write(OLD)
        os.utime(self.cache, (NOW - 3600, NOW - 3600))
        modem, web = FakeModem(None), Web([FILE])
        self.assertEqual(self.run_it(modem, web), 0)
        self.assertEqual(open(self.cache, "rb").read(), FILE)

    def test_an_old_copy_is_downloaded_again(self):
        with open(self.cache, "wb") as f:
            f.write(b"old" * 1000)
        os.utime(self.cache, (NOW - 30 * 3600, NOW - 30 * 3600))
        modem, web = FakeModem(None), Web([FILE])
        self.assertEqual(self.run_it(modem, web), 0)
        self.assertEqual(open(self.cache, "rb").read(), FILE)

    def test_modem_refuses_a_part(self):
        modem, web = FakeModem(None, refuse_part=3), Web([FILE])
        self.assertEqual(self.run_it(modem, web), 1)
        self.assertIn("part 3 refused", open(self.log).read())

    def test_clock_not_set_nothing_is_loaded(self):
        modem, web = FakeModem(None), Web([FILE])
        self.assertEqual(self.run_it(modem, web, now=86400 * 365), 1)
        self.assertEqual(web.asked, [])
        self.assertEqual(modem.parts, [])

    def test_force_loads_with_days_left(self):
        modem, web = FakeModem((NOW, 168)), Web([FILE])
        self.assertEqual(self.run_it(modem, web, force=True), 0)
        self.assertEqual(len(modem.parts), 24)


if __name__ == "__main__":
    unittest.main()
