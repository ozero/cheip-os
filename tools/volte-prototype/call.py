#!/usr/bin/env python3
"""Throwaway test: one call over IMS from Linux. Stages 2 and 3 of PLAN.md.

  call.py 117             dial, hang up a few seconds after the answer
  call.py 111 --callback  dial, hang up, wait for the call back, answer it
  call.py --wait SECONDS  only wait for a call
  --mic [dB]              answer a call and send the microphone for 20 s (default 0 dB), loudspeaker silent
  --talk                  both ways at once for 30 s: earpiece, and the microphone with automatic gain
  --ear                   earpiece instead of the loudspeaker
  --echo                  with --sound: also measure (never send) what the microphone hears of it
  --sound [dB]            play the far end on the loudspeaker for 12 s (default -12 dB)
  call.py --selftest

Only the numbers in ALLOWED are ever dialled, one per run. What the far end
says is counted (RTP packets), not kept.
"""
import re, secrets, select, socket, struct, subprocess, sys, time
import imsreg as r
from imsreg import say, raw, parse
import sound

ALLOWED = ("117", "111")        # time signal, the operator's line test
RTP = 50004
ICSI = "urn%3Aurn-7%3A3gpp-service.ims.icsi.mmtel"
ALLOW = "INVITE, ACK, CANCEL, BYE, PRACK, UPDATE, OPTIONS, NOTIFY"


def sdp_offer(local):
    return "\r\n".join([
        "v=0", f"o=- {int(time.time())} 1 IN IP6 {local}", "s=-", f"c=IN IP6 {local}", "t=0 0",
        f"m=audio {RTP} RTP/AVP 104 102 105 103", "b=AS:41", "b=RS:0", "b=RR:2500",
        "a=rtpmap:104 AMR-WB/16000/1", "a=fmtp:104 mode-change-capability=2;max-red=0",
        "a=rtpmap:102 AMR/8000/1", "a=fmtp:102 mode-change-capability=2;max-red=0",
        "a=rtpmap:105 telephone-event/16000", "a=fmtp:105 0-15",
        "a=rtpmap:103 telephone-event/8000", "a=fmtp:103 0-15",
        "a=ptime:20", "a=maxptime:240", "a=sendrecv", ""])


def audio(sdp):
    """{'pt': [...], 'map': {pt: codec}, 'fmtp': {pt: …}, 'attr': [...]} of the audio line"""
    m = re.search(r"(?m)^m=audio (\d+) \S+ ([\d ]+)", sdp)
    if not m:
        return None
    part = sdp[m.start():].split("\nm=")[0]
    return {"port": int(m[1]), "pt": m[2].split(),
            "map": dict(re.findall(r"a=rtpmap:(\d+) ([^\r\n]+)", part)),
            "fmtp": dict(re.findall(r"a=fmtp:(\d+) ([^\r\n]+)", part)),
            "attr": re.findall(r"a=([^\r\n]+)", part)}


def sdp_answer(local, offer):
    a = audio(offer)
    if not a:
        return None
    for want in ("AMR-WB/16000", "AMR/8000"):
        pt = next((p for p in a["pt"] if a["map"].get(p, "").upper().startswith(want)), None)
        if pt:
            break
    else:
        return None
    rate = want.split("/")[1]
    tel = next((p for p in a["pt"] if a["map"].get(p, "").lower() == f"telephone-event/{rate}"), None)
    l = ["v=0", f"o=- {int(time.time())} 1 IN IP6 {local}", "s=-", f"c=IN IP6 {local}", "t=0 0",
         f"m=audio {RTP} RTP/AVP {pt}" + (f" {tel}" if tel else ""), f"a=rtpmap:{pt} {a['map'][pt]}"]
    if pt in a["fmtp"]:
        l.append(f"a=fmtp:{pt} {a['fmtp'][pt]}")
    if tel:
        l += [f"a=rtpmap:{tel} {a['map'][tel]}", f"a=fmtp:{tel} 0-15"]
    if any(x.startswith("des:qos") for x in a["attr"]):     # RFC 3312: our side is ready
        l += ["a=curr:qos local sendrecv", "a=curr:qos remote sendrecv",
              "a=des:qos mandatory local sendrecv", "a=des:qos optional remote sendrecv"]
    return "\r\n".join(l + ["a=ptime:20", "a=maxptime:240", "a=sendrecv", ""])


