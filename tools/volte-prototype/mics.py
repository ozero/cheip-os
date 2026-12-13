#!/usr/bin/env python3
"""Which microphone input hears the voice? Two inputs at a time, side by side, at the same gain.
Prints loudness only: nothing is kept. The mixer goes back to what it was.   mics.py SECONDS_PER_PAIR [gain]"""
import array, math, subprocess, sys

PAIRS = (("ADC1", "ADC3"), ("ADC2", "ADC4"), ("ADC1", "ADC3"))
NAMES = ["DEC1 MUX", "DEC2 MUX", "DEC1 Volume", "DEC2 Volume"] + [f"ADC{i} Volume" for i in (1, 2, 3, 4)]
RATE = 16000


def get(n):
    t = subprocess.run(["amixer", "-c0", "cget", f"name={n}"], capture_output=True, text=True, check=True).stdout
    return t.split(": values=")[1].split()[0]


def put(n, v):
    subprocess.run(["amixer", "-q", "-c0", "cset", f"name={n}", str(v)], check=True)


def db(x):
    """loudness without the constant part and slow drift: each 20 ms block against its own middle"""
    p = n = 0
    for i in range(0, len(x) - 319, 320):
        w = x[i:i + 320]
        m = sum(w) / 320
        p, n = p + sum((v - m) ** 2 for v in w), n + 320
    return round(10 * math.log10(p / max(n, 1) / 32768 ** 2 + 1e-10))


def main():
    sec, gain = int(sys.argv[1]), int(sys.argv[2]) if len(sys.argv) > 2 else 6
    was = {n: get(n) for n in NAMES}
    try:
        for i in (1, 2, 3, 4):
            put(f"ADC{i} Volume", gain)
        for pair in PAIRS:
            for k, a in enumerate(pair):
                put(f"DEC{k + 1} MUX", a)
                put(f"DEC{k + 1} Volume", 84)
            b = subprocess.run(["arecord", "-q", "-D", "plughw:L735,1", "-f", "S16_LE", "-c", "2", "-r", str(RATE),
                                "-d", str(sec + 1), "-t", "raw"], capture_output=True, timeout=sec + 15)
            a = array.array("h", b.stdout)
            for k, name in enumerate(pair):
                x = a[k::2][RATE:]                        # the first second is the input settling
                print(f"{name}: per second {[db(x[s:s + RATE]) for s in range(0, len(x) - RATE + 1, RATE)]} dBFS, peak {max(map(abs, x), default=0)}", flush=True)
            if b.stderr:
                print(b.stderr.decode()[:200])
    finally:
        for n, v in was.items():
            put(n, v)
        print("mixer as before:", {n: get(n) for n in NAMES} == was)


main()
