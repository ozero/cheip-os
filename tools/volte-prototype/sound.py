#!/usr/bin/env python3
"""Call sound for the IMS test: AMR out of RTP, decoded, to the loudspeaker. Stage 3 of PLAN.md.

  sound.py --selftest        no sound card, no sound: tone -> AMR -> RTP -> decoded, compared
  sound.py --mic-check SEC   open the microphone and print how loud it is; nothing is kept or sent

Uses the opencore-amr and alsa libraries already on the phone. Nothing is kept on disk.
"""
import array, collections, ctypes as C, math, secrets, subprocess, sys, threading, time

NB, WB = "AMR", "AMR-WB"
BITS = {NB: (95, 103, 118, 134, 148, 159, 204, 244, 39), WB: (132, 177, 253, 285, 317, 365, 397, 461, 477, 40)}
RATE = {NB: 8000, WB: 16000}
NONE = bytes([15 << 3])                                   # "no data" frame, the decoder fills in


def unpack(payload, codec, aligned=False):
    """RFC 4867 payload -> [frame as in an .amr file: header byte + speech bits]"""
    n, v = len(payload) * 8, int.from_bytes(payload, "big")
    pos = 0

    def take(k):
        nonlocal pos
        if pos + k > n:
            raise ValueError("short AMR payload")
        pos += k
        return v >> (n - pos) & ((1 << k) - 1)
    take(8 if aligned else 4)                             # mode request
    toc, more = [], 1
    while more:
        more, ft, q = take(1), take(4), take(1)
        if aligned:
            take(2)
        toc.append((ft, q))
    out = []
    for ft, q in toc:
        k = BITS[codec][ft] if ft < len(BITS[codec]) else 0
        size = (k + 7) // 8
        bits = take(k) << (size * 8 - k)
        if aligned:
            take(size * 8 - k)
        out.append(bytes([ft << 3 | q << 2]) + bits.to_bytes(size, "big"))
    return out