def codecs(sdp):
    """{payload type: (codec, octet aligned)} for sound.Player"""
    a = audio(sdp) or {"map": {}}
    names = {"AMR/8000": sound.NB, "AMR-WB/16000": sound.WB}
    return {int(p): (names[m.strip().upper().removesuffix("/1")], "octet-align=1" in a["fmtp"].get(p, ""))
            for p, m in a["map"].items() if m.strip().upper().removesuffix("/1") in names}


def far_side(offer, ans):
    """where and how to send our voice: (address, port, payload type, codec, aligned, modes)"""
    a, pt = audio(offer), audio(ans)["pt"][0]
    part = offer[offer.index("m=audio"):]
    c = re.search(r"(?m)^c=IN IP6 ([0-9A-Fa-f:.]+)", part) or re.search(r"(?m)^c=IN IP6 ([0-9A-Fa-f:.]+)", offer)
    modes = re.search(r"mode-set=([\d,]+)", a["fmtp"].get(pt, ""))
    return (c[1], a["port"], int(pt), *codecs(offer)[int(pt)], tuple(map(int, modes[1].split(","))) if modes else ())


def uri(v):
    m = re.search(r"<([^>]+)>", v)
    return m[1] if m else v.split(";")[0].strip()


def tagged(v):
    m = re.search(r";\s*tag=([^;\s]+)", v.rpartition(">")[2] or v)
    return m and m[1]


def split_list(values):
    """a header that may hold several <uri> entries, on one line or many"""
    return [x for v in values for x in re.findall(r"<[^>]*>(?:;[^,]*)?", v)]


