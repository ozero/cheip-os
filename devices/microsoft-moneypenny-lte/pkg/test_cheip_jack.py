"""python3 devices/microsoft-moneypenny-lte/pkg/test_cheip_jack.py"""
import os
import re
import sys
import unittest
from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader

sys.dont_write_bytecode = True
HERE = os.path.dirname(os.path.abspath(__file__))
loader = SourceFileLoader("cheip_jack", os.path.join(HERE, "cheip-jack"))
m = module_from_spec(spec_from_loader(loader.name, loader))
loader.exec_module(m)

UCM = os.path.join(HERE, "..", "..", "..", "system", "ucm", "Lumia735", "HiFi.conf")
CARDS = " 0 [L735           ]: apq8096 - Lumia 735\n                      Lumia 735\n"


def ucm_seq(device, kind):
    """The cset lines of SectionDevice."<device>" <kind> in HiFi.conf"""
    text = open(UCM).read()
    start = text.index(f'SectionDevice."{device}"')
    body = text[text.index(kind, start):]
    body = body[:body.index("]")]
    return re.findall(r"cset \"name='([^']+)' ([^\"]+)\"", body)


class Sequences(unittest.TestCase):
    def test_same_as_ucm(self):
        self.assertEqual(m.SPEAKER_ON, ucm_seq("Speaker", "EnableSequence"))
        self.assertEqual(m.SPEAKER_OFF, ucm_seq("Speaker", "DisableSequence"))
        self.assertEqual(m.HEADPHONES_ON, ucm_seq("Headphones", "EnableSequence"))
        self.assertEqual(m.HEADPHONES_OFF, ucm_seq("Headphones", "DisableSequence"))

    def test_old_output_off_first(self):
        self.assertEqual(m.switch_steps(True), m.SPEAKER_OFF + m.HEADPHONES_ON)
        self.assertEqual(m.switch_steps(False), m.HEADPHONES_OFF + m.SPEAKER_ON)

    def test_amixer_batch(self):
        self.assertEqual(m.amixer_script([("SPK DAC Switch", "0"), ("RX1 MIX1 INP1", "RX1")]),
                         "cset name='SPK DAC Switch' 0\ncset name='RX1 MIX1 INP1' RX1\n")


class Ready(unittest.TestCase):
    def test_card_number(self):
        self.assertEqual(m.card_number(CARDS), 0)
        self.assertIsNone(m.card_number(""))

    def test_waits_for_card_and_speaker(self):
        self.assertFalse(m.card_ready("", None))
        self.assertFalse(m.card_ready(CARDS, "off"))
        self.assertTrue(m.card_ready(CARDS, "on"))


class Loop(unittest.TestCase):
    def run_main(self, states):
        """main() with the jack reading `states` one after the other; the
        mixer writes it made"""
        written = []
        saved = m.wait_for_card, m.find_jack, m.read_jack, m.apply, m.select.select, m.drain
        left = list(states)

        def wake(*_):
            if not left:
                raise KeyboardInterrupt
        m.wait_for_card = lambda: 0
        m.find_jack = lambda: 99
        m.read_jack = lambda fd: left.pop(0)
        m.apply = lambda card, steps: written.append(steps)
        m.select.select = lambda *a: wake()
        m.drain = lambda fd: None
        try:
            with self.assertRaises(KeyboardInterrupt):
                m.main()
        finally:
            (m.wait_for_card, m.find_jack, m.read_jack, m.apply, m.select.select, m.drain) = saved
        return written

    def test_unplugged_at_start_touches_nothing(self):
        # the boot setup already turned the speaker on; RX1 belongs to calls
        self.assertEqual(self.run_main([False]), [])

    def test_plug_in_and_out(self):
        self.assertEqual(self.run_main([False, True, False]),
                         [m.switch_steps(True), m.switch_steps(False)])

    def test_plugged_at_start_and_stopped(self):
        # on the way out the speaker comes back
        self.assertEqual(self.run_main([True]),
                         [m.switch_steps(True), m.switch_steps(False)])


class NoJack(unittest.TestCase):
    def test_exits_quietly_without_input_device(self):
        # no plug detection in this kernel: log, exit 0, no restart loop
        saved = m.wait_for_card, m.find_jack
        m.wait_for_card = lambda: 0
        m.find_jack = lambda: None
        try:
            with self.assertRaises(SystemExit) as e:
                m.main()
            self.assertEqual(e.exception.code, 0)
        finally:
            m.wait_for_card, m.find_jack = saved


if __name__ == "__main__":
    unittest.main()
