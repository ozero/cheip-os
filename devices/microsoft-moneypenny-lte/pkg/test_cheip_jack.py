"""python3 devices/microsoft-moneypenny-lte/pkg/test_cheip_jack.py"""
import errno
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
    with open(UCM) as f:
        text = f.read()
    start = text.index(f'SectionDevice."{device}"')
    body = text[text.index(kind, start):]
    body = body[:body.index("]")]
    return re.findall(r"cset \"name='([^']+)' ([^\"]+)\"", body)


class Sequences(unittest.TestCase):
    def test_same_as_ucm_without_digital_volumes(self):
        speaker_ucm = [(k, v) for k, v in ucm_seq("Speaker", "EnableSequence")
                       if not k.endswith("Digital Volume")]
        self.assertEqual(m.SPEAKER_ON, speaker_ucm)
        self.assertEqual(m.SPEAKER_OFF, ucm_seq("Speaker", "DisableSequence"))
        self.assertEqual(m.HEADPHONES_ON, ucm_seq("Headphones", "EnableSequence"))
        self.assertEqual(m.HEADPHONES_OFF, ucm_seq("Headphones", "DisableSequence"))

    def test_never_touches_digital_volume(self):
        for seq in (m.SPEAKER_ON, m.SPEAKER_OFF, m.HEADPHONES_ON, m.HEADPHONES_OFF):
            for name, _ in seq:
                self.assertFalse(name.endswith("Digital Volume"),
                                 f"cheip-jack must not overwrite {name}")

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

    def test_waits_for_card_and_any_active_output(self):
        off = {"speaker": "off", "headphones": "off", "earpiece": "off"}
        self.assertFalse(m.card_ready("", {}))
        self.assertFalse(m.card_ready(CARDS, off))
        self.assertTrue(m.card_ready(CARDS, {**off, "speaker": "on"}))
        self.assertTrue(m.card_ready(CARDS, {**off, "headphones": "on"}))
        self.assertTrue(m.card_ready(CARDS, {**off, "earpiece": "on"}))


class Loop(unittest.TestCase):
    def run_main(self, states, initial_state=None, apply_results=None,
                 drain_ok=True, read_error_after=False):
        """main() with the jack reading `states` one after the other; returns
        the mixer writes it made."""
        written = []
        closed = []
        saved = (m.wait_for_card, m.find_jack, m.read_jack, m.apply,
                 m.select.select, m.drain, m.os.close)
        left = list(states)
        results = list(apply_results) if apply_results is not None else None
        init = initial_state or {"speaker": "on", "headphones": "off", "earpiece": "off"}

        def fake_read(_fd):
            if not left:
                raise OSError(errno.ENODEV, "No such device")
            return left.pop(0)

        def fake_apply(_card, steps):
            written.append(steps)
            return results.pop(0) if results is not None else True

        def wake(*_):
            if not left and not read_error_after and drain_ok:
                raise KeyboardInterrupt

        m.wait_for_card = lambda: (0, init)
        m.find_jack = lambda: 99
        m.read_jack = fake_read
        m.apply = fake_apply
        m.select.select = lambda *a: wake()
        m.drain = lambda fd: drain_ok
        m.os.close = lambda fd: closed.append(fd)
        try:
            if read_error_after or not drain_ok:
                m.main()
            else:
                with self.assertRaises(KeyboardInterrupt):
                    m.main()
        finally:
            (m.wait_for_card, m.find_jack, m.read_jack, m.apply,
             m.select.select, m.drain, m.os.close) = saved
        self.assertEqual(closed, [99])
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

    def test_restart_while_headphones_already_active(self):
        hp = {"speaker": "off", "headphones": "on", "earpiece": "off"}
        # Still plugged: no redundant switch on start; restores speaker on stop
        self.assertEqual(self.run_main([True], initial_state=hp),
                         [m.switch_steps(False)])

    def test_restart_after_unplug_while_stopped_restores_speaker(self):
        hp = {"speaker": "off", "headphones": "on", "earpiece": "off"}
        # Mixer was left on headphones, jack is now unplugged -> switch back
        self.assertEqual(self.run_main([False], initial_state=hp),
                         [m.switch_steps(False)])

    def test_apply_failure_does_not_advance_state(self):
        # First switch fails; second event retries it and succeeds
        self.assertEqual(
            self.run_main([False, True, True], apply_results=[False, True, True]),
            [m.switch_steps(True), m.switch_steps(True), m.switch_steps(False)],
        )

    def test_input_device_disappears_on_read_exits_cleanly(self):
        # Plugged in, then device disappears (ENODEV): exits cleanly, no mixer write
        self.assertEqual(
            self.run_main([True], read_error_after=True),
            [m.switch_steps(True)],
        )

    def test_input_device_eof_on_drain_exits_cleanly(self):
        self.assertEqual(
            self.run_main([True], drain_ok=False),
            [m.switch_steps(True)],
        )


class NoJack(unittest.TestCase):
    def test_exits_quietly_without_input_device(self):
        # no plug detection in this kernel: log, exit 0, no restart loop
        saved = m.wait_for_card, m.find_jack
        m.wait_for_card = lambda: (0, {"speaker": "on", "headphones": "off", "earpiece": "off"})
        m.find_jack = lambda: None
        try:
            with self.assertRaises(SystemExit) as e:
                m.main()
            self.assertEqual(e.exception.code, 0)
        finally:
            m.wait_for_card, m.find_jack = saved


if __name__ == "__main__":
    unittest.main()
