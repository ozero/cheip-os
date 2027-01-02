#!/usr/bin/python3
# Talks to /dev/cheip_ssd (cheip_ssd.ko): TrustZone SSD calls
import collections
import ctypes
import fcntl
import hashlib
import math
import os
import struct
import sys

FMT = "<8IQ"
IOC = (3 << 30) | (struct.calcsize(FMT) << 16) | (ord("S") << 8) | 1
MBN_MAGIC = b"\xd1\xdc\x4b\x84"
RC_DEFER = 2

_fd = None
_tz_marker = None


def dev_fd():
    global _fd
    if _fd is None:
        _fd = os.open("/dev/cheip_ssd", os.O_RDWR)
    return _fd


def claim_tz_marker():
    """Enforce at most one TrustZone SSD metadata parse per boot."""
    if not _tz_marker:
        return
    if os.path.exists(_tz_marker):
        print("ssd: TrustZone already used in this boot, deferring to next boot", flush=True)
        sys.exit(RC_DEFER)
    os.makedirs(os.path.dirname(_tz_marker) or ".", exist_ok=True)
    try:
        mfd = os.open(_tz_marker, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
    except FileExistsError:
        print("ssd: TrustZone already used in this boot, deferring to next boot", flush=True)
        sys.exit(RC_DEFER)
    try:
        os.write(mfd, f"{os.getpid()}\n".encode())
        os.fsync(mfd)
    finally:
        os.close(mfd)


def call(op, data=b"", ctx=0, last=0, status=0, out1=0):
    buf = ctypes.create_string_buffer(bytes(data), max(len(data), 1))
    io = bytearray(struct.pack(FMT, op, len(data), ctx, last, 0, status, out1, 0, ctypes.addressof(buf)))
    fcntl.ioctl(dev_fd(), IOC, io, True)
    v = struct.unpack(FMT, bytes(io))
    return {"ret": v[4], "status": v[5], "out1": v[6], "out2": v[7], "data": buf.raw[:len(data)]}


def write_atomic(path, data):
    parent = os.path.dirname(path) or "."
    os.makedirs(parent, exist_ok=True)
    tmp = f"{path}.tmp.{os.getpid()}"
    try:
        with open(tmp, "wb") as f:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
        os.chmod(tmp, 0o644)
        os.replace(tmp, path)
    except Exception:
        try:
            os.unlink(tmp)
        except OSError:
            pass
        raise


def shannon_entropy(data):
    c = collections.Counter(data)
    n = len(data) or 1
    return round(-sum(v / n * math.log2(v / n) for v in c.values()), 3)


def has_ssd_metadata(data):
    head = data[:16384]
    return b"<SSD_METADATA>" in head and b"</SSD_METADATA>" in head


def mba_is_plain_valid(data):
    if len(data) < 4096 or len(data) > 1024 * 1024:
        return False, f"unexpected size {len(data)}"
    if data[:4] == b"\x7fELF":
        return False, "ELF wrapper, expected raw MBA segment"
    if has_ssd_metadata(data):
        return False, "still contains SSD_METADATA"
    ent = shannon_entropy(data)
    if ent > 7.8:
        return False, f"entropy too high ({ent}), likely encrypted"
    magic_ok = data[:4] == MBN_MAGIC
    return True, f"size={len(data)} ent={ent} magic={'mbn' if magic_ok else data[:4].hex()}"


def parse_elf32(data):
    if len(data) < 52 or data[:4] != b"\x7fELF":
        return None
    phoff, = struct.unpack_from("<I", data, 28)
    phentsz, phnum = struct.unpack_from("<HH", data, 42)
    if phentsz != 32 or phnum == 0 or phoff + phnum * 32 > len(data):
        return None
    return [struct.unpack_from("<8I", data, phoff + i * 32) for i in range(phnum)]


def modem_is_plain_valid(data):
    ph = parse_elf32(data)
    if not ph:
        return False, "not a valid ELF32 image"
    h_segs = [p for p in ph if (p[6] >> 24) & 7 == 2]
    if not h_segs:
        return False, "no hash segment"
    hoff = h_segs[0][1]
    if hoff + 40 + 32 * len(ph) > len(data):
        return False, "truncated hash table"
    hs = bytes(data[hoff + 40:hoff + 40 + 32 * len(ph)])
    checked = 0
    for i, (t, off, va, pa, fs, ms, fl, al) in enumerate(ph):
        if t != 1 or (fl >> 24) & 7 == 2 or fs == 0:
            continue
        if off + fs > len(data):
            return False, f"segment {i} truncated"
        want = hs[32 * i:32 * i + 32]
        if hashlib.sha256(data[off:off + fs]).digest() != want:
            return False, f"segment {i} hash mismatch"
        checked += 1
    if checked == 0:
        return False, "no loadable segments"
    return True, f"{checked} segments verified"


def decrypt_mba_payload(d, out, chunk=0x10000, limit=None):
    claim_tz_marker()
    r = call(1, d[:8192])
    print("parse status", r["status"], "ctx", r["out1"], "md_end", hex(r["out2"]), flush=True)
    if r["ret"] or r["status"] != 0 or r["out2"] <= 0 or r["out2"] >= len(d):
        return False
    enc = d[r["out2"]:]
    orig_len = len(enc) if limit is None else min(len(enc), limit)
    pad = (-orig_len) % 16
    enc_padded = (enc[:orig_len] + b"\0" * pad)
    res = bytearray()
    for i in range(0, len(enc_padded), chunk):
        part = enc_padded[i:i + chunk]
        last = 1 if i + chunk >= len(enc_padded) else 0
        r2 = call(2, part, ctx=r["out1"], last=last)
        print("frag", hex(i), len(part), "last", last, "ret", r2["ret"], "status", r2["status"], flush=True)
        if r2["ret"] or r2["status"]:
            return False
        res.extend(r2["data"])
    plain = bytes(res[:orig_len])
    ok, info = mba_is_plain_valid(plain)
    print("mba check:", "ok" if ok else "FAILED", info, flush=True)
    if not ok:
        return False
    write_atomic(out, plain)
    print("written", out, flush=True)
    return True


def main():
    global _tz_marker
    argv = sys.argv[1:]
    while len(argv) >= 2 and argv[0] == "--tz-marker":
        _tz_marker = argv[1]
        argv = argv[2:]
    if not argv:
        print("usage: ssdtool.py [--tz-marker PATH] <cmd> ...", file=sys.stderr)
        sys.exit(2)
    cmd = argv[0]
    args = argv[1:]

    if cmd == "info":
        r = call(0)
        print("info ret", r["ret"], "parse avail", r["out1"], "decrypt avail", r["out2"])
    elif cmd == "check-mba":
        f = args[0]
        if not os.path.isfile(f):
            print("mba check: missing", f)
            sys.exit(1)
        ok, info = mba_is_plain_valid(open(f, "rb").read())
        print("mba check:", "ok" if ok else "invalid", info)
        sys.exit(0 if ok else 1)
    elif cmd == "check-modem":
        f = args[0]
        if not os.path.isfile(f):
            print("modem check: missing", f)
            sys.exit(1)
        ok, info = modem_is_plain_valid(open(f, "rb").read())
        print("modem check:", "ok" if ok else "invalid", info)
        sys.exit(0 if ok else 1)
    elif cmd == "mba-elf":
        # Extract the PT_LOAD segment from Windows' qcdsp1v2*.mbn and decrypt it
        # if wrapped in Nokia SSD metadata (without touching TrustZone if plain).
        f, out = args[0], args[1]
        raw = open(f, "rb").read()
        ph = parse_elf32(raw)
        if not ph:
            print("mba-elf: invalid ELF", f, file=sys.stderr)
            sys.exit(1)
        loads = [p for p in ph if p[0] == 1 and p[4] > 0]
        if not loads:
            print("mba-elf: no PT_LOAD segment in", f, file=sys.stderr)
            sys.exit(1)
        off, fs = loads[0][1], loads[0][4]
        seg = raw[off:off + fs]
        if not has_ssd_metadata(seg):
            ok, info = mba_is_plain_valid(seg)
            print("mba-elf: already plain,", "ok" if ok else "FAILED", info, flush=True)
            if not ok:
                sys.exit(1)
            write_atomic(out, seg)
            print("written", out, flush=True)
            sys.exit(0)
        if not decrypt_mba_payload(seg, out, chunk=0x10000):
            sys.exit(1)
    elif cmd == "parse":
        f, off, ln = args[0], int(args[1], 0), int(args[2], 0)
        d = open(f, "rb").read()[off:off + ln]
        claim_tz_marker()
        r = call(1, d)
        print("parse ret", r["ret"], "status", r["status"], "ctx", r["out1"], "md_end", hex(r["out2"]))
    elif cmd == "mba":
        # parse the metadata, decrypt what follows it in one go
        f, off, ln, out = args[0], int(args[1], 0), int(args[2], 0), args[3]
        d = open(f, "rb").read()[off:off + ln]
        chunk = int(args[4], 0) if len(args) > 4 else 0x10000
        limit = int(args[5], 0) if len(args) > 5 else None
        if not decrypt_mba_payload(d, out, chunk=chunk, limit=limit):
            sys.exit(1)
    elif cmd == "segtest":
        f = args[0]
        d = open(f, "rb").read()
        md = d[int(args[1], 0):int(args[2], 0)]
        for spec in args[3:]:
            off, ln = [int(x, 0) for x in spec.split(":")]
            r = call(1, md)
            enc = d[off:off + ln]
            print("seg", hex(off), "len", hex(ln), "raw ent", shannon_entropy(enc), "tail raw", d[off + ln - 8:off + ln + 24].hex())
            out = b""
            for i in range(0, len(enc), 0x10000):
                part = enc[i:i + 0x10000]
                r2 = call(2, part, ctx=r["out1"], last=1 if i + 0x10000 >= len(enc) else 0)
                if r2["ret"] or r2["status"]:
                    print("  decrypt ret", r2["ret"], "status", r2["status"])
                    break
                out += r2["data"]
            print("  parse", r["status"], "ctx", r["out1"], "dec ent", shannon_entropy(out), "head", out[:32].hex(), "tail", out[-16:].hex())
    elif cmd == "chain":
        # one context for several segments in a row: does CBC carry on?
        f = args[0]
        d = open(f, "rb").read()
        md = d[int(args[1], 0):int(args[2], 0)]
        r = call(1, md)
        specs = args[3:]
        for k, spec in enumerate(specs):
            off, ln = [int(x, 0) for x in spec.split(":")]
            full = ln - ln % 16
            enc = d[off:off + full]
            out = b""
            for i in range(0, len(enc), 0x10000):
                part = enc[i:i + 0x10000]
                last = 1 if (k == len(specs) - 1 and i + 0x10000 >= len(enc)) else 0
                r2 = call(2, part, ctx=r["out1"], last=last)
                if r2["ret"] or r2["status"]:
                    print("  decrypt ret", r2["ret"], "status", r2["status"])
                    break
                out += r2["data"]
            print("seg", hex(off), "head", out[:48].hex(), "plain tail", d[off + full:off + ln].hex())
    elif cmd == "ivhunt":
        import base64
        f = args[0]
        d = open(f, "rb").read()
        md = d[int(args[1], 0):int(args[2], 0)]
        iv = base64.b64decode(args[3])
        ph = parse_elf32(d)
        segs = [(i, p[1], p[3], p[4]) for i, p in enumerate(ph) if p[0] == 1 and p[4] >= 32 and (p[6] >> 24) & 7 != 2]
        for i, off, pa, fs in segs:
            r = call(1, md)
            r2 = call(2, d[off:off + 32], ctx=r["out1"], last=1)
            dc0 = bytes(a ^ b for a, b in zip(r2["data"][:16], iv))
            hit = d.find(dc0)
            print(i, hex(off), hex(pa), hex(fs), "D(C0)", dc0.hex(), "found at", hex(hit) if hit >= 0 else "-", "2nd plain", r2["data"][16:32].hex(), flush=True)
    elif cmd == "hashtest":
        f = args[0]
        d = open(f, "rb").read()
        md = d[int(args[1], 0):int(args[2], 0)]
        ph = parse_elf32(d)
        hoff = [p[1] for p in ph if (p[6] >> 24) & 7 == 2][0]
        hs = d[hoff + 40:hoff + 40 + 32 * len(ph)]
        print("ELF header hash ok", hashlib.sha256(d[:ph[0][4]]).digest() == hs[:32], "len0", hex(ph[0][4]))
        for i in [int(x) for x in args[3:]]:
            t, off, va, pa, fs, ms, fl, al = ph[i]
            raw = d[off:off + fs]
            full = fs - fs % 16
            r = call(1, md)
            out = b""
            for j in range(0, full, 0x10000):
                part = raw[j:min(j + 0x10000, full)]
                r2 = call(2, part, ctx=r["out1"], last=1 if j + 0x10000 >= full else 0)
                out += r2["data"]
            dec = out + raw[full:]
            z = bytes(16) + dec[16:]
            want = hs[32 * i:32 * i + 32]
            print(i, "cipher", hashlib.sha256(raw).digest() == want, "dec(iv xml)", hashlib.sha256(dec).digest() == want, "first block 0", hashlib.sha256(z).digest() == want, flush=True)
    elif cmd == "ivrel":
        import base64
        f = args[0]
        d = open(f, "rb").read()
        md = d[int(args[1], 0):int(args[2], 0)]
        iv = base64.b64decode(args[3])
        for spec in args[4:]:
            k, h = spec.split(":")
            v = bytes.fromhex(h)
            r = call(1, md)
            r2 = call(2, v, ctx=r["out1"], last=1)
            x = bytes(a ^ b for a, b in zip(r2["data"], iv))
            print(k, "D(IVk)", x.hex(), "D(IVk)^IVxml", bytes(a ^ b for a, b in zip(x, iv)).hex(), "in file at", hex(d.find(v)), flush=True)
    elif cmd == "chain2":
        f = args[0]
        d = open(f, "rb").read()
        md = d[int(args[1], 0):int(args[2], 0)]
        r = call(1, md)
        for spec in args[3:]:
            off, ln = [int(x, 0) for x in spec.split(":")]
            out = b""
            for i in range(0, ln, 0x10000):
                part = d[off + i:off + min(i + 0x10000, ln)]
                r2 = call(2, part, ctx=r["out1"], last=0)
                if r2["ret"] or r2["status"]:
                    print("  decrypt ret", r2["ret"], "status", r2["status"])
                    break
                out += r2["data"]
            print("seg", hex(off), "head", out[:32].hex(), "tail", out[-8:].hex(), flush=True)
    elif cmd == "modem":
        # The whole modem image, as Windows' qcpil8626.sys does it (12/2026):
        # ONE metadata parse per boot (a second one answers 4, then hangs),
        # then every load segment in order through SSD command 8 with six
        # words: context, load-segment number (counted over PT_LOAD segments
        # that are not the hash segment), last, 0, length, address. Lengths
        # must be whole 16-byte blocks: the last few bytes of a segment are
        # not encrypted. Every segment is checked against the hash table.
        f, out_path = args[0], args[1]
        d = bytearray(open(f, "rb").read())
        ok, info = modem_is_plain_valid(d)
        if ok:
            print("modem: already plain,", info, flush=True)
            write_atomic(out_path, d)
            print("written", out_path, flush=True)
            sys.exit(0)
        ph = parse_elf32(d)
        if not ph:
            print("modem: invalid ELF", f, file=sys.stderr)
            sys.exit(1)
        h_segs = [p for p in ph if (p[6] >> 24) & 7 == 2]
        if not h_segs:
            print("modem: no hash segment", f, file=sys.stderr)
            sys.exit(1)
        hoff = h_segs[0][1]
        hs = bytes(d[hoff + 40:hoff + 40 + 32 * len(ph)])
        x = bytes(d).find(b"<?xml")
        e = bytes(d).find(b"</SSD_METADATA>", x)
        if x < 0 or e < 0:
            print("modem: SSD_METADATA not found", f, file=sys.stderr)
            sys.exit(1)
        e += len(b"</SSD_METADATA>")
        claim_tz_marker()
        r = call(1, bytes(d[x:e]))
        print("parse", r["ret"], r["status"], "ctx", r["out1"], flush=True)
        if r["ret"] or r["status"]:
            sys.exit(1)
        ctx, k, bad, CH = r["out1"], -1, 0, 0x40000
        for i, p in enumerate(ph):
            t, off, va, pa, fs, ms, fl, al = p
            if t != 1 or (fl >> 24) & 7 == 2:
                continue
            k += 1
            raw = bytes(d[off:off + fs])
            want = hs[32 * i:32 * i + 32]
            if fs == 0 or hashlib.sha256(raw).digest() == want:
                continue
            full = fs - fs % 16
            out = bytearray()
            for j in range(0, full, CH):
                part = raw[j:min(j + CH, full)]
                payload = struct.pack("<6I", ctx, k, 1 if j + CH >= full else 0, 0, len(part), 0xF00DF00D) + bytes(40) + part
                r2 = call(6, payload, last=8)
                if r2["ret"] or r2["status"]:
                    print("segment", i, "decrypt error ret", r2["ret"], "status", r2["status"], flush=True)
                    break
                out.extend(r2["data"][64:64 + len(part)])
            out.extend(raw[full:])
            ok = hashlib.sha256(out).digest() == want
            print("segment", i, "ok" if ok else "FAILED", flush=True)
            if ok:
                d[off:off + fs] = out
            else:
                bad += 1
        if bad:
            sys.exit(1)
        write_atomic(out_path, d)
        print("written", out_path, flush=True)
    elif cmd == "avail":
        svc = int(args[0], 0)
        print("svc", svc, "available:", [c for c in range(0, 64) if call(4, ctx=svc, last=c)["out1"] == 1])
    elif cmd == "cmd8":
        f = args[0]
        d = open(f, "rb").read()
        md = d[0x2cc8:0x33ac]
        off, ln = int(args[1], 0), int(args[2], 0)
        for layout in (0, 1, 2):
            for seg in [int(x) for x in args[3].split(",")]:
                r = call(1, md)
                r2 = call(5, d[off:off + ln], ctx=r["out1"], last=1, status=layout, out1=seg)
                print("layout", layout, "seg", seg, "ret", r2["ret"], "status", r2["status"], "head", r2["data"][:32].hex(), flush=True)
    elif cmd == "six":
        f = args[0]
        d = open(f, "rb").read()
        cmdid = int(args[1], 0)
        off, ln = int(args[3], 0), int(args[4], 0)
        r = call(1, d[0x2cc8:0x33ac])
        words = []
        for w in args[2].split(","):
            words.append(0xF00DF00D if w == "P" else r["out1"] if w == "C" else (ln if w == "L" else int(w, 0)))
        payload = struct.pack("<6I", *words) + bytes(40) + d[off:off + ln]
        r2 = call(6, payload, last=cmdid)
        print("cmd", cmdid, "words", args[2], "ret", r2["ret"], "status", r2["status"], r2["out1"], "head", r2["data"][64:96].hex(), flush=True)
    else:
        print("unknown command:", cmd, file=sys.stderr)
        sys.exit(2)


if __name__ == "__main__":
    main()