class Phone(r.Client):
    """What goes between registration and goodbye. out() and wait() are the wire."""
    play = None                                           # loudness in dB when the far end is to be heard
    player = None

    def listen(self, sdp):
        if self.play is not None:
            self.player = sound.Player(codecs(sdp), self.play, lambda rate: sound.Alsa(rate, "cheipsystem"))
        if self.echo:
            self.talker = sound.Talker(lambda b: None, 0, sound.NB, gain_db=0)

    mic = None                                            # gain in dB when we are to talk, or "auto"
    echo = False
    talker = None

    def speak(self, offer, ans):
        if self.mic is None:
            return
        ip6, port, pt, codec, aligned, modes = far_side(offer, ans)
        self.path(ip6)
        say(f"microphone on: {codec}, payload type {pt}, modes {modes or 'free'}")
        self.talker = sound.Talker(lambda b: self.rtp.sendto(b, (ip6, port)), pt, codec, aligned, modes,
                                   None if self.mic == "auto" else self.mic,
                                   far=self.player.speaking if self.player else lambda: False)

    def path(self, ip6):
        """voice goes over the ims connection, like the signalling"""
        if ip6 != self.p:
            r.ip("-6", "route", "replace", f"{ip6}/128", "dev", r.NETDEV)
            self.undo.insert(0, ("route", "del", f"{ip6}/128", "dev", r.NETDEV))

    def quiet(self):
        if self.talker:
            self.talker.close()
            say("microphone:", self.talker.report())
            self.talker = None
        if self.player:
            self.player.close()
            say("sound:", self.player.report())
            self.player = None

    def ready(self):
        self.ident = uri(split_list(self.reg.get("p-associated-uri", [f"<{self.impu}>"]))[0])
        route = split_list(self.reg.get("service-route", []))
        if not (route and self.p in route[0]):
            route.insert(0, f"<sip:[{self.p}]:{self.srv['port-s']};lr>")
        self.route = route
        self.seen = {}
        self.rtp = socket.socket(socket.AF_INET6, socket.SOCK_DGRAM)
        self.rtp.bind((self.local, RTP))
        self.heard = {}

    # the wire
    def out(self, msg, port=None):
        s = self.srv
        port = port or int(s["port-s"])
        src, spi = (PORT_US, int(s["spi-c"])) if port == int(s["port-c"]) else (r.PORT_UC, int(s["spi-s"]))
        u = struct.pack(">HHHH", src, port, 8 + len(msg), 0) + msg
        u = u[:6] + struct.pack(">H", r.checksum(self.local, self.p, u)) + u[8:]
        self.raw.sendto(self.esp.seal(spi, u), (self.p, 0))

    def wait(self, sec):
        """one SIP message as bytes, or None"""
        end = time.time() + sec
        while True:
            ready = select.select([self.raw, self.rtp], [], [], max(0, end - time.time()))[0]
            if not ready:
                return None
            if self.rtp in ready:
                b, _ = self.rtp.recvfrom(2048)
                if len(b) > 12:
                    k = b[1] & 127
                    n, size = self.heard.get(k, (0, 0))
                    self.heard[k] = n + 1, size + len(b)
                    if self.player:
                        self.player.feed(b)
                    if self.talker and k == self.talker.pt:
                        self.talker.wish(b[12] >> 4)
            if self.raw in ready:
                b, frm = self.raw.recvfrom(65535)
                o = self.esp.open(b) if frm[0] == self.p else None
                if o and o[2] == 17 and len(o[1]) > 12:
                    return o[1][8:]

    # messages
    def tell(self, msg, port=None, quiet=False):
        raw("sent", msg)
        if not quiet:
            say("->", msg.split(b"\r\n")[0].decode())
        self.out(msg, port)

    def common(self, method, target, frm, to, callid, cseq, route, branch=None):
        self_branch = branch or "z9hG4bK" + secrets.token_hex(8)
        l = [f"{method} {target} SIP/2.0", f"Via: SIP/2.0/UDP [{self.local}]:{PORT_US};branch={self_branch}",
             "Max-Forwards: 70"] + [f"Route: {x}" for x in route]
        l += [f"From: {frm}", f"To: {to}", f"Call-ID: {callid}", f"CSeq: {cseq} {method}"]
        if method not in ("ACK", "CANCEL"):
            l += ["Require: sec-agree", "Proxy-Require: sec-agree", f"Security-Verify: {self.verify}"]
            if self.pani:
                l.append(f"P-Access-Network-Info: {self.pani}")
        return l

    def contact(self):
        inst = f';+sip.instance="<urn:gsma:imei:{self.imei[:8]}-{self.imei[8:14]}-0>"' if self.imei else ""
        return f'Contact: <sip:{self.user}@[{self.local}]:{PORT_US}>{inst};+g.3gpp.icsi-ref="{ICSI}"'

    @staticmethod
    def finish(l, body=None):
        if body:
            l = l + ["Content-Type: application/sdp"]
        b = (body or "").encode()
        return "\r\n".join(l + [f"Content-Length: {len(b)}", "", ""]).encode() + b

    def respond(self, req, code, text, to_tag=None, extra=(), body=None):
        first, h = parse(req)
        to = h["to"][0]
        if code > 100 and not tagged(to):
            to += f";tag={to_tag or 'x' + secrets.token_hex(4)}"
        l = [f"SIP/2.0 {code} {text}"] + [f"Via: {v}" for v in h["via"]]
        if code > 100:
            l += [f"Record-Route: {v}" for v in h.get("record-route", [])]
        l += [f"From: {h['from'][0]}", f"To: {to}", f"Call-ID: {h['call-id'][0]}", f"CSeq: {h['cseq'][0]}", *extra]
        msg = self.finish(l, body)
        via = h["via"][0].split(",")[0]
        m = re.search(r"\]:(\d+)", via) or re.search(r"UDP\s+[^\s;\[]+:(\d+)", via)
        port = int(m[1]) if m else None
        self.seen[self.key(h)] = msg, port
        raw("sent", msg)
        say("->", f"{code} {text} to", h["cseq"][0].split()[1])
        self.out(msg, port)

    @staticmethod
    def key(h):
        return h["via"][0], h["cseq"][0]

    def get(self, sec):
        """next message that is new: ('resp', code, h, b) or ('req', method, h, b); None in time out"""
        end = time.time() + sec
        while time.time() < end:
            b = self.wait(end - time.time())
            if b is None or not b.strip():
                continue
            raw("received", b)
            first, h = parse(b)
            if first.startswith("SIP/2.0 "):
                say("<-", first, "to", h["cseq"][0].split()[1])
                return "resp", int(first[8:11]), h, b
            method = first.split(" ")[0]
            if method != "ACK" and self.key(h) in self.seen:
                self.out(*self.seen[self.key(h)])           # they asked again
                continue
            say("<- request", method)
            if method in ("OPTIONS", "NOTIFY", "UPDATE", "PRACK", "INFO", "MESSAGE"):
                offer = b.partition(b"\r\n\r\n")[2].decode("utf-8", "replace")
                ans = sdp_answer(self.local, offer) if method in ("UPDATE", "PRACK") and "m=audio" in offer else None
                code = (200, "OK") if method != "MESSAGE" else (488, "Not Acceptable Here")
                self.respond(b, *code, extra=[f"Allow: {ALLOW}"] + ([self.contact()] if ans else []), body=ans)
                return "done", method, h, b
            return "req", method, h, b
        return None

    def request(self, l, sec=20):
        """a request inside a dialog, sent again until answered; returns the final code"""
        msg, cseq = self.finish(l), next(x for x in l if x.startswith("CSeq: "))[6:]
        self.tell(msg)
        end, again, wait = time.time() + sec, time.time() + 2, 2
        while time.time() < end:
            e = self.get(min(again, end) - time.time())
            if e and e[0] == "resp" and e[2]["cseq"][0] == cseq and e[1] >= 200:
                return e[1]
            if time.time() >= again:
                self.tell(msg, quiet=True)
                wait *= 2
                again = time.time() + wait
        return None

    def media(self, sdp, what):
        a = audio(sdp)
        if a:
            say(f"   {what}:", ", ".join(a["map"].get(p, p) for p in a["pt"]),
                "|", a["fmtp"].get(a["pt"][0], ""), "|", "; ".join(x for x in a["attr"] if "qos" in x))

    def stay(self, sec, dlg):
        """in the call for a while. True when they hung up"""
        end = time.time() + sec
        while time.time() < end:
            e = self.get(end - time.time())
            if e and e[0] == "req" and e[1] == "BYE" and e[2]["call-id"][0] == dlg["callid"]:
                self.respond(e[3], 200, "OK")
                return True
            if e and e[0] == "resp" and e[1] == 200 and "INVITE" in e[2]["cseq"][0] and dlg.get("ack"):
                self.tell(dlg["ack"], quiet=True)
            if e and e[0] == "req" and e[1] not in ("ACK", "BYE"):
                self.respond(e[3], 486, "Busy Here")
        return False

    def bye(self, d):
        c = self.request(self.common("BYE", d["target"], d["from"], d["to"], d["callid"], d["cseq"], d["route"]))
        say("we hung up, answer:", c)

    # calling
    def dial(self, number, talk=5):
        assert number in ALLOWED, number
        ruri = f"sip:{number};phone-context={self.dom}@{self.dom};user=phone"
        frm, to = f"<{self.ident}>;tag={secrets.token_hex(5)}", f"<{ruri}>"
        callid, cseq = secrets.token_hex(12), 1
        branch = "z9hG4bK" + secrets.token_hex(8)
        l = self.common("INVITE", ruri, frm, to, callid, cseq, self.route, branch)
        l += [self.contact(), f"P-Preferred-Identity: <{self.ident}>",
              "P-Preferred-Service: urn:urn-7:3gpp-service.ims.icsi.mmtel",
              f'Accept-Contact: *;+g.3gpp.icsi-ref="{ICSI}"', f"Allow: {ALLOW}", "Supported: 100rel",
              "Accept: application/sdp"]
        inv = self.finish(l, sdp_offer(self.local))
        say(f"dialling {number} ({len(inv)} bytes)")
        self.tell(inv)
        end, again, gap, heard_back, cancelled, acked = time.time() + 35, time.time() + 2, 2, False, False, set()
        while time.time() < end:
            e = self.get(max(0.05, (end if heard_back else min(again, end)) - time.time()))
            if not heard_back and time.time() >= again:
                self.tell(inv, quiet=True)
                gap *= 2
                again = time.time() + gap
            if not e and time.time() >= end and heard_back and not cancelled:
                cancelled, end = True, time.time() + 10
                say("no answer, giving up")
                self.tell(self.finish(self.common("CANCEL", ruri, frm, to, callid, cseq, self.route, branch)))
            if not e or e[0] != "resp" or e[2]["call-id"][0] != callid:
                continue
            _, code, h, b = e
            if not h["cseq"][0].startswith("1 INVITE"):
                continue
            heard_back = True
            body = b.partition(b"\r\n\r\n")[2].decode("utf-8", "replace")
            for k in ("reason", "warning", "require", "p-early-media", "retry-after"):
                for v in h.get(k, []):
                    say(f"     {k}: {v[:200]}")
            if body and "m=audio" in body:
                self.media(body, "they offer")
            d = {"callid": callid, "from": frm, "to": h["to"][0], "target": uri(h.get("contact", [ruri])[0]),
                 "route": split_list(h.get("record-route", []))[::-1]}
            if 100 < code < 200 and "rseq" in h and "100rel" in h.get("require", [""])[0]:
                rs = h["rseq"][0], tagged(h["to"][0])
                if rs not in acked:
                    acked.add(rs)
                    cseq += 1
                    p = self.common("PRACK", d["target"], frm, d["to"], callid, cseq, d["route"])
                    self.tell(self.finish(p + [f"RAck: {h['rseq'][0]} {h['cseq'][0]}"]))
            elif code == 200:
                d["ack"] = self.finish(self.common("ACK", d["target"], frm, d["to"], callid, 1, d["route"]))
                self.tell(d["ack"])
                say("*** ANSWERED ***")
                self.listen(sdp_offer(self.local))        # they use the numbers of our offer
                t = time.time()
                theirs = self.stay(talk, d)
                self.quiet()
                say(f"connected {time.time() - t:.1f} s")
                d["cseq"] = cseq + 1
                say("they hung up") if theirs else self.bye(d)
                return True
            elif code >= 300:
                self.tell(self.finish(self.common("ACK", ruri, frm, h["to"][0], callid, 1, self.route, branch)))
                return False
        say("no final answer to the call")
        return False

    # being called
    def answer(self, sec, talk=5):
        say(f"waiting up to {sec} s for a call")
        end = time.time() + sec
        while time.time() < end:
            e = self.get(end - time.time())
            if not e or e[0] != "req":
                continue
            _, method, h, b = e
            if method != "INVITE":
                if method != "ACK":
                    self.respond(b, 481, "Call/Transaction Does Not Exist")
                continue
            offer = b.partition(b"\r\n\r\n")[2].decode("utf-8", "replace")
            say("*** INCOMING CALL ***  require:", ", ".join(h.get("require", ["-"])),
                "| supported:", ", ".join(h.get("supported", ["-"])))
            self.media(offer, "they offer")
            tag = secrets.token_hex(5)
            self.respond(b, 100, "Trying")
            ans = sdp_answer(self.local, offer) if offer.strip() else sdp_offer(self.local)
            if not ans:
                self.respond(b, 488, "Not Acceptable Here", tag)
                return False
            rel = "100rel" in ",".join(h.get("require", []) + h.get("supported", []))
            extra = [self.contact(), f"Allow: {ALLOW}"]
            self.respond(b, 180, "Ringing", tag, extra + (["Require: 100rel", "RSeq: 1"] if rel else []))
            ring, pracked = time.time() + (6 if rel else 2), not rel
            while time.time() < ring:                         # ring, and let them acknowledge it
                x = self.get(ring - time.time())
                if x and x[:2] == ("done", "PRACK"):
                    pracked, ring = True, min(ring, time.time() + 2)
                if x and x[:2] == ("req", "CANCEL"):
                    self.respond(x[3], 200, "OK", tag)
                    self.respond(b, 487, "Request Terminated", tag)
                    say("they gave up before we answered")
                    return False
            if not pracked:
                say("the ringing was not acknowledged; answering anyway")
            self.respond(b, 200, "OK", tag, extra, ans)
            ok, got, t = self.seen[self.key(h)], False, time.time()
            while time.time() < t + 12 and not got:           # 200 again until the ACK
                x = self.get(1.5)
                got = bool(x and x[:2] == ("req", "ACK"))
                if x and x[:2] == ("req", "BYE"):
                    self.respond(x[3], 200, "OK")
                    say("they hung up at once")
                    return True
                if not x:
                    self.out(*ok)
            say("*** WE ANSWERED ***" if got else "our answer was not acknowledged")
            d = {"callid": h["call-id"][0], "from": f"{h['to'][0]};tag={tag}", "to": h["from"][0], "cseq": 1,
                 "target": uri(h["contact"][0]), "route": split_list(h.get("record-route", []))}
            self.listen(ans)
            self.speak(offer, ans)
            theirs = self.stay(talk, d)
            self.quiet()
            say(f"connected {time.time() - t:.1f} s")
            say("they hung up") if theirs else self.bye(d)
            return got
        say("no call came")
        return False


