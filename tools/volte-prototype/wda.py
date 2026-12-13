"""Link-layer format of a port: 'get' or 'raw'. argv: [DATAx_CNTL|proxy] [get|raw]"""
import sys, struct
sys.path.insert(0, "/tmp/v")
import imsreg as r
from imsreg import tlv
q = r.Qmi(None if sys.argv[1] == "proxy" else sys.argv[1])
a = q.req(0, 0, 0x0022, tlv(1, b"\x1a")); c = a[1][1] if 1 in a and struct.unpack("<H", a[2][:2])[0] == 0 else None
if c is None: print("no WDA", a[2].hex())
else:
    f = lambda: {hex(k): v.hex() for k, v in q.req(0x1A, c, 0x0021).items()}
    print(sys.argv[1], "now", f())
    if sys.argv[2] == "raw":
        print("set", q.req(0x1A, c, 0x0020, tlv(0x10, b"\0") + tlv(0x11, struct.pack("<I", 2)) + tlv(0x12, struct.pack("<I", 0)) + tlv(0x13, struct.pack("<I", 0)))[2].hex()); print("then", f())
    q.req(0, 0, 0x0023, tlv(1, bytes([0x1A, c])))
q.req(0, 0, 0x0023, tlv(1, bytes([1, q.cid])))
