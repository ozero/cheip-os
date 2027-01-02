use crate::crypto::{digest_md5, random_hex, random_u32, AkaAnswer, Esp};
use crate::log_info;
use crate::sip::{
    choose_security_server, clean_dial_number, extract_caller_number, extract_codecs,
    extract_media_target, extract_register_expires, extract_tag, extract_uri, extract_via_port,
    is_emergency, parse_params, sdp_answer, sdp_offer, split_uri_list, Codec, MediaTarget,
    SecServer, SipMessage, ALLOW_METHODS, ICSI_MMTEL, SMSIP_TAG,
};
use crate::sms::{encode_mo_rp_data, encode_rp_ack, encode_rp_error, parse_rp_from_network, IncomingSms, RpEvent};
use base64::Engine as _;
use std::collections::{HashMap, HashSet};
use std::net::Ipv6Addr;

pub const PORT_UC: u16 = 45061;
pub const PORT_US: u16 = 45062;
pub const RTP_PORT: u16 = 50004;

/// A REGISTER refresh that times out (e.g. while waking from sleep) is
/// retried on the same IMS PDN before the session tears it down.
const REFRESH_RETRY_DELAYS: [f64; 2] = [5.0, 15.0];

pub trait SimAuth {
    fn aka(&mut self, rand: &[u8], autn: &[u8]) -> Result<AkaAnswer, String>;
}

pub trait Wire {
    fn send_plain(&mut self, msg: &[u8]);
    fn send_esp(&mut self, dst_port: u16, msg: &[u8]);
    fn set_esp(&mut self, esp: Esp, srv: SecServer);
}

#[derive(Clone, Debug)]
pub struct ImsConfig {
    pub local_ip: Ipv6Addr,
    pub pcscf: Ipv6Addr,
    pub impi: String,
    pub domain: String,
    pub impu: String,
    pub imei: Option<String>,
    pub pani: Option<String>,
    pub smsc: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallPhase {
    Dialing,
    RingingIn,
    Active,
}

impl CallPhase {
    pub fn as_str(&self) -> &'static str {
        match self {
            CallPhase::Dialing => "dialing",
            CallPhase::RingingIn => "ringing-in",
            CallPhase::Active => "active",
        }
    }
}

#[derive(Clone, Debug)]
pub struct CallSnapshot {
    pub id: String,
    pub number: String,
    pub incoming: bool,
    pub state: CallPhase,
}

#[derive(Clone, Debug)]
pub enum EngineEvent {
    Registered { expires_secs: u64 },
    RegistrationFailed { reason: String },
    IncomingCall { id: String, number: String },
    EarlyMedia { codecs: HashMap<u8, (Codec, bool)> },
    CallConnected { id: String, target: Option<MediaTarget>, codecs: HashMap<u8, (Codec, bool)> },
    CallEnded { id: String, reason: String },
    SmsReceived(IncomingSms),
    SmsSent { rp_mr: u8, ok: bool, cause: Option<u8> },
}

#[derive(Clone)]
struct PendingTx {
    msg: Vec<u8>,
    protected: bool,
    dst_port: u16,
    next_send: f64,
    gap: f64,
    deadline: f64,
}

#[derive(Clone)]
struct SavedAuth {
    realm: String,
    nonce: String,
    opaque: Option<String>,
    qop: Option<String>,
    res: Vec<u8>,
}

impl SavedAuth {
    fn build(&self, impi: &str, uri: &str) -> String {
        let cn = random_hex(8);
        let resp = digest_md5(
            impi,
            &self.realm,
            &self.res,
            uri,
            &self.nonce,
            self.qop.as_deref(),
            &cn,
            "REGISTER",
        );
        let mut s = format!(
            "nonce=\"{}\", algorithm=AKAv1-MD5, response=\"{resp}\"",
            self.nonce
        );
        if let Some(op) = &self.opaque {
            s.push_str(&format!(", opaque=\"{op}\""));
        }
        if self.qop.is_some() {
            s.push_str(&format!(", qop=auth, nc=00000001, cnonce=\"{cn}\""));
        }
        s
    }
}

#[derive(Clone, PartialEq, Eq)]
enum RegPhase {
    Idle,
    InitialSent,
    AuthSent,
    Registered,
    Refreshing,
    Deregistering,
}

struct ActiveCall {
    id: String,
    number: String,
    incoming: bool,
    phase: CallPhase,
    call_id: String,
    from: String,
    to: String,
    target_uri: String,
    route: Vec<String>,
    cseq: u32,
    branch: String,
    // Incoming INVITE context (kept until answered/cancelled/rejected)
    invite_msg: Option<SipMessage>,
    local_tag: String,
    offer_sdp: String,
    answer_sdp: String,
    remote_sdp: String,
    // Retransmissions
    invite_tx: Option<PendingTx>,
    ok200_msg: Option<(Vec<u8>, u16)>,
    ok200_next: f64,
    ok200_deadline: f64,
    ack_msg: Option<Vec<u8>>,
    rseq_acked: HashSet<(String, Option<String>)>,
    media_started: bool,
    early_media: bool,
}

pub struct ImsEngine {
    cfg: ImsConfig,
    uri: String,
    user: String,
    reg_call_id: String,
    reg_tag: String,
    reg_cseq: u32,
    spi_c: u32,
    spi_s: u32,
    srv: Option<SecServer>,
    verify: Option<String>,
    saved_auth: Option<SavedAuth>,
    resynced: bool,
    reg_phase: RegPhase,
    reg_tx: Option<PendingTx>,
    expires_secs: u64,
    expires_at: f64,
    refresh_at: f64,
    refresh_retries: u8,
    refresh_retry_at: Option<f64>,
    ident: String,
    service_route: Vec<String>,
    // Deduplication cache for incoming requests: (via0, cseq) -> (response bytes, dst_port)
    seen: HashMap<(String, String), (Vec<u8>, u16)>,
    next_call_seq: u32,
    next_rp_mr: u8,
    next_tp_mr: u8,
    // Pending MO-SMS RP-MR -> (deadline, sip_call_id)
    pending_sms: HashMap<u8, (f64, String)>,
    call: Option<ActiveCall>,
    events: Vec<EngineEvent>,
}

impl ImsEngine {
    pub fn new(cfg: ImsConfig) -> Self {
        let uri = format!("sip:{}", cfg.domain);
        let ident = cfg.impu.clone();
        let spi_c = (random_u32() % 0x7FFF_EFFF) + 0x1000;
        let spi_s = (random_u32() % 0x7FFF_EFFF) + 0x1000;
        Self {
            cfg,
            uri,
            user: random_hex(8),
            reg_call_id: random_hex(12),
            reg_tag: random_hex(5),
            reg_cseq: 0,
            spi_c,
            spi_s,
            srv: None,
            verify: None,
            saved_auth: None,
            resynced: false,
            reg_phase: RegPhase::Idle,
            reg_tx: None,
            expires_secs: 0,
            expires_at: 0.0,
            refresh_at: 0.0,
            refresh_retries: 0,
            refresh_retry_at: None,
            ident,
            service_route: Vec::new(),
            seen: HashMap::new(),
            next_call_seq: 0,
            next_rp_mr: 1,
            next_tp_mr: 1,
            pending_sms: HashMap::new(),
            call: None,
            events: Vec::new(),
        }
    }

    pub fn is_registered(&self) -> bool {
        matches!(self.reg_phase, RegPhase::Registered | RegPhase::Refreshing)
    }

    /// True whenever the phone must stay awake (registering, refreshing, or in any call phase).
    pub fn needs_wake_lock(&self) -> bool {
        self.call.is_some()
            || !self.pending_sms.is_empty()
            || matches!(
                self.reg_phase,
                RegPhase::InitialSent | RegPhase::AuthSent | RegPhase::Refreshing | RegPhase::Deregistering
            )
    }

    pub fn call_snapshot(&self) -> Option<CallSnapshot> {
        self.call.as_ref().map(|c| CallSnapshot {
            id: c.id.clone(),
            number: c.number.clone(),
            incoming: c.incoming,
            state: c.phase.clone(),
        })
    }

    pub fn drain_events(&mut self) -> Vec<EngineEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn set_pani(&mut self, pani: Option<String>) {
        self.cfg.pani = pani;
    }

    pub fn start_register(&mut self, wire: &mut dyn Wire, now: f64) {
        self.resynced = false;
        self.refresh_retry_at = None;
        self.reg_phase = RegPhase::InitialSent;
        let msg = self.build_register(None, 600000, 5060, None);
        self.send_reg_tx(wire, msg, false, 5060, now);
    }