PORT_US = r.PORT_US


def selftest():
    """both directions against a scripted network"""
    r.selftest()

    class Fake(Phone):
        def __init__(self, script):
            self.local, self.p, self.dom, self.impu = "2001:db8::1", "2001:db8::9", "ims.test", "sip:me@ims.test"
            self.imei, self.pani, self.user = "350000001234560", None, "u"
            self.srv = {"port-s": "6000", "port-c": "6001", "spi-s": "1", "spi-c": "2"}
            self.reg = {"p-associated-uri": ["<sip:+1@ims.test>, <tel:+1>"], "service-route": ["<sip:[2001:db8::9]:6000;lr>,<sip:s@x;lr>"]}
            self.verify, self.sent, self.queue, self.script = "v", [], [], script
            self.ready()
            self.heard = {}

        def ready(self):
            real, socket.socket = socket.socket, lambda *a: type("S", (), {"bind": lambda s, x: None})()
            try:
                super().ready()
            finally:
                socket.socket = real

        def out(self, msg, port=None):
            self.sent.append((msg.decode(), port))
            self.queue += self.script(msg.decode()) or []

        def wait(self, sec):
            if self.queue:
                return self.queue.pop(0).encode()
            time.sleep(min(sec, 0.05))

    def reply(req, code, extra="", body=""):
        _, h = parse(req.encode())
        to = h["to"][0] if tagged(h["to"][0]) else h["to"][0] + ";tag=net"
        return (f"SIP/2.0 {code} X\r\nVia: {h['via'][0]}\r\nFrom: {h['from'][0]}\r\nTo: {to}\r\nCall-ID: {h['call-id'][0]}\r\n"
                f"CSeq: {h['cseq'][0]}\r\n{extra}Content-Length: {len(body)}\r\n\r\n{body}")
    rr = "Record-Route: <sip:a;lr>, <sip:b;lr>\r\nContact: <sip:far@h>;x=1\r\n"

    def mo(req):
        m = req.split(" ")[0]
        if m == "INVITE":
            assert "Route: <sip:[2001:db8::9]:6000;lr>\r\nRoute: <sip:s@x;lr>" in req and "sip:117;phone" in req
            return [reply(req, 100), reply(req, 183, rr + "Require: 100rel\r\nRSeq: 7\r\n", sdp_offer("::1"))] * 2 + [reply(req, 200, rr)]
        if m == "PRACK":
            assert "RAck: 7 1 INVITE" in req and "Route: <sip:b;lr>\r\nRoute: <sip:a;lr>" in req and req.startswith("PRACK sip:far@h ")
        if m == "ACK":
            assert "CSeq: 1 ACK" in req and ";tag=net" in req
        return [reply(req, 200)] if m in ("PRACK", "BYE") else []
    f = Fake(mo)
    assert f.dial("117", 0.3)
    assert [x[0].split(" ")[0] for x in f.sent] == ["INVITE", "PRACK", "ACK", "BYE"], [x[0][:12] for x in f.sent]
    assert "CSeq: 3 BYE" in f.sent[-1][0]

    f = Fake(lambda q: [reply(q, 100), reply(q, 486)] if q.startswith("INVITE") else [])
    assert not f.dial("117") and f.sent[-1][0].startswith("ACK sip:117")
    try:
        f.dial("119")
        raise SystemExit("dialled a number it must not")
    except AssertionError:
        pass

    inv = ("INVITE sip:u@[2001:db8::1]:45062 SIP/2.0\r\nVia: SIP/2.0/UDP [2001:db8::9]:6000;branch=b1\r\nVia: SIP/2.0/UDP x;branch=b0\r\n"
           + rr + "From: <tel:+8190>;tag=far\r\nTo: <sip:+1@ims.test>\r\nCall-ID: c1\r\nCSeq: 5 INVITE\r\nSupported: 100rel\r\n\r\n"
           "v=0\r\nm=audio 4000 RTP/AVP 98 96\r\na=rtpmap:98 AMR-WB/16000\r\na=fmtp:98 octet-align=1\r\na=rtpmap:96 telephone-event/16000\r\n")
    mk = lambda m, n, b: (f"{m} sip:u@x SIP/2.0\r\nVia: SIP/2.0/UDP [2001:db8::9]:6000;branch={b}\r\nFrom: <tel:+8190>;tag=far\r\n"
                          f"To: <sip:+1@ims.test>;tag=z\r\nCall-ID: c1\r\nCSeq: {n} {m}\r\n\r\n")

    rang = []

    def mt(rsp):
        if rsp.startswith("SIP/2.0 180"):
            rang.append(1)
            if len(rang) > 1:
                return
            return [inv, mk("PRACK", 6, "b2")]               # the INVITE once more: must not ring twice
        if rsp.startswith("SIP/2.0 200") and "5 INVITE" in rsp:
            assert "octet-align=1" in rsp and "AVP 98 96" in rsp
            return [mk("ACK", 5, "b3"), mk("BYE", 7, "b4")]
    f = Fake(mt)
    f.queue = [inv]
    assert f.answer(5, 0.5)
    got = [re.sub(r"\r\n.*", "", x[0], flags=re.S) for x in f.sent]
    assert got == ["SIP/2.0 100 Trying", "SIP/2.0 180 Ringing", "SIP/2.0 180 Ringing", "SIP/2.0 200 OK", "SIP/2.0 200 OK", "SIP/2.0 200 OK"], got[:9]
    assert all(p == 6000 for _, p in f.sent)
    f = Fake(lambda x: [reply(x, 200)] if x.startswith("BYE") else [mk("ACK", 5, "b3")] if x.startswith("SIP/2.0 200") else [mk("PRACK", 6, "b2")] if "180" in x[:12] else [])
    f.queue = [inv]
    assert f.answer(5, 0.2) and f.sent[-1][0].startswith("BYE sip:far@h") and "Route: <sip:a;lr>\r\nRoute: <sip:b;lr>" in f.sent[-1][0]
    assert codecs(sdp_offer("::1")) == {104: ("AMR-WB", False), 102: ("AMR", False)}
    assert codecs(inv.partition("\r\n\r\n")[2]) == {98: ("AMR-WB", True)}
    assert codecs("") == {}

    offer = ("v=0\r\nc=IN IP6 2001:db8::5\r\nm=audio 4000 RTP/AVP 102 98\r\na=rtpmap:102 AMR/8000\r\na=fmtp:102 mode-set=0,2,4,7\r\n"
             "a=rtpmap:98 AMR-WB/16000/1\r\na=fmtp:98 octet-align=1; mode-set=0,1,2\r\n")
    assert far_side(offer, sdp_answer("::1", offer)) == ("2001:db8::5", 4000, 98, "AMR-WB", True, (0, 1, 2))
    nb = offer.split("a=rtpmap:98")[0]
    assert far_side(nb, sdp_answer("::1", nb)) == ("2001:db8::5", 4000, 102, "AMR", False, (0, 2, 4, 7))

    made, old = [], sound.Player                             # the sound starts at the answer and stops with the call

    class Spy:
        def __init__(self, c, gain, sink):
            made.append([c, gain, "open"])

        def close(self):
            made[-1][2] = "closed"
        report = lambda self: "spy"
    sound.Player = Spy
    f = Fake(mo)
    f.play = -12.0
    assert f.dial("117", 0.2) and made == [[codecs(sdp_offer("::1")), -12.0, "closed"]] and f.player is None
    f = Fake(mo)
    assert f.dial("117", 0.2) and len(made) == 1             # silent unless asked
    sound.Player = old
    print("call self-test ok")


