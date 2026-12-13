# One WDS client of our own through qmi-proxy: bind a spare data port, start apn=ims (IPv6), ask for the P-CSCF list, stop, release.
import socket,struct,sys,re
s=socket.socket(socket.AF_UNIX,socket.SOCK_STREAM); s.connect("\0qmi-proxy"); s.settimeout(40)
tx=[0]
def tlv(t,v): return struct.pack("<BH",t,len(v))+v
def rx():
    h=b""
    while len(h)<3: h+=s.recv(3-len(h))
    n=struct.unpack("<H",h[1:3])[0]+1-3; b=b""
    while len(b)<n: b+=s.recv(n-len(b))
    return h+b
def parse(b):
    o={};i=0
    while i+3<=len(b):
        t,l=struct.unpack("<BH",b[i:i+3]); o[t]=b[i+3:i+3+l]; i+=3+l
    return o
def req(svc,cid,msg,tl=b""):
    tx[0]=tx[0]%250+1
    if svc==0: sdu=struct.pack("<BBHH",0,tx[0],msg,len(tl))+tl
    else: sdu=struct.pack("<BHHH",0,tx[0],msg,len(tl))+tl
    s.sendall(struct.pack("<BHBBB",1,len(sdu)+5,0,svc,cid)+sdu)
    while True:
        r=rx(); sv,c=r[4],r[5]; p=r[6:]
        if sv!=svc: continue
        if svc==0:
            f,t,m,l=struct.unpack("<BBHH",p[:6]); q=p[6:]
            if f&1 and t==tx[0]: return parse(q)
        else:
            f,t,m,l=struct.unpack("<BHHH",p[:7]); q=p[7:]
            if f&2 and t==tx[0]: return parse(q)
def res(o): return struct.unpack("<HH",o[2]) if 2 in o else None
def mask(k,v):
    if k in (0x2,): return v.hex()
    return f"len={len(v)}"
print("proxy",res(req(0,0,0xFF00,tlv(1,b"/dev/wwan0qmi0"))))
a=req(0,0,0x0022,tlv(1,b"\x01")); cid=a[1][1]; print("client",res(a))
prof=None
try:
    c=req(1,cid,0x0027,tlv(1,b"\0")+tlv(0x10,b"imstest")+tlv(0x11,b"\x02")+tlv(0x14,b"ims")+tlv(0x1f,b"\x01")+tlv(0x22,b"\x01"))
    print("create profile",res(c),c.get(1,b"").hex(),c.get(0xe0,b"").hex()); prof=c.get(1)
    q=req(1,cid,0x002B,tlv(1,prof)); print("profile flags",{hex(k):q[k].hex() for k in (0x11,0x14,0x1f,0x21,0x22,0x2e,0x33) if k in q})
    print("bind port",res(req(1,cid,0x0089,tlv(1,struct.pack("<H",int(sys.argv[1],16))))))
    print("ip family",res(req(1,cid,0x004D,tlv(1,b"\x06"))))
    extra=tlv(0x31,prof[1:2])
    st=req(1,cid,0x0020,extra+tlv(0x19,b"\x06")); print("start",res(st),{hex(k):v.hex() for k,v in st.items() if k in(0x10,0x11)})
    if res(st)==(0,0):
        g=req(1,cid,0x002D,tlv(0x10,struct.pack("<I",0x7FFFF))); print("settings",res(g),{hex(k):mask(k,v) for k,v in g.items()})
        for k in (0x22,):
            if k in g: print("pcscf-by-pco flag",g[k].hex())
        for k in (0x23,0x24,0x2e):
            if k in g: print(hex(k),"count",g[k][0],"bytes",len(g[k]))
        if 0x2e in g and g[0x2e][0]: 
            p=socket.inet_ntop(socket.AF_INET6,g[0x2e][1:17]); print("P-CSCF v6 prefix", ":".join(p.split(":")[:2])+":…")
        print("stop",res(req(1,cid,0x0021,tlv(1,st[1]))))
finally:
    if prof: print("delete profile",res(req(1,cid,0x0029,tlv(1,prof))))
    print("release",res(req(0,0,0x0023,tlv(1,bytes([1,cid])))))
