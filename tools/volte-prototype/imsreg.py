#!/usr/bin/env python3
"""Throwaway test: register with the operator's IMS core from Linux, then leave.

Stage 1 of PLAN.md. Run as root on the phone. Opens the "ims" connection on
wwan1 with a temporary modem profile, reads the subscriber's IMS identity from
the SIM, sends REGISTER, answers the challenge with the SIM, repeats REGISTER
inside ESP (built here: the kernel has none), deregisters and cleans up.

Written from RFC 3261, 3310, 3329, 4303 and 3GPP TS 24.229 / 33.203.
Prints nothing that identifies the subscriber. --raw keeps the SIP text in a
root-only file. At most MAX_REGISTER requests are sent in a run.
"""
import base64, hashlib, hmac, os, re, secrets, select, socket, struct, subprocess, sys, time

DEV, NETDEV, PORT = "/dev/wwan0qmi0", "wwan1", 0x0E05
PORT_UC, PORT_US = 45061, 45062
MAX_REGISTER = 3
RAWLOG = "/run/imsreg-raw.log"


# --- printing without giving the subscriber away ---------------------------
def mask(s):
    s = re.sub(r"(?i)\b(?:[0-9a-f]{0,4}:){3,7}[0-9a-f]{0,4}\b", "<ipv6>", s)
    s = re.sub(r"\d{1,3}(?:\.\d{1,3}){3}", "<ipv4>", s)
    s = re.sub(r'((?:nonce|auts|response|cnonce|username|opaque)=)"[^"]*"', r'\1"<…>"', s)
    s = re.sub(r"(?i)(sips?:|tel:)[^@>;,\s]+@", r"\1<user>@", s)
    s = re.sub(r"(?i)tel:[+\d]+", "tel:<number>", s)
    s = re.sub(r"(?i)(imei:)[\d-]+", r"\1<imei>", s)
    return re.sub(r"\d{6,}", "<digits>", s)


def say(*a):
    print(mask(" ".join(str(x) for x in a)), flush=True)