    pub fn start_refresh(&mut self, wire: &mut dyn Wire, now: f64) {
        let Some(srv) = self.srv.clone() else {
            self.start_register(wire, now);
            return;
        };
        // Offer fresh SPIs in case the P-CSCF challenges with 401 and rolls keys
        self.spi_c = (random_u32() % 0x7FFF_EFFF) + 0x1000;
        self.spi_s = (random_u32() % 0x7FFF_EFFF) + 0x1000;
        let auth = self.saved_auth.as_ref().map(|a| a.build(&self.cfg.impi, &self.uri));
        let verify = self.verify.clone();
        self.resynced = false;
        self.reg_phase = RegPhase::Refreshing;
        let msg = self.build_register(auth.as_deref(), 600000, PORT_US, verify.as_deref());
        log_info!("-> REGISTER {} refresh (inside ESP)", self.reg_cseq);
        self.send_reg_tx(wire, msg, true, srv.port_s, now);
    }

    pub fn deregister(&mut self, wire: &mut dyn Wire, now: f64) {
        let (Some(srv), Some(auth), Some(verify)) = (self.srv.clone(), self.saved_auth.clone(), self.verify.clone()) else {
            return;
        };
        self.refresh_retry_at = None;
        self.reg_phase = RegPhase::Deregistering;
        let a = auth.build(&self.cfg.impi, &self.uri);
        let msg = self.build_register(Some(&a), 0, PORT_US, Some(&verify));
        log_info!("-> REGISTER {} deregister", self.reg_cseq);
        self.send_reg_tx(wire, msg, true, srv.port_s, now);
    }

    fn send_reg_tx(&mut self, wire: &mut dyn Wire, msg: Vec<u8>, protected: bool, dst_port: u16, now: f64) {
        if protected {
            wire.send_esp(dst_port, &msg);
        } else {
            wire.send_plain(&msg);
        }
        self.reg_tx = Some(PendingTx {
            msg,
            protected,
            dst_port,
            next_send: now + 2.0,
            gap: 2.0,
            deadline: now + 20.0,
        });
    }

    fn build_register(&mut self, auth: Option<&str>, expires: u32, port: u16, verify: Option<&str>) -> Vec<u8> {
        self.reg_cseq += 1;
        let branch = format!("z9hG4bK{}", random_hex(8));
        let sec = format!(
            "ipsec-3gpp; alg=hmac-sha-1-96; ealg=aes-cbc; spi-c={}; spi-s={}; port-c={PORT_UC}; port-s={PORT_US}, \
             ipsec-3gpp; alg=hmac-sha-1-96; ealg=null; spi-c={}; spi-s={}; port-c={PORT_UC}; port-s={PORT_US}",
            self.spi_c, self.spi_s, self.spi_c, self.spi_s
        );
        let mut feat = String::new();
        if let Some(imei) = &self.cfg.imei {
            if imei.len() >= 14 {
                feat.push_str(&format!(";+sip.instance=\"<urn:gsma:imei:{}-{}-0>\"", &imei[..8], &imei[8..14]));
            }
        }
        feat.push_str(&format!(";+g.3gpp.icsi-ref=\"{ICSI_MMTEL}\";{SMSIP_TAG}"));
        let auth_hdr = format!(
            "Digest username=\"{}\", realm=\"{}\", uri=\"{}\", {}",
            self.cfg.impi,
            self.cfg.domain,
            self.uri,
            auth.unwrap_or("nonce=\"\", response=\"\"")
        );
        let mut l = vec![
            format!("REGISTER {} SIP/2.0", self.uri),
            format!("Via: SIP/2.0/UDP [{}]:{port};branch={branch}", self.cfg.local_ip),
            "Max-Forwards: 70".into(),
            format!("From: <{}>;tag={}", self.cfg.impu, self.reg_tag),
            format!("To: <{}>", self.cfg.impu),
            format!("Call-ID: {}", self.reg_call_id),
            format!("CSeq: {} REGISTER", self.reg_cseq),
            format!("Contact: <sip:{}@[{}]:{port}>{feat};expires={expires}", self.user, self.cfg.local_ip),
            format!("Authorization: {auth_hdr}"),
            "Require: sec-agree".into(),
            "Proxy-Require: sec-agree".into(),
            "Supported: path, sec-agree".into(),
            format!("Security-Client: {sec}"),
        ];
        if let Some(v) = verify {
            l.push(format!("Security-Verify: {v}"));
        }
        if let Some(p) = &self.cfg.pani {
            l.push(format!("P-Access-Network-Info: {p}"));
        }
        l.push(format!("Expires: {expires}"));
        l.push("Content-Length: 0".into());
        l.push(String::new());
        l.push(String::new());
        l.join("\r\n").into_bytes()
    }

    pub fn dial(&mut self, raw_number: &str, wire: &mut dyn Wire, now: f64) -> Result<String, &'static str> {
        if is_emergency(raw_number) {
            return Err("emergency_unsupported");
        }
        let number = clean_dial_number(raw_number);
        if number.is_empty() {
            return Err("invalid_number");
        }
        if !self.is_registered() {
            return Err("not_registered");
        }
        if self.call.is_some() {
            return Err("busy");
        }
        let Some(srv) = self.srv.clone() else {
            return Err("not_registered");
        };

        self.next_call_seq += 1;
        let id = format!("ims:{}", self.next_call_seq);
        let ruri = format!("sip:{number};phone-context={}@{};user=phone", self.cfg.domain, self.cfg.domain);
        let local_tag = random_hex(5);
        let frm = format!("<{}>;tag={local_tag}", self.ident);
        let to = format!("<{ruri}>");
        let call_id = random_hex(12);
        let branch = format!("z9hG4bK{}", random_hex(8));
        let offer = sdp_offer(self.cfg.local_ip, RTP_PORT, now as u64 + 1);

        let mut l = self.common_headers("INVITE", &ruri, &frm, &to, &call_id, 1, &self.service_route, Some(&branch));
        l.push(self.contact_header());
        l.push(format!("P-Preferred-Identity: <{}>", self.ident));
        l.push("P-Preferred-Service: urn:urn-7:3gpp-service.ims.icsi.mmtel".into());
        l.push(format!("Accept-Contact: *;+g.3gpp.icsi-ref=\"{ICSI_MMTEL}\""));
        l.push(format!("Allow: {ALLOW_METHODS}"));
        l.push("Supported: 100rel".into());
        l.push("Accept: application/sdp".into());
        let inv = finish_sip(l, Some(&offer));

        log_info!("-> INVITE (outgoing call {id})");
        wire.send_esp(srv.port_s, &inv);

