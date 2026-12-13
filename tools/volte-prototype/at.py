import os,sys,time,select
fd=os.open("/dev/wwan0at1",os.O_RDWR|os.O_NONBLOCK)
def at(c,t=4):
    os.write(fd,(c+"\r").encode()); b=b"";e=time.time()+t
    while time.time()<e:
        if select.select([fd],[],[],0.3)[0]:
            try: b+=os.read(fd,4096)
            except BlockingIOError: pass
            if b.rstrip().endswith(b"OK") or b"ERROR" in b: break
    print(">",c,"=>"," | ".join(x.strip() for x in b.decode("latin1").splitlines() if x.strip()),flush=True)
for c in sys.argv[1:]: at(c)