def raw(tag, data):
    if "--raw" in sys.argv:
        fd = os.open(RAWLOG, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
        os.write(fd, f"\n##### {time.strftime('%H:%M:%S')} {tag}\n".encode() + data + b"\n")
        os.close(fd)


# --- QMI through qmi-proxy ---------------------------------------------------
def tlv(t, v):
    return struct.pack("<BH", t, len(v)) + v


def rpmsg(name):
    """opens a channel of the modem by name, through its rpmsg control device"""
    import fcntl, glob
    ctrl = [d for d in glob.glob("/sys/class/rpmsg/rpmsg_ctrl*")
            if glob.glob(os.path.realpath(d + "/device") + f"/../*:smd-edge.{name}.-1.-1")]
    if not ctrl:
        raise SystemExit("no control device for " + name)
    before = set(glob.glob("/sys/class/rpmsg/rpmsg[0-9]*"))
    c = os.open("/dev/" + os.path.basename(ctrl[0]), os.O_RDWR)
    fcntl.ioctl(c, 0x4028B501, struct.pack("<32sII", name.encode(), 0xFFFFFFFF, 0xFFFFFFFF))
    os.close(c)
    time.sleep(0.5)
    new = set(glob.glob("/sys/class/rpmsg/rpmsg[0-9]*")) - before
    for d in new:
        if open(d + "/name").read().strip() == name:
            return os.open("/dev/" + os.path.basename(d), os.O_RDWR)
    raise SystemExit("no endpoint for " + name)


class Qmi:
    def __init__(self, channel=None):
        self.fd, self.buf, self.tx = None, b"", 0
        if channel:
            self.fd = rpmsg(channel)
            self.cid = self.ok(self.req(0, 0, 0x0022, tlv(1, b"\x01")), "client")[1][1]
            # raw IP for this channel's data port: the modem starts with Ethernet
            # frames, and forgets the choice when the channel is closed
            w = self.ok(self.req(0, 0, 0x0022, tlv(1, b"\x1a")), "data format client")[1][1]
            self.ok(self.req(0x1A, w, 0x0020, tlv(0x10, b"\0") + tlv(0x11, struct.pack("<I", 2))), "raw IP")
            return
        self.s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.s.settimeout(45)
        self.s.connect("\0qmi-proxy")
        self.tx = 0
        self.ok(self.req(0, 0, 0xFF00, tlv(1, DEV.encode())), "proxy")
        self.cid = self.ok(self.req(0, 0, 0x0022, tlv(1, b"\x01")), "client")[1][1]

    @staticmethod
    def ok(o, what):
        r, e = struct.unpack("<HH", o[2])
        if r:
            raise SystemExit(f"modem: {what} refused, error {e}")
        return o

    def _read(self, n):
        if self.fd is not None:             # one read is one whole message
            while len(self.buf) < n:
                if not select.select([self.fd], [], [], 45)[0]:
                    raise SystemExit("modem: no answer on the control channel")
                self.buf += os.read(self.fd, 4096)
            b, self.buf = self.buf[:n], self.buf[n:]
            return b
        b = b""
        while len(b) < n:
            c = self.s.recv(n - len(b))
            if not c:
                raise SystemExit("modem: qmi-proxy closed")
            b += c
        return b

    def req(self, svc, cid, msg, tl=b""):
        self.tx = self.tx % 250 + 1
        sdu = struct.pack("<BBHH" if svc == 0 else "<BHHH", 0, self.tx, msg, len(tl)) + tl
        pkt = struct.pack("<BHBBB", 1, len(sdu) + 5, 0, svc, cid) + sdu
        os.write(self.fd, pkt) if self.fd is not None else self.s.sendall(pkt)
        while True:
            h = self._read(3)
            p = self._read(struct.unpack("<H", h[1:])[0] - 2)
            if p[1] != svc:
                continue
            f, t, _m, _l = struct.unpack("<BBHH", p[3:9]) if svc == 0 else struct.unpack("<BHHH", p[3:10])
            if f & (1 if svc == 0 else 2) and t == self.tx:
                b, o, i = p[9 if svc == 0 else 10:], {}, 0
                while i + 3 <= len(b):
                    k, l = struct.unpack("<BH", b[i:i + 3])
                    o[k] = b[i + 3:i + 3 + l]
                    i += 3 + l
                return o

    def close(self):
        import fcntl
        if self.fd is not None:
            try:
                fcntl.ioctl(self.fd, 0xB502)
            except OSError:
                pass
            os.close(self.fd)

    def wds(self, msg, tl=b""):
        return self.req(1, self.cid, msg, tl)


class Pdn:
    """The ims connection, with a temporary profile that asks for the P-CSCF"""
    def __init__(self):
        self.q, self.prof, self.handle, self.conf = Qmi("DATA6_CNTL"), None, None, []

    def up(self):
        q = self.q
        self.prof = q.ok(q.wds(0x0027, tlv(1, b"\0") + tlv(0x10, b"imstest") + tlv(0x11, b"\x02")
                               + tlv(0x14, b"ims") + tlv(0x1F, b"\x01") + tlv(0x22, b"\x01")), "profile")[1]
        q.ok(q.wds(0x004D, tlv(1, b"\x06")), "ip family")
        self.handle = q.ok(q.wds(0x0020, tlv(0x31, self.prof[1:2]) + tlv(0x19, b"\x06")), "ims connection")[1]
        g = q.ok(q.wds(0x002D, tlv(0x10, struct.pack("<I", 0x7FFFF))), "settings")
        self.local = socket.inet_ntop(socket.AF_INET6, g[0x25][:16])
        l = g.get(0x2E, b"\0")
        self.pcscf = [socket.inet_ntop(socket.AF_INET6, l[1 + 16 * i:17 + 16 * i]) for i in range(l[0])]
        self.mtu = struct.unpack("<I", g[0x29])[0] if 0x29 in g else 1280
        if not self.pcscf:
            raise SystemExit("the network gave no P-CSCF")
        ip("link", "set", NETDEV, "mtu", str(self.mtu))
        ip("link", "set", NETDEV, "up")
        self.conf.append(("addr", "del", f"{self.local}/128", "dev", NETDEV))
        ip("-6", "addr", "add", f"{self.local}/128", "dev", NETDEV)
        for p in self.pcscf:
            self.conf.insert(0, ("route", "del", f"{p}/128", "dev", NETDEV))
            ip("-6", "route", "add", f"{p}/128", "dev", NETDEV)

    def down(self):
        for c in self.conf:
            ip("-6", *c, check=False)
        if self.handle:
            ip("link", "set", NETDEV, "down", check=False)
            say("ims connection closed", struct.unpack("<HH", self.q.wds(0x0021, tlv(1, self.handle))[2]))
        if self.prof:
            say("temporary profile deleted", struct.unpack("<HH", self.q.wds(0x0029, tlv(1, self.prof))[2]))
        self.q.req(0, 0, 0x0023, tlv(1, bytes([1, self.q.cid])))
        self.q.close()


def ip(*a, check=True):
    r = subprocess.run(["ip", *a], capture_output=True, text=True)
    if check and r.returncode:
        raise SystemExit("ip " + mask(" ".join(a)) + ": " + mask(r.stderr.strip()))


# --- the SIM -----------------------------------------------------------------
def qmicli(*a):
    r = subprocess.run(["qmicli", "-p", "-d", DEV, *a], capture_output=True, text=True, timeout=30)
    return r.stdout + r.stderr


def apps(text):
    """{'usim': aid, 'isim': aid} from --uim-get-card-status"""
    out, kind = {}, None
    for line in text.splitlines():
        m = re.search(r"Application type:\s*'(\w+)", line)
        if m:
            kind = m[1]
        t = line.strip()
        if kind and re.fullmatch(r"(?:[0-9A-Fa-f]{2}:){6,}[0-9A-Fa-f]{2}", t):
            out.setdefault(kind, t)
            kind = None
    return out


class Channel:
    def __init__(self, aid):
        o = qmicli(f"--uim-open-logical-channel=1,{aid}", "--client-no-release-cid")
        m, c = re.search(r"completed:\s*(\d+)", o), re.search(r"CID:\s*'(\d+)'", o)
        self.cid = c and c[1]
        if not m:
            self.close()
            raise OSError("the SIM opened no channel")
        self.n = int(m[1])

    def apdu(self, body):
        """CLA is filled in here; follows 61xx and 6Cxx. Returns (data, sw)"""
        cmd, data = bytes([self.n]) + body, b""
        while True:
            o = qmicli(f"--uim-send-apdu=1,{self.n},{cmd.hex().upper()}", f"--client-cid={self.cid}",
                       "--client-no-release-cid")
            m = re.findall(r"(?:[0-9A-Fa-f]{2}:)+[0-9A-Fa-f]{2}", o)
            if not m:
                raise OSError("the SIM gave no answer to a command")
            r = bytes.fromhex(max(m, key=len).replace(":", ""))
            data += r[:-2]
            if r[-2] == 0x61:
                cmd = bytes([self.n, 0xC0, 0, 0, r[-1]])
            elif r[-2] == 0x6C:
                cmd = cmd[:4] + r[-1:]
            else:
                return data, r[-2:]

    def select(self, fid):
        d, sw = self.apdu(b"\xA4\x00\x04\x02" + fid + b"\0")
        return d if sw == b"\x90\0" else None

    def binary(self, fid):
        d = self.select(fid)
        if d is None:
            return None
        n = fcp(d).get(0x80)
        d, sw = self.apdu(b"\xB0\0\0" + bytes([min(int.from_bytes(n, "big"), 255) if n else 0]))
        return d if sw == b"\x90\0" else None

    def records(self, fid):
        d = self.select(fid)
        desc = fcp(d).get(0x82, b"") if d else b""
        if len(desc) < 5:
            return []
        size, out = int.from_bytes(desc[2:4], "big"), []
        for i in range(1, desc[4] + 1):
            r, sw = self.apdu(bytes([0xB2, i, 4, min(size, 255)]))
            if sw == b"\x90\0":
                out.append(r)
        return out

    def close(self):
        if getattr(self, "n", None):
            qmicli(f"--uim-close-logical-channel=1,{self.n}", f"--client-cid={self.cid}", "--client-no-release-cid")
        if self.cid:
            qmicli("--uim-noop", f"--client-cid={self.cid}")


def fcp(d):
    """tags of the file description (62 len …)"""
    out = {}
    if d[:1] != b"\x62":
        return out
    i = 2 if d[1] < 0x80 else 3
    while i + 2 <= len(d):
        out[d[i]] = d[i + 2:i + 2 + d[i + 1]]
        i += 2 + d[i + 1]
    return out


def text80(d):
    """tag 80, a length, UTF-8: how the ISIM stores names"""
    return d[2:2 + d[1]].decode("utf-8", "replace") if d and d[0] == 0x80 and 0 < d[1] < 0xFF else None


def identity(sim):
    """(impi, domain, impu, channel used for AUTHENTICATE)"""
    if "isim" in sim:
        try:
            ch = Channel(sim["isim"])
            impi, dom = text80(ch.binary(b"\x6F\x02")), text80(ch.binary(b"\x6F\x03"))
            impu = [t for t in map(text80, ch.records(b"\x6F\x04")) if t]
            say(f"ISIM: private id {bool(impi)}, domain {dom}, {len(impu)} public id")
            if impi and dom and impu:
                return impi, dom, impu[0], ch
            ch.close()
        except OSError as e:
            say("ISIM not usable:", e)
    ch = Channel(sim["usim"])
    b = ch.binary(b"\x6F\x07")
    imsi = "".join(f"{x & 15:x}{x >> 4:x}" for x in b[1:1 + b[0]])[1:].rstrip("f")
    ad = ch.binary(b"\x6F\xAD")
    n = ad[3] & 15 if ad and len(ad) > 3 and ad[3] & 15 in (2, 3) else 2
    dom = f"ims.mnc{imsi[3:3 + n].zfill(3)}.mcc{imsi[:3]}.3gppnetwork.org"
    say("identity made from the USIM, domain", dom)
    return f"{imsi}@{dom}", dom, f"sip:{imsi}@{dom}", ch


def aka(ch, rand, autn):
    d, sw = ch.apdu(b"\x88\0\x81\x22\x10" + rand + b"\x10" + autn + b"\0")
    if sw != b"\x90\0" or not d:
        raise SystemExit(f"the SIM refused the challenge, status {sw.hex()}")
    return aka_answer(d)


def aka_answer(d):
    """('ok', res, ck, ik) or ('sync', auts)"""
    parts, i = [], 1
    while i < len(d):
        parts.append(d[i + 1:i + 1 + d[i]])
        i += 1 + d[i]
    return ("ok", *parts[:3]) if d[0] == 0xDB else ("sync", parts[0])


# --- ESP, transport mode, UDP inside -----------------------------------------
def checksum(src, dst, udp):
    b = socket.inet_pton(socket.AF_INET6, src) + socket.inet_pton(socket.AF_INET6, dst) \
        + struct.pack(">II", len(udp), 17) + udp + b"\0" * (len(udp) % 2)
    s = sum(struct.unpack(f">{len(b) // 2}H", b))
    while s >> 16:
        s = (s & 0xFFFF) + (s >> 16)
    return (~s & 0xFFFF) or 0xFFFF


class Esp:
    def __init__(self, alg, ealg, ck, ik):
        self.key = ik + b"\0" * 4 if alg == "hmac-sha-1-96" else ik
        self.hash = "sha1" if alg == "hmac-sha-1-96" else "md5"
        self.ck, self.ealg, self.seq = ck, ealg, {}

    def _aes(self, iv):
        from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
        return Cipher(algorithms.AES(self.ck), modes.CBC(iv))

    def seal(self, spi, inner):
        self.seq[spi] = self.seq.get(spi, 0) + 1
        block = 16 if self.ealg == "aes-cbc" else 4
        n = -(len(inner) + 2) % block
        p = inner + bytes(range(1, n + 1)) + bytes([n, 17])
        if self.ealg == "aes-cbc":
            iv = os.urandom(16)
            e = self._aes(iv).encryptor()
            p = iv + e.update(p) + e.finalize()
        b = struct.pack(">II", spi, self.seq[spi]) + p
        return b + hmac.new(self.key, b, self.hash).digest()[:12]

    def open(self, pkt):
        """(spi, inner) or None when the check fails"""
        b, icv = pkt[:-12], pkt[-12:]
        if len(b) < 10 or not hmac.compare_digest(hmac.new(self.key, b, self.hash).digest()[:12], icv):
            return None
        p = b[8:]
        if self.ealg == "aes-cbc":
            d = self._aes(p[:16]).decryptor()
            p = d.update(p[16:]) + d.finalize()
        return struct.unpack(">I", b[:4])[0], p[:-2 - p[-2]], p[-1]


# --- SIP ---------------------------------------------------------------------
def parse(b):
    head = b.partition(b"\r\n\r\n")[0].decode("utf-8", "replace")
    lines = re.sub(r"\r\n[ \t]+", " ", head).split("\r\n")
    h = {}
    for l in lines[1:]:
        k, _, v = l.partition(":")
        h.setdefault(k.strip().lower(), []).append(v.strip())
    return lines[0], h


def params(s):
    return {k.lower(): v.strip('"') for k, v in re.findall(r'([\w-]+)\s*=\s*("[^"]*"|[^,;\s]+)', s)}


def digest(user, realm, secret, uri, nonce, qop, cnonce, method="REGISTER"):
    m = lambda b: hashlib.md5(b).hexdigest()
    a1 = m(f"{user}:{realm}:".encode() + secret)
    a2 = m(f"{method}:{uri}".encode())
    return m(f"{a1}:{nonce}:00000001:{cnonce}:{qop}:{a2}".encode() if qop else f"{a1}:{nonce}:{a2}".encode())


def choose(lines):
    """the operator's best mechanism that this program can do"""
    best = None
    for item in ",".join(lines).split(","):
        p = params(item)
        if not item.strip().lower().startswith("ipsec-3gpp") or "spi-c" not in p:
            continue
        p.setdefault("ealg", "null")
        if p.get("alg") in ("hmac-sha-1-96", "hmac-md5-96") and p["ealg"] in ("aes-cbc", "null") \
                and p.get("prot", "esp") == "esp" and p.get("mod", "trans") == "trans":
            if best is None or float(p.get("q", 1)) > float(best.get("q", 1)):
                best = p
    return best


class Client:
    def __init__(self, pdn, impi, dom, impu, ch, imei, pani):
        self.local, self.p = pdn.local, pdn.pcscf[0]
        self.impi, self.dom, self.impu, self.ch = impi, dom, impu, ch
        self.uri, self.imei, self.pani = f"sip:{dom}", imei, pani
        self.callid, self.tag, self.cseq = secrets.token_hex(12), secrets.token_hex(5), 0
        self.user = secrets.token_hex(8)
        self.spi = [secrets.randbelow(0x7FFFEFFF) + 0x1000 for _ in range(2)]
        self.plain = socket.socket(socket.AF_INET6, socket.SOCK_DGRAM)
        self.plain.bind((self.local, 5060))
        self.raw = socket.socket(socket.AF_INET6, socket.SOCK_RAW, 50)
        self.raw.bind((self.local, 0))
        self.esp = self.srv = None
        self.sent = 0

    def build(self, auth, expires, port, verify=None):
        self.cseq += 1
        self.branch = "z9hG4bK" + secrets.token_hex(8)
        sec = ", ".join(f"ipsec-3gpp; alg=hmac-sha-1-96; ealg={e}; spi-c={self.spi[0]}; spi-s={self.spi[1]}; "
                        f"port-c={PORT_UC}; port-s={PORT_US}" for e in ("aes-cbc", "null"))
        feat = f';+sip.instance="<urn:gsma:imei:{self.imei[:8]}-{self.imei[8:14]}-0>"' if self.imei else ""
        feat += ';+g.3gpp.icsi-ref="urn%3Aurn-7%3A3gpp-service.ims.icsi.mmtel"'
        a = f'Digest username="{self.impi}", realm="{self.dom}", uri="{self.uri}", ' + (auth or 'nonce="", response=""')
        l = [f"REGISTER {self.uri} SIP/2.0",
             f"Via: SIP/2.0/UDP [{self.local}]:{port};branch={self.branch}",
             "Max-Forwards: 70",
             f"From: <{self.impu}>;tag={self.tag}", f"To: <{self.impu}>",
             f"Call-ID: {self.callid}", f"CSeq: {self.cseq} REGISTER",
             f"Contact: <sip:{self.user}@[{self.local}]:{port}>{feat};expires={expires}",
             f"Authorization: {a}",
             "Require: sec-agree", "Proxy-Require: sec-agree", "Supported: path, sec-agree",
             f"Security-Client: {sec}"]
        if verify:
            l.append(f"Security-Verify: {verify}")
        if self.pani:
            l.append(f"P-Access-Network-Info: {self.pani}")
        l += [f"Expires: {expires}", "Content-Length: 0", "", ""]
        return "\r\n".join(l).encode()

    def exchange(self, msg, protected):
        """sends one REGISTER (same bytes again if unanswered, RFC 3261 timer E), returns the final answer"""
        if self.sent >= MAX_REGISTER + 1:          # + 1: the goodbye
            raise SystemExit("enough requests for one run")
        self.sent += 1
        raw("sent" + (" (esp)" if protected else ""), msg)
        say(f"-> REGISTER {self.cseq}", "inside ESP" if protected else "in the clear", f"({len(msg)} bytes)")
        end, wait, again = time.time() + 20, 2.0, 0
        while time.time() < end:
            if time.time() >= again:
                self.send(msg, protected)
                again, wait = time.time() + wait, min(wait * 2, 8)
            r, _, _ = select.select([self.plain, self.raw], [], [], max(0.05, min(again, end) - time.time()))
            for s in r:
                b, frm = s.recvfrom(65535)
                if frm[0] != self.p:
                    continue
                if s is self.raw:
                    o = self.esp and self.esp.open(b)
                    if not o or o[2] != 17:
                        say("   an ESP packet that does not check out" if not o else f"   ESP carrying protocol {o[2]}")
                        continue
                    say("   ESP ok, on", {self.spi[0]: "client", self.spi[1]: "server"}.get(o[0], "an unknown"), "SA")
                    b = o[1][8:]
                first, h = parse(b)
                raw("received", b)
                if not first.startswith("SIP/2.0 "):
                    say("   <- request", first.split(" ")[0], "(not answered by this test)")
                    continue
                say("<-", first)
                if first[8] != "1" and h.get("cseq", [""])[0].split()[:1] == [str(self.cseq)]:
                    return int(first[8:11]), h
        say("<- no answer in 20 s")
        return None, {}

    def send(self, msg, protected):
        if not protected:
            return self.plain.sendto(msg, (self.p, 5060))
        s = self.srv
        u = struct.pack(">HHHH", PORT_UC, int(s["port-s"]), 8 + len(msg), 0) + msg
        u = u[:6] + struct.pack(">H", checksum(self.local, self.p, u)) + u[8:]
        self.raw.sendto(self.esp.seal(int(s["spi-s"]), u), (self.p, 0))


SHOWN = ("www-authenticate", "security-server", "warning", "reason", "retry-after", "server", "unsupported",
         "require", "min-expires", "error-info", "service-route", "p-associated-uri", "path", "contact", "expires",
         "content-type")


def show(h):
    for k in SHOWN:
        for v in h.get(k, []):
            say(f"     {k}: {v[:260]}")


def register(c):
    code, h = c.exchange(c.build(None, 600000, 5060), False)
    show(h)
    resynced = False
    while code == 401:
        ch = params(h["www-authenticate"][0])
        n = base64.b64decode(ch["nonce"])
        if not ch.get("algorithm", "").upper().startswith("AKAV1") or len(n) < 32:
            say("the challenge is not AKAv1:", ch.get("algorithm"))
            return False
        got = aka(c.ch, n[:16], n[16:32])
        if got[0] == "sync":
            if resynced:
                say("the SIM asks to resynchronise a second time")
                return False
            resynced = True
            say("the SIM asks to resynchronise its counter (normal the first time)")
            auts = base64.b64encode(got[1]).decode()
            cn = secrets.token_hex(8)
            r = digest(c.impi, ch["realm"], b"", c.uri, ch["nonce"], "auth", cn)
            a = f'nonce="{ch["nonce"]}", algorithm=AKAv1-MD5, response="{r}", auts="{auts}", qop=auth, nc=00000001, cnonce="{cn}"'
            code, h = c.exchange(c.build(a, 600000, 5060), False)
            show(h)
            continue
        _, res, ck, ik = got
        say(f"the SIM accepted the operator and answered (RES {len(res)} bytes)")
        c.srv = choose(h.get("security-server", []))
        if not c.srv:
            say("no usable Security-Server")
            return False
        c.esp = Esp(c.srv["alg"], c.srv["ealg"], ck, ik)
        c.verify = ", ".join(h["security-server"])
        qop = "auth" if "auth" in ch.get("qop", "") else None

        def auth():
            cn = secrets.token_hex(8)
            r = digest(c.impi, ch["realm"], res, c.uri, ch["nonce"], qop, cn)
            return f'nonce="{ch["nonce"]}", algorithm=AKAv1-MD5, response="{r}"' \
                + (f', opaque="{ch["opaque"]}"' if "opaque" in ch else "") \
                + (f', qop=auth, nc=00000001, cnonce="{cn}"' if qop else "")
        code, h = c.exchange(c.build(auth(), 600000, PORT_US, c.verify), True)
        show(h)
        if code == 200:
            say("*** REGISTERED ***")
            c.auth, c.reg = auth, h
            return True
        return False
    return False


def goodbye(c):
    time.sleep(1)
    code, _ = c.exchange(c.build(c.auth(), 0, PORT_US, c.verify), True)
    say("deregistered" if code == 200 else f"the goodbye was answered {code}; closing the connection ends it")


def cell(text):
    """P-Access-Network-Info from the serving LTE cell (TS 24.229 7.2A.4)"""
    p, a, c = (re.search(k + r":\s*'(\d+)'", text) for k in ("PLMN", "Tracking Area Code", "Global Cell ID"))
    if p and a and c:
        return f"3GPP-E-UTRAN-FDD; utran-cell-id-3gpp={p[1]}{int(a[1]):04x}{int(c[1]):07x}"


def selftest():
    assert cell("PLMN: '44011'\nTracking Area Code: '4660'\nGlobal Cell ID: '1234567'\n") \
        == "3GPP-E-UTRAN-FDD; utran-cell-id-3gpp=440111234012d687"
    assert cell("") is None
    # RFC 3310 gives no full vector; RFC 2617's checks the digest
    assert digest("Mufasa", "testrealm@host.com", b"Circle Of Life", "/dir/index.html",
                  "dcd98b7102dd2f0e8b11d0f600bfb0c093", "auth", "0a4f113b", "GET") == "6629fae49393a05397450978507c4ef1"
    for alg in ("hmac-sha-1-96", "hmac-md5-96"):
        for e in ("aes-cbc", "null"):
            x = Esp(alg, e, b"c" * 16, b"i" * 16)
            for n in range(0, 40):
                assert x.open(x.seal(77, b"z" * n)) == (77, b"z" * n, 17)
            bad = bytearray(x.seal(77, b"hello")); bad[12] ^= 1
            assert x.open(bytes(bad)) is None
    u = struct.pack(">HHHH", 1, 2, 11, 0) + b"abc"
    u = u[:6] + struct.pack(">H", checksum("::1", "::2", u)) + u[8:]
    assert checksum("::1", "::2", u) == 0xFFFF
    assert aka_answer(bytes.fromhex("db02aabb01cc01dd08" + "00" * 8)) == ("ok", b"\xaa\xbb", b"\xcc", b"\xdd")
    assert aka_answer(b"\xdc\x0e" + b"a" * 14) == ("sync", b"a" * 14)
    s = choose(["ipsec-3gpp;q=0.1;alg=hmac-md5-96;spi-c=1;spi-s=2;port-c=3;port-s=4, "
                "ipsec-3gpp; q=0.9; alg=hmac-sha-1-96; ealg=aes-cbc; spi-c=5;spi-s=6;port-c=7;port-s=8"])
    assert s["spi-s"] == "6" and s["ealg"] == "aes-cbc"
    assert choose(["tls;q=1"]) is None
    assert fcp(bytes.fromhex("620b8205422100280380020010"))[0x82].hex() == "4221002803"
    assert text80(b"\x80\x03abc\xff") == "abc" and text80(b"\xff\xff\xff") is None
    f, h = parse(b"SIP/2.0 401 X\r\nCSeq: 1 REGISTER\r\nWWW-Authenticate: Digest realm=\"r\",\r\n nonce=\"a==\", algorithm=AKAv1-MD5, qop=\"auth,auth-int\"\r\n\r\n")
    assert params(h["www-authenticate"][0]) == {"realm": "r", "nonce": "a==", "algorithm": "AKAv1-MD5", "qop": "auth,auth-int"}
    for t, gone in (("<sip:440110123456789@ims.mnc011.mcc440.3gppnetwork.org>", "0123456789"),
                    ("sip:+819012345678@x", "8190"), ("tel:+819012345678", "8190"), ("[240b:c010:1:2:3:4:5:6]:5060", "c010"),
                    ("240b:c010::7", "c010"), ('username="440110123456789@x"', "440110"), ("imei:35999999-123456-0", "35999999"), ("imei:35999999-123456-0", "123456")):
        assert gone not in mask(t), (t, mask(t))
    print("self-test ok")


def main():
    if "--selftest" in sys.argv:
        return selftest()
    m = re.search(r"IMEI:\s*'(\d{14,15})", qmicli("--dms-get-ids"))
    pani = cell(qmicli("--nas-get-cell-location-info"))
    say("cell information for the operator:", bool(pani), "| device id:", bool(m))
    pdn = ch = None
    try:
        impi, dom, impu, ch = identity(apps(qmicli("--uim-get-card-status")))
        pdn = Pdn()
        pdn.up()
        say(f"ims connection up, {len(pdn.pcscf)} P-CSCF, MTU {pdn.mtu}")
        if "--prepare" in sys.argv:
            return
        c = Client(pdn, impi, dom, impu, ch, m and m[1], pani)
        ok = register(c)
        say("RESULT:", "registered" if ok else "not registered")
        if ok:
            goodbye(c)
    finally:
        if pdn:
            pdn.down()
        if ch:
            ch.close()


if __name__ == "__main__":
    main()