def main():
    if "--selftest" in sys.argv:
        return selftest()
    number = next((a for a in sys.argv[1:] if a.isdigit() and "--wait" not in sys.argv), None)
    if number and number not in ALLOWED:
        raise SystemExit("not a number this test may dial")
    m = re.search(r"IMEI:\s*'(\d{14,15})", r.qmicli("--dms-get-ids"))
    pani = r.cell(r.qmicli("--nas-get-cell-location-info"))
    pdn = ch = None
    try:
        impi, dom, impu, ch = r.identity(r.apps(r.qmicli("--uim-get-card-status")))
        pdn = r.Pdn()
        pdn.up()
        p = Phone(pdn, impi, dom, impu, ch, m and m[1], pani)
        if not r.register(p):
            return
        p.ready()
        talk = 5
        if "--sound" in sys.argv:
            m = re.search(r"--sound (-\d+)", " ".join(sys.argv))
            p.play, talk = float(m[1]) if m else -12.0, 12
        if "--mic" in sys.argv:
            m = re.search(r"--mic (-?\d+)", " ".join(sys.argv))
            p.mic, p.undo, talk = float(m[1]) if m else 0.0, pdn.conf, 20
        if "--talk" in sys.argv:
            p.play, p.mic, p.undo, talk = -12.0, "auto", pdn.conf, 30
        p.echo = "--echo" in sys.argv
        ear = sound.Earpiece() if "--ear" in sys.argv or "--talk" in sys.argv else None
        try:
            if number:
                say("RESULT: call out", "worked" if p.dial(number, talk) else "failed")
            if "--callback" in sys.argv or "--wait" in sys.argv:
                sec = int(sys.argv[sys.argv.index("--wait") + 1]) if "--wait" in sys.argv else 60
                say("RESULT: call in", "worked" if p.answer(sec, talk) else "failed")
        finally:
            p.quiet()
            if ear:
                say("speaker and earpiece as before:", ear.close())
            say("voice packets received (payload type: packets, bytes):", p.heard)
            r.goodbye(p)
    finally:
        if pdn:
            pdn.down()
        if ch:
            ch.close()


if __name__ == "__main__":
    main()