        self.call = Some(ActiveCall {
            id: id.clone(),
            number,
            incoming: false,
            phase: CallPhase::Dialing,
            call_id,
            from: frm,
            to,
            target_uri: ruri,
            route: self.service_route.clone(),
            cseq: 1,
            branch,
            invite_msg: None,
            local_tag,
            offer_sdp: offer,
            answer_sdp: String::new(),
            remote_sdp: String::new(),
            invite_tx: Some(PendingTx {
                msg: inv,
                protected: true,
                dst_port: srv.port_s,
                next_send: now + 2.0,
                gap: 2.0,
                deadline: now + 35.0,
            }),
            ok200_msg: None,
            ok200_next: 0.0,
            ok200_deadline: 0.0,
            ack_msg: None,
            rseq_acked: HashSet::new(),
            media_started: false,
            early_media: false,
        });
        Ok(id)
    }

    pub fn answer(&mut self, id: &str, wire: &mut dyn Wire, now: f64) -> Result<(), &'static str> {
        let Some(c) = self.call.as_mut() else { return Err("no_call") };
        if c.id != id || c.phase != CallPhase::RingingIn {
            return Err("invalid_state");
        }
        let inv = c.invite_msg.clone().ok_or("invalid_state")?;
        let tag = c.local_tag.clone();
        let ans = c.answer_sdp.clone();
        let offer = c.offer_sdp.clone();
        let extra = vec![self.contact_header(), format!("Allow: {ALLOW_METHODS}")];
        let (msg, port) = self.build_response(&inv, 200, "OK", Some(&tag), &extra, Some(&ans));
        log_info!("-> 200 OK (answering call {id})");
        wire.send_esp(port, &msg);

        let c = self.call.as_mut().unwrap();
        c.phase = CallPhase::Active;
        c.ok200_msg = Some((msg, port));
        c.ok200_next = now + 1.5;
        c.ok200_deadline = now + 15.0;
        c.media_started = true;

        let codecs = extract_codecs(&ans);
        let target = extract_media_target(&offer, &ans);
        self.events.push(EngineEvent::CallConnected {
            id: id.to_string(),
            target,
            codecs,
        });
        Ok(())
    }

    pub fn hangup(&mut self, id: Option<&str>, wire: &mut dyn Wire) -> bool {
        let Some(c) = self.call.take() else { return false };
        if let Some(want) = id {
            if !want.is_empty() && c.id != want {
                self.call = Some(c);
                return false;
            }
        }
        let Some(srv) = self.srv.clone() else { return true };
        match c.phase {
            CallPhase::RingingIn => {
                if let Some(inv) = &c.invite_msg {
                    let (msg, port) = self.build_response(inv, 486, "Busy Here", Some(&c.local_tag), &[], None);
                    log_info!("-> 486 Busy Here (rejecting {})", c.id);
                    wire.send_esp(port, &msg);
                }
            }
            CallPhase::Dialing => {
                let l = self.common_headers(
                    "CANCEL",
                    &c.target_uri,
                    &c.from,
                    &c.to,
                    &c.call_id,
                    1,
                    &self.service_route,
                    Some(&c.branch),
                );
                let msg = finish_sip(l, None);
                log_info!("-> CANCEL ({})", c.id);
                wire.send_esp(srv.port_s, &msg);
            }
            CallPhase::Active => {
                let cseq = c.cseq + 1;
                let l = self.common_headers("BYE", &c.target_uri, &c.from, &c.to, &c.call_id, cseq, &c.route, None);
                let msg = finish_sip(l, None);
                log_info!("-> BYE ({})", c.id);
                wire.send_esp(srv.port_s, &msg);
            }
        }
        self.events.push(EngineEvent::CallEnded { id: c.id, reason: "local_hangup".into() });
        true
    }

    pub fn tick(&mut self, wire: &mut dyn Wire, now: f64) {
        // 1. Registration retransmit / timeout / refresh retry
        if let Some(tx) = self.reg_tx.clone() {
            if now >= tx.deadline {
                self.reg_tx = None;
                let was_dereg = self.reg_phase == RegPhase::Deregistering;
                if self.reg_phase == RegPhase::Refreshing
                    && self.refresh_retries < REFRESH_RETRY_DELAYS.len() as u8
                {
                    let delay = REFRESH_RETRY_DELAYS[self.refresh_retries as usize];
                    self.refresh_retries += 1;
                    self.refresh_retry_at = Some(now + delay);
                    log_info!("<- REGISTER refresh timed out, retrying in {delay:.0} s");
                } else {
                    self.reg_phase = RegPhase::Idle;
                    if !was_dereg {
                        log_info!("<- REGISTER timed out");
                        self.events.push(EngineEvent::RegistrationFailed { reason: "timeout".into() });
                    }
                }
            } else if now >= tx.next_send {
                if tx.protected {
                    wire.send_esp(tx.dst_port, &tx.msg);
                } else {
                    wire.send_plain(&tx.msg);
                }
                if let Some(t) = self.reg_tx.as_mut() {
                    t.gap = (t.gap * 2.0).min(8.0);
                    t.next_send = now + t.gap;
                }
            }
        } else if self.reg_phase == RegPhase::Refreshing {
            if let Some(at) = self.refresh_retry_at {
                if now >= at {
                    self.refresh_retry_at = None;
                    self.start_refresh(wire, now);
                }
            }
        } else if self.reg_phase == RegPhase::Registered && self.call.is_none() && now >= self.refresh_at {
            self.start_refresh(wire, now);
        }

        // 2. Outgoing INVITE retransmit / ring timeout
        let mut cancel_timeout = false;
        if let Some(c) = self.call.as_mut() {
            if let Some(tx) = c.invite_tx.as_mut() {
                if now >= tx.deadline {
                    cancel_timeout = true;
                } else if now >= tx.next_send {
                    wire.send_esp(tx.dst_port, &tx.msg);
                    tx.gap = (tx.gap * 2.0).min(8.0);
                    tx.next_send = now + tx.gap;
                }
            }
            if let Some((ref msg, port)) = c.ok200_msg {
                if now >= c.ok200_deadline {
                    c.ok200_msg = None;
                } else if now >= c.ok200_next {
                    wire.send_esp(port, msg);
                    c.ok200_next = now + 1.5;
                }
            }
        }
        if cancel_timeout {
            self.hangup(None, wire);
        }

        // 3. Expire pending MO-SMS RP-ACK waits
        let expired: Vec<u8> = self
            .pending_sms
            .iter()
            .filter(|(_, (deadline, _))| now >= *deadline)
            .map(|(mr, _)| *mr)
            .collect();
        for mr in expired {
            self.pending_sms.remove(&mr);
            log_info!("SMS MO rp_mr={mr} timed out waiting for RP-ACK");
            self.events.push(EngineEvent::SmsSent { rp_mr: mr, ok: false, cause: None });
        }
    }

    pub fn on_sip_packet(
        &mut self,
        raw: &[u8],
        protected: bool,
        sim: &mut dyn SimAuth,
        wire: &mut dyn Wire,
        now: f64,
    ) {
        let Some(msg) = SipMessage::parse(raw) else { return };
        if msg.is_response() {
            self.handle_response(msg, protected, sim, wire, now);
        } else {
            self.handle_request(msg, wire, now);
        }
    }

    pub fn send_sms(
        &mut self,
        number: &str,
        text: &str,
        smsc_override: Option<&str>,
        wire: &mut dyn Wire,
        now: f64,
    ) -> Result<u8, &'static str> {
        if !self.is_registered() {
            return Err("not_registered");
        }
        let Some(srv) = self.srv.clone() else {
            return Err("not_registered");
        };
        let smsc = smsc_override
            .filter(|s| !s.is_empty())
            .or(self.cfg.smsc.as_deref())
            .unwrap_or("");
        let rp_mr = self.next_rp_mr;
        self.next_rp_mr = self.next_rp_mr.wrapping_add(1).max(1);
        let tp_mr = self.next_tp_mr;
        self.next_tp_mr = self.next_tp_mr.wrapping_add(1).max(1);

        let body = encode_mo_rp_data(rp_mr, tp_mr, smsc, number, text)?;
        let ruri = if !smsc.is_empty() {
            format!("sip:{smsc}@{};user=phone", self.cfg.domain)
        } else {
            format!("sip:{}", self.cfg.domain)
        };
        let frm = format!("<{}>;tag={}", self.ident, random_hex(5));
        let to = format!("<{ruri}>");
        let call_id = random_hex(12);
        let mut l = self.common_headers("MESSAGE", &ruri, &frm, &to, &call_id, 1, &self.service_route, None);
        l.push(format!("P-Preferred-Identity: <{}>", self.ident));
        l.push("Request-Disposition: no-fork".into());
        l.push("Content-Transfer-Encoding: binary".into());
        let pkt = finish_sip_bytes(l, Some("application/vnd.3gpp.sms"), &body);
        log_info!(
            "-> MESSAGE (SMS MO rp_mr={rp_mr} bytes={} smsc_set={})",
            body.len(),
            !smsc.is_empty()
        );
        wire.send_esp(srv.port_s, &pkt);
        self.pending_sms.insert(rp_mr, (now + 30.0, call_id));
        Ok(rp_mr)
    }

    fn handle_sms_message(&mut self, msg: &SipMessage, wire: &mut dyn Wire) {
        let ct = msg.first_header("content-type").unwrap_or("").to_ascii_lowercase();
        if !ct.contains("application/vnd.3gpp.sms") {
            let (resp, port) = self.build_response(msg, 415, "Unsupported Media Type", None, &[], None);
            wire.send_esp(port, &resp);
            return;
        }
        let parsed = parse_rp_from_network(&msg.raw_body);
        let (resp, port) = self.build_response(msg, 200, "OK", None, &[format!("Allow: {ALLOW_METHODS}")], None);
        wire.send_esp(port, &resp);

        match parsed {
            Some(RpEvent::Deliver(in_sms)) => {
                log_info!(
                    "<- SMS MT rp_mr={} raw_len={} smsc_set={} chars={}",
                    in_sms.rp_mr,
                    msg.raw_body.len(),
                    !in_sms.smsc.is_empty(),
                    in_sms.text.chars().count()
                );
                if self.cfg.smsc.is_none() && !in_sms.smsc.is_empty() {
                    self.cfg.smsc = Some(in_sms.smsc.clone());
                }
                if let Some(srv) = self.srv.clone() {
                    let ruri = msg
                        .first_header("p-asserted-identity")
                        .or_else(|| msg.first_header("from"))
                        .map(extract_uri)
                        .unwrap_or_else(|| format!("sip:{}", self.cfg.domain));
                    let frm = format!("<{}>;tag={}", self.ident, random_hex(5));
                    let to = format!("<{ruri}>");
                    let call_id = random_hex(12);
                    let mut l = self.common_headers("MESSAGE", &ruri, &frm, &to, &call_id, 1, &self.service_route, None);
                    l.push(format!("P-Preferred-Identity: <{}>", self.ident));
                    if let Some(in_cid) = msg.first_header("call-id") {
                        l.push(format!("In-Reply-To: {in_cid}"));
                    }
                    l.push("Request-Disposition: no-fork".into());
                    l.push("Content-Transfer-Encoding: binary".into());
                    let ack = encode_rp_ack(in_sms.rp_mr);
                    let pkt = finish_sip_bytes(l, Some("application/vnd.3gpp.sms"), &ack);
                    log_info!("-> MESSAGE (SMS RP-ACK rp_mr={})", in_sms.rp_mr);
                    wire.send_esp(srv.port_s, &pkt);
                }
                self.events.push(EngineEvent::SmsReceived(in_sms));
            }
            Some(RpEvent::Ack { rp_mr }) => {
                self.pending_sms.remove(&rp_mr);
                log_info!("<- SMS RP-ACK rp_mr={rp_mr}");
                self.events.push(EngineEvent::SmsSent { rp_mr, ok: true, cause: None });
            }
            Some(RpEvent::Error { rp_mr, cause }) => {
                self.pending_sms.remove(&rp_mr);
                log_info!("<- SMS RP-ERROR rp_mr={rp_mr} cause={cause}");
                self.events.push(EngineEvent::SmsSent { rp_mr, ok: false, cause: Some(cause) });
            }
            None => {
                log_info!("<- SMS MESSAGE unrecognized RPDU (len={})", msg.raw_body.len());
                if let (Some(srv), Some(&rp_mr)) = (self.srv.clone(), msg.raw_body.get(1)) {
                    let ruri = msg
                        .first_header("p-asserted-identity")
                        .or_else(|| msg.first_header("from"))
                        .map(extract_uri)
                        .unwrap_or_else(|| format!("sip:{}", self.cfg.domain));
                    let frm = format!("<{}>;tag={}", self.ident, random_hex(5));
                    let to = format!("<{ruri}>");
                    let call_id = random_hex(12);
                    let mut l = self.common_headers("MESSAGE", &ruri, &frm, &to, &call_id, 1, &self.service_route, None);
                    l.push("Content-Transfer-Encoding: binary".into());
                    let err = encode_rp_error(rp_mr, 95); // semantically incorrect message
                    let pkt = finish_sip_bytes(l, Some("application/vnd.3gpp.sms"), &err);
                    wire.send_esp(srv.port_s, &pkt);
                }
            }
        }
    }

    fn handle_response(
        &mut self,
        msg: SipMessage,
        _protected: bool,
        sim: &mut dyn SimAuth,
        wire: &mut dyn Wire,
        now: f64,
    ) {
        let Some(code) = msg.status_code() else { return };
        let method = msg.cseq_method().unwrap_or("");
        log_info!("<- SIP {code} ({method})");

        if method == "REGISTER" {
            self.handle_register_response(code, &msg, sim, wire, now);
            return;
        }
        if method == "INVITE" {
            self.handle_invite_response(code, &msg, wire);
            return;
        }
        if method == "MESSAGE" && code >= 300 {
            if let Some(cid) = msg.first_header("call-id") {
                if let Some((&mr, _)) = self.pending_sms.iter().find(|(_, (_, c))| c == cid) {
                    self.pending_sms.remove(&mr);
                    log_info!("SMS MO rp_mr={mr} rejected with SIP {code}");
                    self.events.push(EngineEvent::SmsSent { rp_mr: mr, ok: false, cause: None });
                }
            }
        }
    }

    fn handle_register_response(
        &mut self,
        code: u16,
        msg: &SipMessage,
        sim: &mut dyn SimAuth,
        wire: &mut dyn Wire,
        now: f64,
    ) {
        if code < 200 {
            return;
        }
        if msg.cseq_num() != Some(self.reg_cseq) {
            return;
        }
        self.reg_tx = None;

        if self.reg_phase == RegPhase::Deregistering {
            self.reg_phase = RegPhase::Idle;
            log_info!("deregistered (SIP {code})");
            return;
        }

        if code == 401 {
            let Some(www) = msg.first_header("www-authenticate") else {
                self.fail_reg("401 without WWW-Authenticate");
                return;
            };
            let ch = parse_params(www);
            let alg = ch.get("algorithm").map(|s| s.to_ascii_uppercase()).unwrap_or_default();
            let Some(nonce_b64) = ch.get("nonce") else {
                self.fail_reg("401 without nonce");
                return;
            };
            let Ok(nonce_raw) = base64::engine::general_purpose::STANDARD.decode(nonce_b64) else {
                self.fail_reg("401 invalid base64 nonce");
                return;
            };
            if !alg.starts_with("AKAV1") || nonce_raw.len() < 32 {
                self.fail_reg("unsupported AKA algorithm");
                return;
            }
            let realm = ch.get("realm").cloned().unwrap_or_else(|| self.cfg.domain.clone());
            match sim.aka(&nonce_raw[..16], &nonce_raw[16..32]) {
                Ok(AkaAnswer::Sync { auts }) => {
                    if self.resynced {
                        self.fail_reg("SIM requested resync twice");
                        return;
                    }
                    self.resynced = true;
                    log_info!("SIM requested AKA resynchronisation");
                    let auts_b64 = base64::engine::general_purpose::STANDARD.encode(&auts);
                    let cn = random_hex(8);
                    let r = digest_md5(&self.cfg.impi, &realm, b"", &self.uri, nonce_b64, Some("auth"), &cn, "REGISTER");
                    let a = format!(
                        "nonce=\"{nonce_b64}\", algorithm=AKAv1-MD5, response=\"{r}\", auts=\"{auts_b64}\", qop=auth, nc=00000001, cnonce=\"{cn}\""
                    );
                    let pkt = self.build_register(Some(&a), 600000, 5060, None);
                    self.send_reg_tx(wire, pkt, false, 5060, now);
                }
                Ok(AkaAnswer::Ok { res, ck, ik }) => {
                    let Some(srv) = choose_security_server(msg.all_headers("security-server")) else {
                        self.fail_reg("no usable Security-Server");
                        return;
                    };
                    let Some(esp) = Esp::new(srv.alg, srv.ealg, &ck, &ik) else {
                        self.fail_reg("invalid AKA keys");
                        return;
                    };
                    wire.set_esp(esp, srv.clone());
                    let verify = msg.all_headers("security-server").join(", ");
                    let qop = if ch.get("qop").is_some_and(|q| q.contains("auth")) {
                        Some("auth".to_string())
                    } else {
                        None
                    };
                    let saved = SavedAuth {
                        realm,
                        nonce: nonce_b64.clone(),
                        opaque: ch.get("opaque").cloned(),
                        qop,
                        res,
                    };
                    let a = saved.build(&self.cfg.impi, &self.uri);
                    self.srv = Some(srv.clone());
                    self.verify = Some(verify.clone());
                    self.saved_auth = Some(saved);
                    self.reg_phase = RegPhase::AuthSent;
                    let pkt = self.build_register(Some(&a), 600000, PORT_US, Some(&verify));
                    log_info!("-> REGISTER {} (authenticated inside ESP)", self.reg_cseq);
                    self.send_reg_tx(wire, pkt, true, srv.port_s, now);
                }
                Err(e) => {
                    self.fail_reg(&e);
                }
            }
            return;
        }

        if code == 200 {
            let expires = extract_register_expires(&msg.headers, 22200).max(120);
            self.expires_secs = expires;
            self.expires_at = now + expires as f64;
            self.refresh_at = now + (expires as f64) * 0.5;
            self.refresh_retries = 0;
            self.refresh_retry_at = None;
            self.reg_phase = RegPhase::Registered;

            let associated = split_uri_list(msg.all_headers("p-associated-uri"));
            if let Some(first) = associated.first() {
                self.ident = extract_uri(first);
            } else {
                self.ident = self.cfg.impu.clone();
            }
            let mut route = split_uri_list(msg.all_headers("service-route"));
            let pcscf_s = self.cfg.pcscf.to_string();
            if let Some(srv) = &self.srv {
                if !route.first().is_some_and(|r| r.contains(&pcscf_s)) {
                    route.insert(0, format!("<sip:[{}]:{};lr>", self.cfg.pcscf, srv.port_s));
                }
            }
            self.service_route = route;
            log_info!("*** IMS REGISTERED (expires {expires} s) ***");
            self.events.push(EngineEvent::Registered { expires_secs: expires });
            return;
        }

        self.fail_reg(&format!("REGISTER rejected with SIP {code}"));
    }

    fn fail_reg(&mut self, reason: &str) {
        log_info!("IMS registration failed: {reason}");
        self.reg_phase = RegPhase::Idle;
        self.reg_tx = None;
        self.refresh_retry_at = None;
        self.events.push(EngineEvent::RegistrationFailed { reason: reason.to_string() });
    }

    fn handle_invite_response(&mut self, code: u16, msg: &SipMessage, wire: &mut dyn Wire) {
        let Some(srv) = self.srv.clone() else { return };
        let Some(c) = self.call.as_mut() else { return };
        if msg.first_header("call-id") != Some(c.call_id.as_str()) {
            return;
        }
        // Stop INVITE retransmissions as soon as we hear back
        if let Some(tx) = c.invite_tx.as_mut() {
            tx.next_send = tx.deadline + 1.0;
        }

        // Duplicate 200 OK retransmission after already answered -> resend ACK
        if code == 200 && c.phase == CallPhase::Active {
            if let Some(ack) = &c.ack_msg {
                wire.send_esp(srv.port_s, ack);
            }
            return;
        }

        if let Some(to) = msg.first_header("to") {
            c.to = to.to_string();
        }
        if let Some(contact) = msg.first_header("contact") {
            c.target_uri = extract_uri(contact);
        }
        let rr = split_uri_list(msg.all_headers("record-route"));
        if !rr.is_empty() {
            c.route = rr.into_iter().rev().collect();
        }
        if msg.body.contains("m=audio") {
            c.remote_sdp = msg.body.clone();
        }

        if (101..200).contains(&code) {
            let needs_prack = msg.first_header("rseq").is_some()
                && msg.first_header("require").is_some_and(|r| r.contains("100rel"));
            if needs_prack {
                let rseq = msg.first_header("rseq").unwrap().to_string();
                let key = (rseq.clone(), extract_tag(&c.to));
                if c.rseq_acked.insert(key) {
                    c.cseq += 1;
                    let prack_cseq = c.cseq;
                    let target = c.target_uri.clone();
                    let frm = c.from.clone();
                    let to = c.to.clone();
                    let cid = c.call_id.clone();
                    let route = c.route.clone();
                    let inv_cseq = msg.first_header("cseq").unwrap_or("1 INVITE").to_string();
                    let mut l = self.common_headers("PRACK", &target, &frm, &to, &cid, prack_cseq, &route, None);
                    l.push(format!("RAck: {rseq} {inv_cseq}"));
                    let pkt = finish_sip(l, None);
                    log_info!("-> PRACK");
                    wire.send_esp(srv.port_s, &pkt);
                }
            }
            let c = self.call.as_mut().unwrap();
            if !c.early_media && !c.remote_sdp.is_empty() {
                c.early_media = true;
                let codecs = extract_codecs(&c.offer_sdp);
                self.events.push(EngineEvent::EarlyMedia { codecs });
            }
            return;
        }

        if code == 200 {
            let target = c.target_uri.clone();
            let frm = c.from.clone();
            let to = c.to.clone();
            let cid = c.call_id.clone();
            let route = c.route.clone();
            let offer = c.offer_sdp.clone();
            let remote = c.remote_sdp.clone();
            let id = c.id.clone();

            let ack = finish_sip(self.common_headers("ACK", &target, &frm, &to, &cid, 1, &route, None), None);
            log_info!("-> ACK (outgoing call {id} connected)");
            wire.send_esp(srv.port_s, &ack);

            let c = self.call.as_mut().unwrap();
            c.invite_tx = None;
            c.ack_msg = Some(ack);
            c.phase = CallPhase::Active;
            c.media_started = true;

            let codecs = extract_codecs(&offer);
            let media_tgt = if !remote.is_empty() {
                extract_media_target(&remote, &remote).or_else(|| extract_media_target(&remote, &offer))
            } else {
                None
            };
            self.events.push(EngineEvent::CallConnected { id, target: media_tgt, codecs });
            return;
        }

        if code >= 300 {
            let c = self.call.take().unwrap();
            let ack = finish_sip(
                self.common_headers(
                    "ACK",
                    &c.target_uri,
                    &c.from,
                    &c.to,
                    &c.call_id,
                    1,
                    &self.service_route,
                    Some(&c.branch),
                ),
                None,
            );
            wire.send_esp(srv.port_s, &ack);
            self.events.push(EngineEvent::CallEnded {
                id: c.id,
                reason: format!("sip_{code}"),
            });
        }
    }

    fn handle_request(&mut self, msg: SipMessage, wire: &mut dyn Wire, now: f64) {
        let Some(method) = msg.method().map(|s| s.to_string()) else { return };

        // Retransmission deduplication (RFC 3261)
        if method != "ACK" {
            if let Some(key) = dedup_key(&msg) {
                if let Some((cached, port)) = self.seen.get(&key) {
                    wire.send_esp(*port, cached);
                    return;
                }
            }
        }
        log_info!("<- request {method}");

        // SMS over IMS (3GPP TS 24.341)
        if method == "MESSAGE" {
            self.handle_sms_message(&msg, wire);
            return;
        }

        // Non-dialog / mid-dialog housekeeping requests
        if matches!(method.as_str(), "OPTIONS" | "NOTIFY" | "UPDATE" | "PRACK" | "INFO") {
            let ans = if matches!(method.as_str(), "UPDATE" | "PRACK") && msg.body.contains("m=audio") {
                sdp_answer(self.cfg.local_ip, RTP_PORT, &msg.body, now as u64 + 2)
            } else {
                None
            };
            let mut extra = vec![format!("Allow: {ALLOW_METHODS}")];
            if ans.is_some() {
                extra.push(self.contact_header());
            }
            let (resp, port) = self.build_response(&msg, 200, "OK", None, &extra, ans.as_deref());
            wire.send_esp(port, &resp);
            return;
        }

        match method.as_str() {
            "INVITE" => self.handle_incoming_invite(msg, wire, now),
            "ACK" => {
                if let Some(c) = self.call.as_mut() {
                    if msg.first_header("call-id") == Some(c.call_id.as_str()) {
                        c.ok200_msg = None;
                    }
                }
            }
            "CANCEL" => {
                let matching = self
                    .call
                    .as_ref()
                    .is_some_and(|c| msg.first_header("call-id") == Some(c.call_id.as_str()) && c.phase == CallPhase::RingingIn);
                if matching {
                    let c = self.call.take().unwrap();
                    let (r200, port) = self.build_response(&msg, 200, "OK", Some(&c.local_tag), &[], None);
                    wire.send_esp(port, &r200);
                    if let Some(inv) = &c.invite_msg {
                        let (r487, p2) = self.build_response(inv, 487, "Request Terminated", Some(&c.local_tag), &[], None);
                        wire.send_esp(p2, &r487);
                    }
                    self.events.push(EngineEvent::CallEnded { id: c.id, reason: "remote_cancel".into() });
                } else {
                    let (r481, port) = self.build_response(&msg, 481, "Call/Transaction Does Not Exist", None, &[], None);
                    wire.send_esp(port, &r481);
                }
            }
            "BYE" => {
                let matching = self
                    .call
                    .as_ref()
                    .is_some_and(|c| msg.first_header("call-id") == Some(c.call_id.as_str()));
                if matching {
                    let c = self.call.take().unwrap();
                    let (r200, port) = self.build_response(&msg, 200, "OK", None, &[], None);
                    wire.send_esp(port, &r200);
                    self.events.push(EngineEvent::CallEnded { id: c.id, reason: "remote_bye".into() });
                } else {
                    let (r481, port) = self.build_response(&msg, 481, "Call/Transaction Does Not Exist", None, &[], None);
                    wire.send_esp(port, &r481);
                }
            }
            _ => {
                let (r481, port) = self.build_response(&msg, 481, "Call/Transaction Does Not Exist", None, &[], None);
                wire.send_esp(port, &r481);
            }
        }
    }

    fn handle_incoming_invite(&mut self, msg: SipMessage, wire: &mut dyn Wire, now: f64) {
        if self.call.is_some() {
            let (r486, port) = self.build_response(&msg, 486, "Busy Here", None, &[], None);
            log_info!("-> 486 Busy Here (already in a call)");
            wire.send_esp(port, &r486);
            return;
        }
        let local_tag = random_hex(5);
        let (r100, port) = self.build_response(&msg, 100, "Trying", None, &[], None);
        wire.send_esp(port, &r100);

        let offer = msg.body.clone();
        let ans = if offer.trim().is_empty() {
            Some(sdp_offer(self.cfg.local_ip, RTP_PORT, now as u64 + 1))
        } else {
            sdp_answer(self.cfg.local_ip, RTP_PORT, &offer, now as u64 + 1)
        };
        let Some(answer_sdp) = ans else {
            let (r488, p) = self.build_response(&msg, 488, "Not Acceptable Here", Some(&local_tag), &[], None);
            wire.send_esp(p, &r488);
            return;
        };

        let rel = msg
            .all_headers("require")
            .iter()
            .chain(msg.all_headers("supported").iter())
            .any(|v| v.contains("100rel"));
        let mut extra = vec![self.contact_header(), format!("Allow: {ALLOW_METHODS}")];
        if rel {
            extra.push("Require: 100rel".into());
            extra.push("RSeq: 1".into());
        }
        let (r180, p180) = self.build_response(&msg, 180, "Ringing", Some(&local_tag), &extra, None);
        log_info!("-> 180 Ringing");
        wire.send_esp(p180, &r180);

        self.next_call_seq += 1;
        let id = format!("ims:{}", self.next_call_seq);
        let number = extract_caller_number(&msg.headers);
        let call_id = msg.first_header("call-id").unwrap_or("").to_string();
        let to_hdr = msg.first_header("to").unwrap_or("");
        let from_in_dlg = if extract_tag(to_hdr).is_some() {
            to_hdr.to_string()
        } else {
            format!("{to_hdr};tag={local_tag}")
        };
        let to_in_dlg = msg.first_header("from").unwrap_or("").to_string();
        let target_uri = msg
            .first_header("contact")
            .map(extract_uri)
            .unwrap_or_else(|| extract_uri(&to_in_dlg));
        let route = split_uri_list(msg.all_headers("record-route"));

        self.call = Some(ActiveCall {
            id: id.clone(),
            number: number.clone(),
            incoming: true,
            phase: CallPhase::RingingIn,
            call_id,
            from: from_in_dlg,
            to: to_in_dlg,
            target_uri,
            route,
            cseq: 0,
            branch: String::new(),
            invite_msg: Some(msg),
            local_tag,
            offer_sdp: offer,
            answer_sdp,
            remote_sdp: String::new(),
            invite_tx: None,
            ok200_msg: None,
            ok200_next: 0.0,
            ok200_deadline: 0.0,
            ack_msg: None,
            rseq_acked: HashSet::new(),
            media_started: false,
            early_media: false,
        });
        self.events.push(EngineEvent::IncomingCall { id, number });
    }

    fn common_headers(
        &self,
        method: &str,
        target: &str,
        frm: &str,
        to: &str,
        call_id: &str,
        cseq: u32,
        route: &[String],
        branch: Option<&str>,
    ) -> Vec<String> {
        let br = branch.map(|s| s.to_string()).unwrap_or_else(|| format!("z9hG4bK{}", random_hex(8)));
        let mut l = vec![
            format!("{method} {target} SIP/2.0"),
            format!("Via: SIP/2.0/UDP [{}]:{PORT_US};branch={br}", self.cfg.local_ip),
            "Max-Forwards: 70".into(),
        ];
        for r in route {
            l.push(format!("Route: {r}"));
        }
        l.push(format!("From: {frm}"));
        l.push(format!("To: {to}"));
        l.push(format!("Call-ID: {call_id}"));
        l.push(format!("CSeq: {cseq} {method}"));
        if !matches!(method, "ACK" | "CANCEL") {
            l.push("Require: sec-agree".into());
            l.push("Proxy-Require: sec-agree".into());
            if let Some(v) = &self.verify {
                l.push(format!("Security-Verify: {v}"));
            }
            if let Some(p) = &self.cfg.pani {
                l.push(format!("P-Access-Network-Info: {p}"));
            }
        }
        l
    }

    fn contact_header(&self) -> String {
        let inst = match &self.cfg.imei {
            Some(imei) if imei.len() >= 14 => {
                format!(";+sip.instance=\"<urn:gsma:imei:{}-{}-0>\"", &imei[..8], &imei[8..14])
            }
            _ => String::new(),
        };
        format!(
            "Contact: <sip:{}@[{}]:{PORT_US}>{inst};+g.3gpp.icsi-ref=\"{ICSI_MMTEL}\";{SMSIP_TAG}",
            self.user, self.cfg.local_ip
        )
    }

    fn build_response(
        &mut self,
        req: &SipMessage,
        code: u16,
        text: &str,
        to_tag: Option<&str>,
        extra: &[String],
        body: Option<&str>,
    ) -> (Vec<u8>, u16) {
        let mut to = req.first_header("to").unwrap_or("").to_string();
        if code > 100 && extract_tag(&to).is_none() {
            let t = to_tag.map(|s| s.to_string()).unwrap_or_else(|| format!("x{}", random_hex(4)));
            to.push_str(&format!(";tag={t}"));
        }
        let mut l = vec![format!("SIP/2.0 {code} {text}")];
        for v in req.all_headers("via") {
            l.push(format!("Via: {v}"));
        }
        if code > 100 {
            for rr in req.all_headers("record-route") {
                l.push(format!("Record-Route: {rr}"));
            }
        }
        l.push(format!("From: {}", req.first_header("from").unwrap_or("")));
        l.push(format!("To: {to}"));
        l.push(format!("Call-ID: {}", req.first_header("call-id").unwrap_or("")));
        l.push(format!("CSeq: {}", req.first_header("cseq").unwrap_or("")));
        l.extend_from_slice(extra);
        let pkt = finish_sip(l, body);
        let dst_port = req
            .first_header("via")
            .and_then(extract_via_port)
            .or_else(|| self.srv.as_ref().map(|s| s.port_s))
            .unwrap_or(5060);
        if let Some(key) = dedup_key(req) {
            if self.seen.len() > 64 {
                self.seen.clear();
            }
            self.seen.insert(key, (pkt.clone(), dst_port));
        }
        (pkt, dst_port)
    }
}

