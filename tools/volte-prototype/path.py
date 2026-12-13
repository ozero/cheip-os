"""Does wwan1 carry packets at all? Opens the ordinary data APN there and pings a public address."""
import sys, socket, struct, time, select
sys.path.insert(0, "/tmp/v")
import imsreg as r
from imsreg import tlv
r.NETDEV, r.PORT = sys.argv[1], int(sys.argv[2], 16); early = "early" in sys.argv
print("==", *sys.argv[1:])
if early: r.ip("link", "set", r.NETDEV, "up"); time.sleep(1)
ctl = next((x for x in sys.argv if x.startswith("DATA")), None)
q = r.Qmi(ctl); h = None; a = None
rb = lambda o: struct.unpack("<HH", o[2])
try:
    print("bind", ctl or rb(q.wds(0x0089, tlv(1, struct.pack("<H", r.PORT)))), "family", rb(q.wds(0x004D, tlv(1, b"\x06"))))
    o = q.wds(0x0020, tlv(0x14, b"rakuten.jp") + tlv(0x19, b"\x06")); print("start", rb(o), {hex(k): v.hex() for k, v in o.items() if k in (0x10, 0x11)})
    h = o.get(1)
    if h and rb(o) == (0, 0):
        g = q.wds(0x002D, tlv(0x10, struct.pack("<I", 0x7FFFF)))
        a = socket.inet_ntop(socket.AF_INET6, g[0x25][:16])
        r.ip("link", "set", r.NETDEV, "up"); r.ip("-6", "addr", "add", a + "/128", "dev", r.NETDEV)
        t = "2001:4860:4860::8888"; r.ip("-6", "route", "add", t + "/128", "dev", r.NETDEV, "metric", "1")
        s = socket.socket(socket.AF_INET6, socket.SOCK_RAW, 58); s.bind((a, 0))
        c = socket.socket(socket.AF_PACKET, socket.SOCK_DGRAM, socket.htons(3)); c.bind((r.NETDEV, 3)); t0 = time.time(); nxt = 0; n = 0; log = []
        while time.time() < t0 + 14:
            if time.time() >= nxt and n < 12: s.sendto(struct.pack(">BBHHH", 128, 0, 0, 99, n) + b"x" * 16, (t, 0)); n += 1; nxt = time.time() + 1
            if select.select([c], [], [], 0.2)[0]:
                b, f = c.recvfrom(2048)
                log.append(f"{time.time()-t0:.1f}{'>' if f[2] == 4 else '<'}{'v6' if b[0]>>4==6 else hex(b[0])}:{b[6]}/{b[40] if len(b)>40 else '-'}" + ("" if f[2]==4 else "(to us)" if b[24:40]==socket.inet_pton(10,a) else "(to other)"))
        print(" ".join(log))
        print("done pinging")
finally:
    if a:
        r.ip("-6", "route", "del", "2001:4860:4860::8888/128", "dev", r.NETDEV, check=False); r.ip("-6", "addr", "del", a + "/128", "dev", r.NETDEV, check=False)
        r.ip("link", "set", r.NETDEV, "down", check=False)
    if h: print("stop", rb(q.wds(0x0021, tlv(1, h))))
    q.req(0, 0, 0x0023, tlv(1, bytes([1, q.cid])))
