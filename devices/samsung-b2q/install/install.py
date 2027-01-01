#!/usr/bin/env python3
"""Install Cheip OS on the Flip3 from linux-zflip3's installer over the USB cable.

    install.py IMAGE BOOT_IMG [--yes-wipe]

Without --yes-wipe the phone only runs its checks. The cable's network card
must carry the address that installer gives it (02:00:00:b2:00:02): any other
gadget on 172.16.42.1 is refused.
"""
import base64, glob, hashlib, os, re, socket, subprocess, sys, time

PHONE, PORT, MAC = "172.16.42.1", 5556, "02:00:00:b2:00:02"
image, boot = sys.argv[1:3]
go = "--yes-wipe" in sys.argv


def cable():
    """The Flip3's own link: other phones can use the same addresses."""
    if sys.platform == "linux":
        names = [f.split("/")[4] for f in glob.glob("/sys/class/net/*/address") if open(f).read().strip() == MAC]
        if len(names) != 1:
            sys.exit(f"the Flip3's link ({MAC}) is not there: found {len(names)}")
        return names[0]
    out = subprocess.run(["ifconfig"], capture_output=True, text=True).stdout
    names = [b.split(":")[0] for b in re.split(r"\n(?=\S)", out) if MAC in b and "inet " in b]
    if len(names) != 1:
        sys.exit(f"the Flip3's link ({MAC}) is not there: found {len(names)}")
    return names[0]


def connect(port, link, timeout):
    s = socket.socket()
    if sys.platform == "linux":
        s.setsockopt(socket.SOL_SOCKET, socket.SO_BINDTODEVICE, link.encode())
    else:
        s.setsockopt(socket.IPPROTO_IP, 25, socket.if_nametoindex(link))  # macOS: IP_BOUND_IF
    s.settimeout(timeout)
    s.connect((PHONE, port))
    return s


def digest(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while b := f.read(1 << 22):
            h.update(b)
    return h.hexdigest()


def read_until(s, words, limit):
    buf, end = "", time.time() + limit
    s.settimeout(1)
    while time.time() < end:
        try:
            d = s.recv(4096)
        except TimeoutError:
            continue
        if not d:
            break
        t = re.sub(rb"\xff[\xfb-\xfe].", b"", d).decode(errors="replace")
        print(t, end="", flush=True)
        buf += t
        if any(w in buf for w in words):
            return buf
    sys.exit(f"\nno answer: waited for {words}")


def send(path, link):
    for _ in range(50):
        try:
            c = connect(PORT, link, 3)
            break
        except OSError:
            time.sleep(0.3)
    else:
        sys.exit("the phone does not take the stream")
    c.settimeout(60)
    n, t0 = 0, time.time()
    with open(path, "rb") as f:
        while b := f.read(1 << 20):
            c.sendall(b)
            n += len(b)
    c.shutdown(socket.SHUT_WR)
    c.close()
    print(f"\nsent {n} bytes in {time.time() - t0:.0f} s", flush=True)


link = cable()
sums = digest(image), os.path.getsize(image), digest(boot), os.path.getsize(boot)
script = base64.encodebytes(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "on-phone.sh"), "rb").read()).decode()
t = connect(23, link, 5)
time.sleep(1)
t.sendall(b"stty -echo; PS1=; cat > /tmp/i.b64 <<'EOB'\n")
for line in script.splitlines():
    t.sendall(line.encode() + b"\n")
t.sendall(b"EOB\nbase64 -d /tmp/i.b64 > /tmp/i.sh; echo loaded-$((40+2))\n")
read_until(t, ["loaded-42"], 15)
t.sendall(("sh /tmp/i.sh %s %d %s %d %s; echo finished-rc=$?\n" % (*sums, "--yes-wipe" if go else "")).encode())
if go:
    if "finished-rc=" in read_until(t, [">>> boot.img", "finished-rc="], 30):
        sys.exit("\nnothing was written")
    send(boot, link)
    if "finished-rc=" in read_until(t, [">>> image", "finished-rc="], 30):
        sys.exit("\nnothing was written")
    send(image, link)
out = read_until(t, ["finished-rc="], 600)
time.sleep(0.5)
sys.exit(0 if "finished-rc=0" in out else 1)