fn dedup_key(msg: &SipMessage) -> Option<(String, String)> {
    Some((msg.first_header("via")?.to_string(), msg.first_header("cseq")?.to_string()))
}

fn finish_sip(lines: Vec<String>, body: Option<&str>) -> Vec<u8> {
    finish_sip_bytes(lines, body.map(|_| "application/sdp"), body.unwrap_or("").as_bytes())
}

fn finish_sip_bytes(mut lines: Vec<String>, content_type: Option<&str>, body: &[u8]) -> Vec<u8> {
    if let Some(ct) = content_type {
        lines.push(format!("Content-Type: {ct}"));
    }
    lines.push(format!("Content-Length: {}", body.len()));
    lines.push(String::new());
    lines.push(String::new());
    let mut out = lines.join("\r\n").into_bytes();
    out.extend_from_slice(body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockSim {
        sync_once: bool,
    }

    impl SimAuth for MockSim {
        fn aka(&mut self, _rand: &[u8], _autn: &[u8]) -> Result<AkaAnswer, String> {
            if self.sync_once {
                self.sync_once = false;
                return Ok(AkaAnswer::Sync { auts: vec![0xAA; 14] });
            }
            Ok(AkaAnswer::Ok { res: vec![0x11; 8], ck: vec![0x22; 16], ik: vec![0x33; 16] })
        }
    }

    struct MockWire {
        sent: Vec<(bool, u16, String)>,
        esp_set: bool,
    }

    impl MockWire {
        fn new() -> Self {
            Self { sent: Vec::new(), esp_set: false }
        }
        fn last_method(&self) -> String {
            self.sent.last().unwrap().2.split_whitespace().next().unwrap().to_string()
        }
    }

    impl Wire for MockWire {
        fn send_plain(&mut self, msg: &[u8]) {
            self.sent.push((false, 5060, String::from_utf8_lossy(msg).into_owned()));
        }
        fn send_esp(&mut self, dst_port: u16, msg: &[u8]) {
            self.sent.push((true, dst_port, String::from_utf8_lossy(msg).into_owned()));
        }
        fn set_esp(&mut self, _esp: Esp, _srv: SecServer) {
            self.esp_set = true;
        }
    }

    fn test_engine() -> ImsEngine {
        ImsEngine::new(ImsConfig {
            local_ip: "2001:db8::1".parse().unwrap(),
            pcscf: "2001:db8::9".parse().unwrap(),
            impi: "user@ims.test".into(),
            domain: "ims.test".into(),
            impu: "sip:me@ims.test".into(),
            imei: Some("350000001234560".into()),
            pani: None,
            smsc: None,
        })
    }

    fn mk_reply(req: &str, code: u16, extra: &str, body: &str) -> Vec<u8> {
        let m = SipMessage::parse(req.as_bytes()).unwrap();
        let to = m.first_header("to").unwrap();
        let to_tagged = if extract_tag(to).is_some() { to.to_string() } else { format!("{to};tag=net") };
        format!(
            "SIP/2.0 {code} X\r\nVia: {}\r\nFrom: {}\r\nTo: {to_tagged}\r\nCall-ID: {}\r\nCSeq: {}\r\n{extra}Content-Length: {}\r\n\r\n{body}",
            m.first_header("via").unwrap(),
            m.first_header("from").unwrap(),
            m.first_header("call-id").unwrap(),
            m.first_header("cseq").unwrap(),
            body.len()
        )
        .into_bytes()
    }

    fn complete_registration(eng: &mut ImsEngine, sim: &mut MockSim, wire: &mut MockWire, now: f64) {
        eng.start_register(wire, now);
        assert!(eng.needs_wake_lock());
        let nonce = base64::engine::general_purpose::STANDARD.encode([0x55u8; 32]);
        let r401 = mk_reply(
            &wire.sent.last().unwrap().2,
            401,
            &format!(
                "WWW-Authenticate: Digest realm=\"ims.test\", nonce=\"{nonce}\", algorithm=AKAv1-MD5, qop=\"auth\"\r\n\
                 Security-Server: ipsec-3gpp; q=0.9; alg=hmac-sha-1-96; ealg=aes-cbc; spi-c=10; spi-s=20; port-c=6001; port-s=6000\r\n"
            ),
            "",
        );
        eng.on_sip_packet(&r401, false, sim, wire, now + 0.1);
        // If resync happened, feed a second 401
        if !wire.esp_set {
            assert!(wire.sent.last().unwrap().2.contains("auts="));
            let r401_b = mk_reply(
                &wire.sent.last().unwrap().2,
                401,
                &format!(
                    "WWW-Authenticate: Digest realm=\"ims.test\", nonce=\"{nonce}\", algorithm=AKAv1-MD5, qop=\"auth\"\r\n\
                     Security-Server: ipsec-3gpp; q=0.9; alg=hmac-sha-1-96; ealg=aes-cbc; spi-c=10; spi-s=20; port-c=6001; port-s=6000\r\n"
                ),
                "",
            );
            eng.on_sip_packet(&r401_b, false, sim, wire, now + 0.2);
        }
        assert!(wire.esp_set);
        let r200 = mk_reply(
            &wire.sent.last().unwrap().2,
            200,
            "Contact: <sip:u@[2001:db8::1]:45062>;expires=22200\r\n\
             P-Associated-URI: <sip:+819000001111@ims.test>\r\n\
             Service-Route: <sip:[2001:db8::9]:6000;lr>, <sip:scscf@ims.test;lr>\r\n",
            "",
        );
        eng.on_sip_packet(&r200, true, sim, wire, now + 0.3);
        assert!(eng.is_registered());
        assert!(!eng.needs_wake_lock());
        eng.drain_events();
    }

    #[test]
    fn registration_resync_and_boottime_refresh() {
        let mut eng = test_engine();
        let mut sim = MockSim { sync_once: true };
        let mut wire = MockWire::new();
        complete_registration(&mut eng, &mut sim, &mut wire, 100.0);

        // Before half of 22200 s (11100 s): stays idle without wake lock
        eng.tick(&mut wire, 100.0 + 10000.0);
        assert!(!eng.needs_wake_lock());

        // After half lifetime (as if woken from s2idle): triggers refresh and holds wake lock
        let before = wire.sent.len();
        eng.tick(&mut wire, 100.0 + 11200.0);
        assert_eq!(wire.sent.len(), before + 1);
        assert!(eng.needs_wake_lock());
        assert_eq!(wire.last_method(), "REGISTER");
    }

    #[test]
    fn refresh_timeout_retries_before_giving_up() {
        let mut eng = test_engine();
        let mut sim = MockSim { sync_once: false };
        let mut wire = MockWire::new();
        complete_registration(&mut eng, &mut sim, &mut wire, 100.0);

        let refresh_at = 100.0 + 11200.0;
        eng.tick(&mut wire, refresh_at);
        assert!(eng.is_registered());
        assert!(eng.needs_wake_lock());
        assert_eq!(wire.last_method(), "REGISTER");

        // first refresh times out: still registered, wake lock kept for the retry
        let t1 = refresh_at + 20.0;
        eng.tick(&mut wire, t1);
        assert!(eng.is_registered());
        assert!(eng.needs_wake_lock());
        assert!(eng.drain_events().is_empty());

        let before = wire.sent.len();
        eng.tick(&mut wire, t1 + 5.0);
        assert_eq!(wire.sent.len(), before + 1);
        assert_eq!(wire.last_method(), "REGISTER");

        // second retry times out too, wait 15 s and send once more
        let t2 = t1 + 5.0 + 20.0;
        eng.tick(&mut wire, t2);
        assert!(eng.drain_events().is_empty());
        let before = wire.sent.len();
        eng.tick(&mut wire, t2 + 15.0);
        assert_eq!(wire.sent.len(), before + 1);
        assert_eq!(wire.last_method(), "REGISTER");

        // after the last timeout the session fails so the daemon can rebuild it
        let t3 = t2 + 15.0 + 20.0;
        eng.tick(&mut wire, t3);
        let ev = eng.drain_events();
        assert!(matches!(ev.as_slice(), [EngineEvent::RegistrationFailed { reason }] if reason == "timeout"));
        assert!(!eng.is_registered());
    }

    #[test]
    fn outgoing_call_prack_connect_and_emergency_block() {
        let mut eng = test_engine();
        let mut sim = MockSim { sync_once: false };
        let mut wire = MockWire::new();
        complete_registration(&mut eng, &mut sim, &mut wire, 10.0);

        // Emergency numbers always rejected
        assert_eq!(eng.dial("110", &mut wire, 11.0), Err("emergency_unsupported"));
        assert_eq!(eng.dial("119", &mut wire, 11.0), Err("emergency_unsupported"));
        assert_eq!(eng.dial("118", &mut wire, 11.0), Err("emergency_unsupported"));

        // Dial 117
        let id = eng.dial("117", &mut wire, 12.0).unwrap();
        assert!(eng.needs_wake_lock());
        let inv = wire.sent.last().unwrap().2.clone();
        let rr = "Record-Route: <sip:a;lr>, <sip:b;lr>\r\nContact: <sip:far@h>\r\n";
        let r183 = mk_reply(
            &inv,
            183,
            &format!("{rr}Require: 100rel\r\nRSeq: 7\r\n"),
            &sdp_offer("2001:db8::5".parse().unwrap(), 4000, 1),
        );
        eng.on_sip_packet(&r183, true, &mut sim, &mut wire, 12.5);
        assert_eq!(wire.last_method(), "PRACK");
        assert!(wire.sent.last().unwrap().2.contains("RAck: 7 1 INVITE"));

        let r200 = mk_reply(&inv, 200, rr, "");
        eng.on_sip_packet(&r200, true, &mut sim, &mut wire, 13.0);
        assert_eq!(wire.last_method(), "ACK");
        assert_eq!(eng.call_snapshot().unwrap().state, CallPhase::Active);

        // Hang up -> BYE
        assert!(eng.hangup(Some(&id), &mut wire));
        assert_eq!(wire.last_method(), "BYE");
        assert!(!eng.needs_wake_lock());
    }

    #[test]
    fn incoming_call_answer_busy_second_and_remote_bye() {
        let mut eng = test_engine();
        let mut sim = MockSim { sync_once: false };
        let mut wire = MockWire::new();
        complete_registration(&mut eng, &mut sim, &mut wire, 10.0);

        let inv = concat!(
            "INVITE sip:u@[2001:db8::1]:45062 SIP/2.0\r\n",
            "Via: SIP/2.0/UDP [2001:db8::9]:6000;branch=b1\r\n",
            "Record-Route: <sip:a;lr>\r\n",
            "Contact: <sip:far@h>\r\n",
            "P-Asserted-Identity: <tel:+819012345678>\r\n",
            "From: <tel:+819012345678>;tag=far\r\n",
            "To: <sip:+819000001111@ims.test>\r\n",
            "Call-ID: c1\r\n",
            "CSeq: 5 INVITE\r\n",
            "Supported: 100rel\r\n\r\n",
            "v=0\r\nc=IN IP6 2001:db8::5\r\nm=audio 4000 RTP/AVP 98 96\r\n",
            "a=rtpmap:98 AMR-WB/16000/1\r\na=fmtp:98 octet-align=1\r\n",
            "a=rtpmap:96 telephone-event/16000\r\n"
        );
        eng.on_sip_packet(inv.as_bytes(), true, &mut sim, &mut wire, 20.0);
        assert!(eng.needs_wake_lock());
        let snap = eng.call_snapshot().unwrap();
        assert_eq!(snap.state, CallPhase::RingingIn);
        assert_eq!(snap.number, "+819012345678");

        // Second incoming call while ringing -> 486 Busy Here
        let inv2 = inv.replace("Call-ID: c1", "Call-ID: c2").replace("branch=b1", "branch=b9");
        eng.on_sip_packet(inv2.as_bytes(), true, &mut sim, &mut wire, 20.5);
        assert!(wire.sent.last().unwrap().2.starts_with("SIP/2.0 486 Busy Here"));

        // Answer first call
        eng.answer(&snap.id, &mut wire, 21.0).unwrap();
        assert!(wire.sent.last().unwrap().2.starts_with("SIP/2.0 200 OK"));
        assert!(wire.sent.last().unwrap().2.contains("octet-align=1"));

        // Far end hangs up with BYE
        let bye = "BYE sip:u@[2001:db8::1]:45062 SIP/2.0\r\nVia: SIP/2.0/UDP [2001:db8::9]:6000;branch=b7\r\n\
                   From: <tel:+819012345678>;tag=far\r\nTo: <sip:+819000001111@ims.test>;tag=z\r\n\
                   Call-ID: c1\r\nCSeq: 7 BYE\r\n\r\n";
        eng.on_sip_packet(bye.as_bytes(), true, &mut sim, &mut wire, 25.0);
        assert!(wire.sent.last().unwrap().2.starts_with("SIP/2.0 200 OK"));
        assert!(eng.call_snapshot().is_none());
        assert!(!eng.needs_wake_lock());
    }

    #[test]
    fn incoming_cancel_reject_and_outgoing_486() {
        let mut eng = test_engine();
        let mut sim = MockSim { sync_once: false };
        let mut wire = MockWire::new();
        complete_registration(&mut eng, &mut sim, &mut wire, 10.0);

        let inv = concat!(
            "INVITE sip:u@[2001:db8::1]:45062 SIP/2.0\r\n",
            "Via: SIP/2.0/UDP [2001:db8::9]:6000;branch=b1\r\n",
            "Contact: <sip:far@h>\r\nFrom: <tel:+8190>;tag=far\r\nTo: <sip:+819000001111@ims.test>\r\n",
            "Call-ID: c-cancel\r\nCSeq: 5 INVITE\r\n\r\n",
            "v=0\r\nc=IN IP6 2001:db8::5\r\nm=audio 4000 RTP/AVP 98\r\na=rtpmap:98 AMR-WB/16000/1\r\n"
        );
        eng.on_sip_packet(inv.as_bytes(), true, &mut sim, &mut wire, 20.0);
        assert_eq!(eng.call_snapshot().unwrap().state, CallPhase::RingingIn);

        // Caller gives up (CANCEL) -> 200 OK + 487 Request Terminated
        let cancel = "CANCEL sip:u@[2001:db8::1]:45062 SIP/2.0\r\nVia: SIP/2.0/UDP [2001:db8::9]:6000;branch=b1\r\n\
                      From: <tel:+8190>;tag=far\r\nTo: <sip:+819000001111@ims.test>\r\nCall-ID: c-cancel\r\nCSeq: 5 CANCEL\r\n\r\n";
        eng.on_sip_packet(cancel.as_bytes(), true, &mut sim, &mut wire, 22.0);
        assert!(wire.sent.last().unwrap().2.starts_with("SIP/2.0 487 Request Terminated"));
        assert!(eng.call_snapshot().is_none());
        assert!(!eng.needs_wake_lock());

        // Second incoming call -> local user rejects -> 486 Busy Here
        let inv2 = inv.replace("c-cancel", "c-reject").replace("branch=b1", "branch=b2");
        eng.on_sip_packet(inv2.as_bytes(), true, &mut sim, &mut wire, 30.0);
        assert!(eng.hangup(None, &mut wire));
        assert!(wire.sent.last().unwrap().2.starts_with("SIP/2.0 486 Busy Here"));
        assert!(!eng.needs_wake_lock());

        // Outgoing call rejected with 486 -> ACK sent, call cleared
        let _id = eng.dial("117", &mut wire, 40.0).unwrap();
        let sent_inv = wire.sent.last().unwrap().2.clone();
        let r486 = mk_reply(&sent_inv, 486, "", "");
        eng.on_sip_packet(&r486, true, &mut sim, &mut wire, 41.0);
        assert_eq!(wire.last_method(), "ACK");
        assert!(eng.call_snapshot().is_none());
        assert!(!eng.needs_wake_lock());
    }

    #[test]
    fn sms_over_ims_register_mt_and_mo() {
        let mut eng = test_engine();
        let mut sim = MockSim { sync_once: false };
        let mut wire = MockWire::new();
        eng.start_register(&mut wire, 0.0);
        assert!(wire.sent[0].2.contains(";+g.3gpp.smsip"));
        complete_registration(&mut eng, &mut sim, &mut wire, 10.0);

        // Build MT SIP MESSAGE with binary RP-DATA (Japanese UCS-2)
        let body_u = crate::sms::encode_ucs2("テスト");
        let mut tpdu = vec![0x04];
        tpdu.extend_from_slice(&crate::sms::encode_tp_addr("+819011112222").unwrap());
        tpdu.push(0x00);
        tpdu.push(0x08);
        tpdu.extend_from_slice(&[0x72, 0x10, 0x10, 0x61, 0x05, 0x00, 0x63]);
        tpdu.push(body_u.len() as u8);
        tpdu.extend_from_slice(&body_u);
        let mut rp = vec![0x01, 0x33];
        rp.extend_from_slice(&crate::sms::encode_rp_addr("+819044440000").unwrap());
        rp.push(0x00);
        rp.push(tpdu.len() as u8);
        rp.extend_from_slice(&tpdu);

        let mut sip_in = format!(
            "MESSAGE sip:u@[2001:db8::1]:45062 SIP/2.0\r\n\
             Via: SIP/2.0/UDP [2001:db8::9]:6000;branch=b-sms1\r\n\
             From: <sip:+819044440000@ims.test;user=phone>;tag=sc1\r\n\
             To: <sip:+819000001111@ims.test>\r\n\
             P-Asserted-Identity: <sip:+819044440000@ims.test;user=phone>\r\n\
             Call-ID: cid-mt1\r\nCSeq: 1 MESSAGE\r\n\
             Content-Type: application/vnd.3gpp.sms\r\n\
             Content-Length: {}\r\n\r\n",
            rp.len()
        )
        .into_bytes();
        sip_in.extend_from_slice(&rp);

        eng.on_sip_packet(&sip_in, true, &mut sim, &mut wire, 10.0);
        let evs = eng.drain_events();
        assert!(evs.iter().any(|e| matches!(e, EngineEvent::SmsReceived(m) if m.text == "テスト" && m.sender == "+819011112222")));
        assert!(wire.sent.iter().any(|(_, _, s)| s.starts_with("SIP/2.0 200 OK") && s.contains("MESSAGE")));
        assert!(wire.sent.iter().any(|(_, _, s)| s.starts_with("MESSAGE ") && s.contains("In-Reply-To: cid-mt1") && s.contains("application/vnd.3gpp.sms")));

        // MO-SMS reuses learned SMSC (+819044440000)
        let mr = eng.send_sms("09012345678", "OK", None, &mut wire, 20.0).unwrap();
        assert!(eng.needs_wake_lock());
        let last = &wire.sent.last().unwrap().2;
        assert!(last.starts_with("MESSAGE sip:+819044440000@ims.test;user=phone SIP/2.0"));
        assert!(last.contains("Content-Type: application/vnd.3gpp.sms"));

        // Receive RP-ACK from network
        let mut ack_in = format!(
            "MESSAGE sip:u@[2001:db8::1]:45062 SIP/2.0\r\n\
             Via: SIP/2.0/UDP [2001:db8::9]:6000;branch=b-sms2\r\n\
             From: <sip:+819044440000@ims.test;user=phone>;tag=sc2\r\n\
             To: <sip:+819000001111@ims.test>\r\n\
             Call-ID: cid-ack1\r\nCSeq: 2 MESSAGE\r\n\
             Content-Type: application/vnd.3gpp.sms\r\n\
             Content-Length: 2\r\n\r\n"
        )
        .into_bytes();
        ack_in.extend_from_slice(&[0x03, mr]);
        eng.on_sip_packet(&ack_in, true, &mut sim, &mut wire, 21.0);
        assert!(!eng.needs_wake_lock());
        assert!(eng.drain_events().iter().any(|e| matches!(e, EngineEvent::SmsSent { rp_mr, ok: true, cause: None } if *rp_mr == mr)));
    }
}