def pack(frame, codec, aligned=False):
    """one frame of an .amr file -> RFC 4867 payload, no wish for their mode"""
    head, k = frame[0], BITS[codec][frame[0] >> 3 & 15]
    bits, size = int.from_bytes(frame[1:], "big"), len(frame) - 1
    if aligned:
        return bytes([0xF0, head & 0x7C]) + frame[1:]
    v = (15 << 6 | (head >> 2 & 31)) << k | bits >> (size * 8 - k)                # 4 bits, 0 + type + quality, speech
    n = 10 + k
    return (v << (-n % 8)).to_bytes((n + 7) // 8, "big")


def rtp(b):
    """(payload type, sequence number, payload) or None"""
    if len(b) < 12 or b[0] >> 6 != 2:
        return None
    at = 12 + 4 * (b[0] & 15)
    if b[0] & 16:
        at += 4 + 4 * int.from_bytes(b[at + 2:at + 4], "big")
    end = len(b) - (b[-1] if b[0] & 32 else 0)
    return (b[1] & 127, int.from_bytes(b[2:4], "big"), b[at:end]) if at < end else None


class Decoder:
    def __init__(self, codec):
        self.codec, self.n = codec, RATE[codec] // 50
        if codec == NB:
            l = C.CDLL("libopencore-amrnb.so.0")
            init, self.run, self.stop = l.Decoder_Interface_init, l.Decoder_Interface_Decode, l.Decoder_Interface_exit
        else:
            l = C.CDLL("libopencore-amrwb.so.0")
            init, self.run, self.stop = l.D_IF_init, l.D_IF_decode, l.D_IF_exit
        init.restype = C.c_void_p
        self.run.argtypes, self.run.restype = [C.c_void_p, C.c_char_p, C.c_void_p, C.c_int], None
        self.stop.argtypes, self.stop.restype = [C.c_void_p], None
        self.st, self.buf = init(), (C.c_int16 * self.n)()

    def decode(self, frame):
        self.run(self.st, frame + bytes(64), self.buf, 0)
        return array.array("h", self.buf)

    def close(self):
        self.stop(self.st)


class Encoder:
    TOP = {NB: 7, WB: 2}                                  # 12.2 and 12.65 kbit/s, the usual ones for calls

    def __init__(self, codec, modes=()):
        self.codec, self.n = codec, RATE[codec] // 50
        self.modes = sorted(m for m in modes or range(9) if m <= self.TOP[codec]) or [min(modes)]
        self.mode = self.goal = self.modes[-1]
        self.count, self.out = 0, C.create_string_buffer(80)
        if codec == NB:
            l = C.CDLL("libopencore-amrnb.so.0")
            init, self.fn, self.stop = l.Encoder_Interface_init, l.Encoder_Interface_Encode, l.Encoder_Interface_exit
        else:
            l = C.CDLL("libvo-amrwbenc.so.0")
            init, self.fn, self.stop = l.E_IF_init, l.E_IF_encode, l.E_IF_exit
        init.argtypes, init.restype = [C.c_int] if codec == NB else [], C.c_void_p
        self.fn.argtypes, self.fn.restype = [C.c_void_p, C.c_int, C.c_void_p, C.c_void_p, C.c_int], C.c_int
        self.stop.argtypes, self.stop.restype = [C.c_void_p], None
        self.st = init(0) if codec == NB else init()

    def wish(self, m):
        """the far end asks for at most this mode (15: no wish)"""
        ok = [x for x in self.modes if x <= m]
        self.goal = self.modes[-1] if m == 15 else ok[-1] if ok else self.modes[0]

    def encode(self, pcm):
        if self.count % 2 == 0 and self.mode != self.goal:       # every second frame, one step at a time
            self.mode = self.modes[self.modes.index(self.mode) + (1 if self.goal > self.mode else -1)]
        self.count += 1
        return C.string_at(self.out, self.fn(self.st, self.mode, pcm.buffer_info()[0], self.out, 0))

    def close(self):
        self.stop(self.st)


class Mic:
    """mono S16 from the microphone, read() blocks for 20 ms"""
    def __init__(self, rate, dev="plughw:L735,1"):
        self.a, self.n = Alsa(rate, dev, 80000, capture=True), rate // 50
        self.a.l.snd_pcm_readi.argtypes = [C.c_void_p, C.c_void_p, C.c_ulong]
        self.a.l.snd_pcm_readi.restype = C.c_long
        self.a.l.snd_pcm_start.argtypes = [C.c_void_p]
        self.a.l.snd_pcm_start(self.a.h)                  # set_params leaves a capture waiting for this

    def read(self):
        pcm, done = array.array("h", bytes(2 * self.n)), 0
        while done < self.n:
            k = self.a.l.snd_pcm_readi(self.a.h, pcm.buffer_info()[0] + 2 * done, self.n - done)
            if k < 0:
                self.a.gaps += 1
                if self.a.l.snd_pcm_recover(self.a.h, k, 1) < 0 or self.a.gaps > 50:
                    raise OSError(f"microphone stopped: {self.a.l.snd_strerror(int(k)).decode()}")
                self.a.l.snd_pcm_start(self.a.h)
                continue
            done += k
        return pcm

    def close(self):
        self.a.close()


class Meter:
    """takes rumble below the voice off, applies the gain, notes the loudness of each second (after the gain)"""
    CUT = 180                                             # Hz, second order
    AUTO, LEAST, MOST, QUIET = -17, 6, 40, -70            # dB: loud parts end up here; limits of the gain; below this it rests

    NEAR, DUCK = -47, 10 ** (-18 / 20)                    # while the far end speaks, anything below NEAR dBFS counts as its echo

    def __init__(self, rate, gain_db, far=lambda: False):  # gain_db None: follows the voice; far(): are they speaking?
        self.far, self.duck, self.ducked = far, 1.0, 0
        self.auto = gain_db is None
        if self.auto:
            gain_db = 30
        self.rate, self.gain, self.z = rate, 10 ** (gain_db / 20), None
        w = math.tan(math.pi * self.CUT / rate)
        d = 1 + math.sqrt(2) * w + w * w
        self.f = 1 / d, 2 * (w * w - 1) / d, (1 - math.sqrt(2) * w + w * w) / d
        self.n = self.power = self.clipped = 0
        self.levels = []

    def __call__(self, pcm):
        (b, a1, a2), g, power, out = self.f, self.gain, 0, array.array("h", pcm)
        u, v = self.z or (-b * pcm[0], b * pcm[0])        # settled on the first sample
        flat, raw, step = [0.0] * len(pcm), 0, 0
        for i, x in enumerate(pcm):
            h = b * x
            y = h + u
            u, v = v - 2 * h - a1 * y, h - a2 * y
            flat[i] = y
            raw += y * y
        db = 10 * math.log10(raw / len(pcm) / 32768 ** 2 + 1e-12)
        echo = self.auto and db < self.NEAR and self.far()
        self.ducked += echo
        if self.auto:
            if db > self.QUIET and not echo:                           # down at once, up 10 dB a second
                want = min(self.MOST, max(self.LEAST, self.AUTO - db))
                self.gain = 10 ** (min(want, 20 * math.log10(g) + 0.2) / 20)
                g = min(g, self.gain * 1.4)
                step = (self.gain - g) / len(pcm)
        c, to = self.duck, self.DUCK if echo else 1.0     # down within this block, back up in five
        fade = (max(to, c - 1) if to < c else min(to, c + 0.2)) - c
        self.duck, fade = c + fade, fade / len(pcm)
        for i, y in enumerate(flat):
            g += step
            c += fade
            y = int(y * g * c)
            if not -32768 <= y <= 32767:
                self.clipped += 1
                y = 32767 if y > 0 else -32768
            out[i] = y
            power += y * y
        self.z = u, v
        self.power += power
        self.n += len(pcm)
        if self.n >= self.rate:
            self.levels.append(round(10 * math.log10(self.power / self.n / 32768 ** 2 + 1e-10)))
            self.n = self.power = 0
        return out


class Earpiece:
    """the receiver instead of the loudspeaker, until close(). Both channels go into RX1, 6 dB down so the sum fits"""
    ROUTE = (("SPK DAC Switch", "0"), ("RX1 Digital Volume", "78"), ("RX1 MIX1 INP1", "RX1"), ("RX1 MIX1 INP2", "RX2"),
             ("CLASS_H_DSM MUX", "RX_HPHL"), ("DAC1 Switch", "1"))

    def __init__(self):
        self.was = [(n, self.mixer("cget", n)) for n, _ in self.ROUTE]
        try:
            for n, v in self.ROUTE:
                self.mixer("cset", n, v)
        except Exception:
            self.close()
            raise

    @staticmethod
    def mixer(what, name, *v):
        t = subprocess.run(["amixer", "-c0", what, f"name={name}", *v], capture_output=True, text=True, check=True).stdout
        return t.split(": values=")[1].split()[0]

    def close(self):
        for n, v in reversed(self.was):
            self.mixer("cset", n, v)
        return [(n, self.mixer("cget", n)) for n, _ in self.ROUTE] == self.was


class Talker:
    """microphone -> AMR -> send(packet), in its own thread until close()"""
    def __init__(self, send, pt, codec, aligned=False, modes=(), gain_db=0.0, source=Mic, far=lambda: False):
        self.send, self.pt, self.codec, self.aligned = send, pt, codec, aligned
        self.modes, self.gain, self.source, self.far = modes, gain_db, source, far
        self.over, self.error, self.sent, self.meter, self.enc = False, None, 0, None, None
        self.thread = threading.Thread(target=self.run, daemon=True)
        self.thread.start()

    def wish(self, m):
        if self.enc:
            self.enc.wish(m)

    def run(self):
        mic = None
        seq, ts, ssrc = secrets.randbits(15), secrets.randbits(31), secrets.token_bytes(4)
        try:
            rate = RATE[self.codec]
            self.meter, self.enc, mic = Meter(rate, self.gain, self.far), Encoder(self.codec, self.modes), self.source(rate)
            while not self.over:
                f = self.enc.encode(self.meter(mic.read()))
                mark = 0x80 if self.sent == 0 else 0
                self.send(bytes([0x80, self.pt | mark]) + (seq & 0xFFFF).to_bytes(2, "big")
                          + (ts & 0xFFFFFFFF).to_bytes(4, "big") + ssrc + pack(f, self.codec, self.aligned))
                self.sent, seq, ts = self.sent + 1, seq + 1, ts + rate // 50
        except Exception as e:
            self.error = repr(e)
        finally:
            if mic:
                mic.close()
            if self.enc:
                self.enc.close()

    def close(self):
        self.over = True
        self.thread.join(3)

    def report(self):
        m = self.meter
        return (f"{self.codec}: {self.sent} frames sent, last mode {self.enc and self.enc.mode}, level per second "
                f"{m and m.levels} dBFS, {m and m.clipped} samples clipped, "
                f"{m and m.ducked} frames held down as echo" + (f", ERROR {self.error}" if self.error else ""))


class Alsa:
    """mono S16 playback (or capture, see Mic), writes block"""
    def __init__(self, rate, dev="default", latency_us=120000, capture=False):
        self.l, self.h = C.CDLL("libasound.so.2"), C.c_void_p()
        self.l.snd_pcm_writei.argtypes = [C.c_void_p, C.c_void_p, C.c_ulong]
        self.l.snd_pcm_writei.restype = C.c_long
        self.l.snd_pcm_recover.argtypes = [C.c_void_p, C.c_int, C.c_int]
        self.l.snd_strerror.restype = C.c_char_p
        e = self.l.snd_pcm_open(C.byref(self.h), dev.encode(), int(capture), 0)
        if not e:
            e = self.l.snd_pcm_set_params(self.h, 2, 3, 1, rate, 1, latency_us)
        if e:
            raise OSError(f"sound card: {self.l.snd_strerror(e).decode()}")
        self.gaps = 0

    def write(self, pcm):
        at, n = pcm.buffer_info()
        done = 0
        while done < n:
            k = self.l.snd_pcm_writei(self.h, at + 2 * done, n - done)
            if k < 0:
                self.gaps += 1
                if self.l.snd_pcm_recover(self.h, k, 1) < 0:
                    raise OSError("sound card stopped")
                continue
            done += k

    def close(self):
        self.l.snd_pcm_drop(self.h)
        self.l.snd_pcm_close(self.h)


class Player:
    """feed() packets from the network thread; its own thread plays them, 20 ms each"""
    AHEAD, MOST = 4, 12

    def __init__(self, codecs, gain_db=-12.0, sink=Alsa):
        self.codecs, self.gain, self.sink = codecs, 10 ** (gain_db / 20), sink     # {pt: (codec, aligned)}
        self.q, self.more = collections.deque(), threading.Condition()
        self.pt = self.last = self.thread = self.error = None
        self.over = False
        self.played = self.filled = self.lost = self.dropped = self.bad = 0
        self.levels = []                                  # loudness of each second before the gain, dBFS
        self.until = 0

    def speaking(self):
        """is their voice in the room now, or was it a moment ago (the card is up to 0.3 s behind)"""
        return time.monotonic() < self.until

    def feed(self, packet):
        p = rtp(packet)
        if not p or p[0] not in self.codecs or self.over:
            return
        pt, seq, body = p
        if self.pt not in (None, pt):
            return                                        # one codec per test call
        step = 1 if self.last is None else (seq - self.last) & 0xFFFF
        if step == 0 or step > 0x8000:
            return                                        # double or too late
        try:
            frames = unpack(body, *self.codecs[pt])
        except ValueError:
            self.bad += 1
            return
        self.lost += step - 1
        self.last, self.pt = seq, pt
        with self.more:
            self.q.extend(frames)
            while len(self.q) > self.MOST:
                self.q.popleft()
                self.dropped += 1
            self.more.notify()
        if not self.thread:
            self.thread = threading.Thread(target=self.run, daemon=True)
            self.thread.start()

    def run(self):
        out = dec = None
        try:
            codec = self.codecs[self.pt][0]
            dec, out = Decoder(codec), self.sink(RATE[codec])
            with self.more:
                self.more.wait_for(lambda: len(self.q) >= self.AHEAD or self.over, 1)
            power = n = 0
            while not self.over:
                with self.more:
                    f = self.q.popleft() if self.q else None
                pcm = dec.decode(f or NONE)
                self.played += f is not None
                self.filled += f is None
                e = sum(x * x for x in pcm)
                if e / len(pcm) > (32768 * 0.01) ** 2:    # -40 dBFS
                    self.until = time.monotonic() + 0.4
                power, n = power + e, n + len(pcm)
                if n >= RATE[codec]:
                    self.levels.append(round(10 * math.log10(power / n / 32768 ** 2 + 1e-10)))
                    power = n = 0
                g = self.gain * min(1, (self.played + self.filled) / 25)          # half a second of fade in
                out.write(array.array("h", [int(x * g) for x in pcm]))
            if out:
                self.gaps = getattr(out, "gaps", 0)
        except Exception as e:
            self.error = repr(e)
        finally:
            if out:
                out.close()
            if dec:
                dec.close()

    def close(self):
        with self.more:
            self.over = True
            self.more.notify()
        if self.thread:
            self.thread.join(3)

    def report(self):
        if not self.thread:
            return "no sound arrived"
        return (f"{self.codecs[self.pt][0]}: {self.played} frames played, {self.filled} filled in, {self.lost} lost, "
                f"{self.dropped} dropped, {self.bad} unreadable, card ran dry {getattr(self, 'gaps', '?')} times, "
                f"level per second {self.levels} dBFS" + (f", ERROR {self.error}" if self.error else ""))


def selftest():

    def packed(frames, codec, aligned):                   # the other direction, written on its own
        s = "1111" + "0000" * aligned
        for i, f in enumerate(frames):
            s += ("1" if i < len(frames) - 1 else "0") + f"{f[0] >> 3:04b}{f[0] >> 2 & 1}" + "00" * aligned
        for f in frames:
            b = "".join(f"{x:08b}" for x in f[1:])
            s += b if aligned else b[:BITS[codec][f[0] >> 3]]
        s += "0" * (-len(s) % 8)
        return bytes(int(s[i:i + 8], 2) for i in range(0, len(s), 8))

    def tone(codec, k):
        r = RATE[codec]
        return (C.c_int16 * (r // 50))(*[int(8000 * math.sin(2 * math.pi * 440 * (k * r // 50 + i) / r)) for i in range(r // 50)])

    def encoded(codec, count):
        out = C.create_string_buffer(80)
        if codec == NB:
            l = C.CDLL("libopencore-amrnb.so.0")
            l.Encoder_Interface_init.restype = C.c_void_p
            st = C.c_void_p(l.Encoder_Interface_init(0))
            return [C.string_at(out, l.Encoder_Interface_Encode(st, 7, tone(codec, k), out, 0)) for k in range(count)]
        l = C.CDLL("libvo-amrwbenc.so.0")
        l.E_IF_init.restype = C.c_void_p
        st = C.c_void_p(l.E_IF_init())
        return [C.string_at(out, l.E_IF_encode(st, 2, tone(codec, k), out, 0)) for k in range(count)]

    def share(pcm, rate, hz):
        """how much of the sound is this one tone"""
        s = sum(x * math.sin(2 * math.pi * hz * i / rate) for i, x in enumerate(pcm))
        c = sum(x * math.cos(2 * math.pi * hz * i / rate) for i, x in enumerate(pcm))
        return 2 * (s * s + c * c) / len(pcm) / (sum(x * x for x in pcm) + 1)

    for codec in (NB, WB):
        frames = encoded(codec, 100)
        assert len(frames[0]) == 1 + (BITS[codec][frames[0][0] >> 3] + 7) // 8, (codec, len(frames[0]))
        for aligned in (False, True):
            for group in (1, 2):
                for i in range(0, 20, group):
                    got = unpack(packed(frames[i:i + group], codec, aligned), codec, aligned)
                    assert got == frames[i:i + group], (codec, aligned, group, i)
                    if group == 1:
                        assert pack(frames[i], codec, aligned) == packed([frames[i]], codec, aligned), (codec, aligned)
        try:
            unpack(b"\xf0\x00", codec)
            raise SystemExit("accepted a cut payload")
        except ValueError:
            pass

        heard = array.array("h")

        class Sink:
            def __init__(self, rate):
                assert rate == RATE[codec]
                self.k, self.t = 0, time.time()

            def write(self, pcm):                         # on the clock, as a sound card
                self.k += 1
                time.sleep(max(0, self.t + self.k * 0.02 - time.time()))
                heard.extend(pcm)

            def close(self):
                pass
        p = Player({102: (codec, False)}, gain_db=-12, sink=Sink)
        head = lambda seq, pt=102: bytes([0x80, pt]) + (seq & 0xFFFF).to_bytes(2, "big") + bytes(8)
        t, t0 = time.process_time(), time.time()
        for k, f in enumerate(frames):
            time.sleep(max(0, t0 + k * 0.02 - time.time()))
            if k == 50:
                continue                                  # one packet lost on the way
            p.feed(head(65500 + k) + packed([f], codec, False))
            if k == 10:
                p.feed(head(65500 + k) + packed([f], codec, False))       # the same one twice
                p.feed(head(1, 105) + b"\x01\x02\x03\x04")              # a key press event
        p.close()
        used = time.process_time() - t
        assert not p.error, p.error
        assert p.lost == 1 and p.played > 85 and p.bad == 0, p.report()
        mid = heard[RATE[codec] // 2:RATE[codec]]
        peak = max(map(abs, mid))
        assert share(mid, RATE[codec], 440) > 0.9, (codec, share(mid, RATE[codec], 440))
        assert share(mid, RATE[codec], 1000) < 0.05
        assert 1400 < peak < 2800, peak                   # 8000 is 2009 after -12 dB
        print(f"{codec}: ok, {used / 2:.0%} of one CPU core | {p.report()}")
    assert Player({}).report() == "no sound arrived"

    for codec in (NB, WB):                                # the microphone's way: tone with an offset -> packets -> tone
        class Source:
            def __init__(self, rate):
                self.k, self.t = 0, time.time()

            def read(self):                               # on the clock, as a sound card
                self.k += 1
                time.sleep(max(0, self.t + self.k * 0.02 - time.time()))
                return array.array("h", [x // 8 + 900 for x in tone(codec, self.k)])

            def close(self):
                pass
        wire = []
        t = Talker(wire.append, 98, codec, False, (), 12, Source)
        c0 = time.process_time()
        time.sleep(1.2)
        t.wish(0)
        time.sleep(0.8)
        t.close()
        used = time.process_time() - c0
        assert not t.error, t.error
        assert len(wire) > 90 and wire[0][1] == 98 | 0x80 and wire[1][1] == 98, len(wire)
        seqs = [int.from_bytes(w[2:4], "big") for w in wire]
        assert seqs == list(range(seqs[0], seqs[0] + len(wire)))
        assert int.from_bytes(wire[1][4:8], "big") - int.from_bytes(wire[0][4:8], "big") == RATE[codec] // 50
        types = [unpack(rtp(w)[2], codec)[0][0] >> 3 for w in wire]
        assert types[0] == Encoder.TOP[codec] and types[-1] == 0, types
        assert all(abs(a - b) <= 1 for a, b in zip(types, types[1:])), types
        dec, back = Decoder(codec), array.array("h")
        for w in wire[:50]:
            back.extend(dec.decode(unpack(rtp(w)[2], codec)[0]))
        mid = back[RATE[codec] // 2:RATE[codec]]
        assert share(mid, RATE[codec], 440) > 0.9 and 3000 < max(mid) < 5000, (codec, share(mid, RATE[codec], 440), max(mid))
        print(f"{codec} out: ok, {used / 2:.0%} of one CPU core | {t.report()}")
    for hz, least, most in ((10, 0, 0.01), (60, 0.05, 0.15), (1000, 0.97, 1.01)):          # rumble goes, voice stays
        m = Meter(16000, 0)
        y = [v for k in range(50) for v in m(array.array("h", [int(8000 * math.sin(2 * math.pi * hz * (k * 320 + i) / 16000)) for i in range(320)]))]
        assert least <= max(y[8000:]) / 8000 <= most, (hz, max(y[8000:]))
    for raw_db in (-55, -35):                             # far and near voice come out alike, a quiet room is not pumped up
        m, amp = Meter(16000, None), 32768 * 10 ** (raw_db / 20) * math.sqrt(2)
        for k in range(150):
            y = m(array.array("h", [int(amp * math.sin(2 * math.pi * 1000 * (k * 320 + i) / 16000)) for i in range(320)]))
        assert abs(m.levels[-1] - Meter.AUTO) <= 1 and max(y) < 32000, (raw_db, m.levels)
        for k in range(5):
            m(array.array("h", bytes(640)))               # the filter rings out
        g = m.gain
        for k in range(100):
            m(array.array("h", [(i * 7919 + k) % 5 - 2 for i in range(320)]))
        assert m.gain == g, "the gain moved in silence"
    for raw_db, passes in ((-55, False), (-38, True)):     # while they speak: their echo is held down, our voice is not
        amp, far = 32768 * 10 ** (raw_db / 20) * math.sqrt(2), [False]
        m = Meter(16000, None, lambda: far[0])
        for k in range(250):
            far[0] = k >= 150
            m(array.array("h", [int(amp * math.sin(2 * math.pi * 1000 * (k * 320 + i) / 16000)) for i in range(320)]))
            if k == 149:
                g = m.gain
        assert (m.levels[-1] > m.levels[2] - 2) == passes and (passes or m.levels[-1] < m.levels[2] - 16), (raw_db, m.levels)
        assert passes or m.gain == g
    e = Encoder(NB, (0, 2, 4, 7))
    e.wish(5)
    assert e.mode == 7 and e.goal == 4 and Encoder(WB, (0, 1, 2)).mode == 2 and Encoder(WB, (0, 1)).mode == 1
    print("sound self-test ok")


if __name__ == "__main__":
    if "--selftest" in sys.argv:
        selftest()
    elif "--mic-check" in sys.argv:
        sec = int(sys.argv[sys.argv.index("--mic-check") + 1])
        mic, meter = Mic(16000), Meter(16000, 0)
        top = 0
        for _ in range(50 * sec):
            top = max(top, max(map(abs, meter(mic.read()))))
        mic.close()
        print(f"microphone: level per second {meter.levels} dBFS, highest peak {20 * math.log10(max(top, 1) / 32768):.0f} dBFS, "
              f"ran over {mic.a.gaps} times")
    else:
        print(__doc__)
