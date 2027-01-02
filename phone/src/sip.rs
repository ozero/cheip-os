use crate::crypto::{CipherAlg, IntegrityAlg};
use std::collections::HashMap;
use std::net::Ipv6Addr;

pub const ICSI_MMTEL: &str = "urn%3Aurn-7%3A3gpp-service.ims.icsi.mmtel";
pub const SMSIP_TAG: &str = "+g.3gpp.smsip";
pub const ALLOW_METHODS: &str = "INVITE, ACK, CANCEL, BYE, PRACK, UPDATE, OPTIONS, NOTIFY, MESSAGE";

/// Numbers that must never be dialled by this phone program.
const EMERGENCY_NUMBERS: &[&str] = &["110", "118", "119", "112", "911"];

/// Returns true if the dialled string refers to an unsupported emergency number.
pub fn is_emergency(number: &str) -> bool {
    let digits: String = number.chars().filter(|c| c.is_ascii_digit()).collect();
    if EMERGENCY_NUMBERS.contains(&digits.as_str()) {
        return true;
    }
    if let Some(rest) = digits.strip_prefix("81") {
        if EMERGENCY_NUMBERS.contains(&rest) {
            return true;
        }
    }
    false
}

/// Keeps only valid dial characters (+, digits, *, #).
pub fn clean_dial_number(number: &str) -> String {
    number
        .chars()
        .filter(|c| c.is_ascii_digit() || matches!(*c, '+' | '*' | '#'))
        .collect()
}

#[derive(Clone, Debug)]
pub struct SipMessage {
    pub first_line: String,
    pub headers: HashMap<String, Vec<String>>,
    pub body: String,
    pub raw_body: Vec<u8>,
}

impl SipMessage {
    pub fn parse(raw: &[u8]) -> Option<Self> {
        let (head_bytes, body_bytes) = split_sip_body(raw);
        let head = String::from_utf8_lossy(head_bytes);
        // Unfold RFC 3261 header continuations (\r\n followed by space/tab)
        let mut unfolded = String::with_capacity(head.len());
        let mut lines = head.split("\r\n");
        let first_line = lines.next()?.trim().to_string();
        if first_line.is_empty() {
            return None;
        }
        for line in lines {
            if line.starts_with(' ') || line.starts_with('\t') {
                unfolded.push(' ');
                unfolded.push_str(line.trim());
            } else {
                if !unfolded.is_empty() {
                    unfolded.push('\n');
                }
                unfolded.push_str(line);
            }
        }
        let mut headers: HashMap<String, Vec<String>> = HashMap::new();
        for l in unfolded.lines() {
            if let Some((k, v)) = l.split_once(':') {
                let key = normalize_header_name(k.trim());
                headers.entry(key).or_default().push(v.trim().to_string());
            }
        }
        let raw_body = body_bytes.to_vec();
        let body = String::from_utf8_lossy(body_bytes).to_string();
        Some(Self { first_line, headers, body, raw_body })
    }

    pub fn is_response(&self) -> bool {
        self.first_line.starts_with("SIP/2.0 ")
    }

    pub fn status_code(&self) -> Option<u16> {
        if !self.is_response() || self.first_line.len() < 11 {
            return None;
        }
        self.first_line[8..11].parse().ok()
    }

    pub fn method(&self) -> Option<&str> {
        if self.is_response() {
            return None;
        }
        self.first_line.split_whitespace().next()
    }

    pub fn first_header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.first().map(|s| s.as_str())
    }

    pub fn all_headers(&self, name: &str) -> &[String] {
        self.headers.get(name).map(|v| v.as_slice()).unwrap_or(&[])
    }

    pub fn cseq_num(&self) -> Option<u32> {
        self.first_header("cseq")?.split_whitespace().next()?.parse().ok()
    }

    pub fn cseq_method(&self) -> Option<&str> {
        self.first_header("cseq")?.split_whitespace().nth(1)
    }
}

fn split_sip_body(raw: &[u8]) -> (&[u8], &[u8]) {
    if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
        (&raw[..pos], &raw[pos + 4..])
    } else {
        (raw, &[])
    }
}

fn normalize_header_name(k: &str) -> String {
    match k.to_ascii_lowercase().as_str() {
        "v" => "via".into(),
        "f" => "from".into(),
        "t" => "to".into(),
        "i" => "call-id".into(),
        "m" => "contact".into(),
        "l" => "content-length".into(),
        "c" => "content-type".into(),
        "k" => "supported".into(),
        other => other.into(),
    }
}

/// Parses `key=val` or `key="val"` parameter pairs (Digest, Security-Server, etc.).
pub fn parse_params(s: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && !is_key_char(bytes[i]) {
            i += 1;
        }
        let k_start = i;
        while i < bytes.len() && is_key_char(bytes[i]) {
            i += 1;
        }
        let key = &s[k_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1; // skip '='
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let val = if i < bytes.len() && bytes[i] == b'"' {
            i += 1;
            let v_start = i;
            while i < bytes.len() && bytes[i] != b'"' {
                i += 1;
            }
            let v = &s[v_start..i];
            if i < bytes.len() {
                i += 1;
            }
            v
        } else {
            let v_start = i;
            while i < bytes.len() && !matches!(bytes[i], b',' | b';' | b' ' | b'\t' | b'\r' | b'\n') {
                i += 1;
            }
            &s[v_start..i]
        };
        if !key.is_empty() {
            out.insert(key.to_ascii_lowercase(), val.to_string());
        }
    }
    out
}

fn is_key_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

#[derive(Clone, Debug, PartialEq)]
pub struct SecServer {
    pub alg: IntegrityAlg,
    pub ealg: CipherAlg,
    pub spi_c: u32,
    pub spi_s: u32,
    pub port_c: u16,
    pub port_s: u16,
    pub q: f32,
}

/// Picks the highest-q `ipsec-3gpp` entry supported by this client.
pub fn choose_security_server(lines: &[String]) -> Option<SecServer> {
    let joined = lines.join(",");
    let mut best: Option<SecServer> = None;
    for item in joined.split(',') {
        let t = item.trim();
        if !t.to_ascii_lowercase().starts_with("ipsec-3gpp") {
            continue;
        }
        let p = parse_params(t);
        if p.get("prot").map(|s| s.as_str()).unwrap_or("esp") != "esp" {
            continue;
        }
        if p.get("mod").map(|s| s.as_str()).unwrap_or("trans") != "trans" {
            continue;
        }
        let alg = match p.get("alg").map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("hmac-sha-1-96") => IntegrityAlg::HmacSha196,
            Some("hmac-md5-96") => IntegrityAlg::HmacMd596,
            _ => continue,
        };
        let ealg = match p.get("ealg").map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("aes-cbc") => CipherAlg::AesCbc,
            Some("null") | None => CipherAlg::Null,
            _ => continue,
        };
        let (Some(spi_c), Some(spi_s), Some(port_c), Some(port_s)) = (
            p.get("spi-c").and_then(|v| v.parse().ok()),
            p.get("spi-s").and_then(|v| v.parse().ok()),
            p.get("port-c").and_then(|v| v.parse().ok()),
            p.get("port-s").and_then(|v| v.parse().ok()),
        ) else {
            continue;
        };
        let q: f32 = p.get("q").and_then(|v| v.parse().ok()).unwrap_or(1.0);
        let cand = SecServer { alg, ealg, spi_c, spi_s, port_c, port_s, q };
        if best.as_ref().is_none_or(|b| cand.q > b.q) {
            best = Some(cand);
        }
    }
    best
}

pub fn extract_uri(v: &str) -> String {
    if let (Some(a), Some(b)) = (v.find('<'), v.find('>')) {
        if a < b {
            return v[a + 1..b].to_string();
        }
    }
    v.split(';').next().unwrap_or(v).trim().to_string()
}

pub fn extract_tag(v: &str) -> Option<String> {
    let tail = v.rsplit_once('>').map(|(_, r)| r).unwrap_or(v);
    for part in tail.split(';').skip(1) {
        let p = part.trim();
        if p.len() >= 4 && p[..4].eq_ignore_ascii_case("tag=") {
            return Some(p[4..].split_whitespace().next().unwrap_or("").to_string());
        }
    }
    None
}

/// Splits comma-separated `<uri>;params` entries across multiple header lines.
pub fn split_uri_list(values: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for v in values {
        let mut i = 0;
        let bytes = v.as_bytes();
        while i < bytes.len() {
            let Some(rel_lt) = v[i..].find('<') else { break };
            let start = i + rel_lt;
            let Some(rel_gt) = v[start..].find('>') else { break };
            let mut end = start + rel_gt + 1;
            while end < bytes.len() && bytes[end] != b',' {
                end += 1;
            }
            out.push(v[start..end].trim().to_string());
            i = end + 1;
        }
    }
    out
}

pub fn extract_via_port(via: &str) -> Option<u16> {
    let first = via.split(',').next().unwrap_or(via);
    if let Some((_, after)) = first.split_once("]:") {
        let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
        return digits.parse().ok();
    }
    let after_udp = first.split_once("UDP ").or_else(|| first.split_once("udp "))?.1.trim();
    let hostport = after_udp.split(';').next().unwrap_or(after_udp).trim();
    let (_, port) = hostport.rsplit_once(':')?;
    port.parse().ok()
}

/// Extracts caller phone number from `P-Asserted-Identity` (preferred) or `From`.
/// Returns empty string for private/anonymous callers.
pub fn extract_caller_number(headers: &HashMap<String, Vec<String>>) -> String {
    let candidates: Vec<&str> = headers
        .get("p-asserted-identity")
        .into_iter()
        .flatten()
        .chain(headers.get("from").into_iter().flatten())
        .map(|s| s.as_str())
        .collect();
    for c in candidates {
        let lower = c.to_ascii_lowercase();
        if lower.contains("anonymous") {
            continue;
        }
        for entry in split_uri_list(&[c.to_string()]) {
            let u = extract_uri(&entry);
            if let Some(num) = uri_to_number(&u) {
                return num;
            }
        }
        let u = extract_uri(c);
        if let Some(num) = uri_to_number(&u) {
            return num;
        }
    }
    String::new()
}

fn uri_to_number(uri: &str) -> Option<String> {
    let lower = uri.to_ascii_lowercase();
    let raw = if let Some(rest) = lower.strip_prefix("tel:") {
        let off = 4;
        let end = off + rest.find(';').unwrap_or(rest.len());
        &uri[off..end]
    } else if lower.starts_with("sip:") || lower.starts_with("sips:") {
        let off = if lower.starts_with("sips:") { 5 } else { 4 };
        let user_end = uri[off..].find('@').map(|p| off + p).unwrap_or(uri.len());
        let user = &uri[off..user_end];
        user.split(';').next().unwrap_or(user)
    } else {
        return None;
    };
    if raw.eq_ignore_ascii_case("anonymous") {
        return None;
    }
    let cleaned = clean_dial_number(raw);
    if cleaned.chars().any(|c| c.is_ascii_digit()) {
        Some(cleaned)
    } else {
        None
    }
}

/// Parses `Expires` from `Contact` header (`expires=22200`) or `Expires` header.
pub fn extract_register_expires(headers: &HashMap<String, Vec<String>>, default_secs: u64) -> u64 {
    if let Some(contacts) = headers.get("contact") {
        for c in contacts {
            let p = parse_params(c);
            if let Some(e) = p.get("expires").and_then(|v| v.parse::<u64>().ok()) {
                return e;
            }
        }
    }
    if let Some(e) = headers.get("expires").and_then(|v| v.first()).and_then(|v| v.trim().parse::<u64>().ok()) {
        return e;
    }
    default_secs
}

// --- SDP ---------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    AmrNb,
    AmrWb,
}

impl Codec {
    pub fn rate(self) -> u32 {
        match self {
            Codec::AmrNb => 8000,
            Codec::AmrWb => 16000,
        }
    }

    pub fn frame_samples(self) -> usize {
        (self.rate() / 50) as usize
    }

    pub fn name(self) -> &'static str {
        match self {
            Codec::AmrNb => "AMR",
            Codec::AmrWb => "AMR-WB",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AudioSdp {
    pub port: u16,
    pub conn: Option<Ipv6Addr>,
    pub pts: Vec<u8>,
    pub rtpmap: HashMap<u8, String>,
    pub fmtp: HashMap<u8, String>,
    pub attrs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaTarget {
    pub addr: Ipv6Addr,
    pub port: u16,
    pub pt: u8,
    pub codec: Codec,
    pub octet_aligned: bool,
    pub modes: Vec<u8>,
    pub dtmf_pt: Option<u8>,
}

pub fn sdp_offer(local: Ipv6Addr, rtp_port: u16, session_id: u64) -> String {
    [
        "v=0".to_string(),
        format!("o=- {session_id} 1 IN IP6 {local}"),
        "s=-".to_string(),
        format!("c=IN IP6 {local}"),
        "t=0 0".to_string(),
        format!("m=audio {rtp_port} RTP/AVP 104 102 105 103"),
        "b=AS:41".to_string(),
        "b=RS:0".to_string(),
        "b=RR:2500".to_string(),
        "a=rtpmap:104 AMR-WB/16000/1".to_string(),
        "a=fmtp:104 mode-change-capability=2;max-red=0".to_string(),
        "a=rtpmap:102 AMR/8000/1".to_string(),
        "a=fmtp:102 mode-change-capability=2;max-red=0".to_string(),
        "a=rtpmap:105 telephone-event/16000".to_string(),
        "a=fmtp:105 0-15".to_string(),
        "a=rtpmap:103 telephone-event/8000".to_string(),
        "a=fmtp:103 0-15".to_string(),
        "a=ptime:20".to_string(),
        "a=maxptime:240".to_string(),
        "a=sendrecv".to_string(),
        String::new(),
    ]
    .join("\r\n")
}

pub fn parse_audio_sdp(sdp: &str) -> Option<AudioSdp> {
    let mut session_conn: Option<Ipv6Addr> = None;
    let mut audio_conn: Option<Ipv6Addr> = None;
    let mut in_audio = false;
    let mut found = false;
    let mut port = 0u16;
    let mut pts = Vec::new();
    let mut rtpmap = HashMap::new();
    let mut fmtp = HashMap::new();
    let mut attrs = Vec::new();

    for raw_line in sdp.lines() {
        let line = raw_line.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix("c=IN IP6 ") {
            if let Ok(ip) = rest.trim().parse::<Ipv6Addr>() {
                if in_audio {
                    audio_conn = Some(ip);
                } else {
                    session_conn = Some(ip);
                }
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("m=") {
            if let Some(aud) = rest.strip_prefix("audio ") {
                if found {
                    in_audio = false;
                    continue;
                }
                let mut sp = aud.split_whitespace();
                port = sp.next()?.parse().ok()?;
                let _proto = sp.next()?;
                pts = sp.filter_map(|p| p.parse::<u8>().ok()).collect();
                in_audio = true;
                found = true;
            } else {
                in_audio = false;
            }
            continue;
        }
        if !in_audio {
            continue;
        }
        if let Some(a) = line.strip_prefix("a=") {
            attrs.push(a.to_string());
            if let Some(rm) = a.strip_prefix("rtpmap:") {
                if let Some((p, val)) = rm.split_once(' ') {
                    if let Ok(pt) = p.parse::<u8>() {
                        rtpmap.insert(pt, val.trim().to_string());
                    }
                }
            } else if let Some(fp) = a.strip_prefix("fmtp:") {
                if let Some((p, val)) = fp.split_once(' ') {
                    if let Ok(pt) = p.parse::<u8>() {
                        fmtp.insert(pt, val.trim().to_string());
                    }
                }
            }
        }
    }
    if !found {
        return None;
    }
    Some(AudioSdp { port, conn: audio_conn.or(session_conn), pts, rtpmap, fmtp, attrs })
}

pub fn sdp_answer(local: Ipv6Addr, rtp_port: u16, offer: &str, session_id: u64) -> Option<String> {
    let a = parse_audio_sdp(offer)?;
    let mut chosen: Option<(u8, u32)> = None;
    for (prefix, rate) in [("AMR-WB/16000", 16000u32), ("AMR/8000", 8000u32)] {
        if let Some(&pt) = a.pts.iter().find(|pt| {
            a.rtpmap
                .get(pt)
                .is_some_and(|v| v.to_ascii_uppercase().starts_with(prefix))
        }) {
            chosen = Some((pt, rate));
            break;
        }
    }
    let (pt, rate) = chosen?;
    let tel_want = format!("telephone-event/{rate}");
    let tel = a.pts.iter().copied().find(|p| {
        a.rtpmap
            .get(p)
            .is_some_and(|v| v.eq_ignore_ascii_case(&tel_want))
    });
    let mut l = vec![
        "v=0".to_string(),
        format!("o=- {session_id} 1 IN IP6 {local}"),
        "s=-".to_string(),
        format!("c=IN IP6 {local}"),
        "t=0 0".to_string(),
        match tel {
            Some(t) => format!("m=audio {rtp_port} RTP/AVP {pt} {t}"),
            None => format!("m=audio {rtp_port} RTP/AVP {pt}"),
        },
        format!("a=rtpmap:{pt} {}", a.rtpmap.get(&pt)?),
    ];
    if let Some(fp) = a.fmtp.get(&pt) {
        l.push(format!("a=fmtp:{pt} {fp}"));
    }
    if let Some(t) = tel {
        l.push(format!("a=rtpmap:{t} {}", a.rtpmap.get(&t)?));
        l.push(format!("a=fmtp:{t} 0-15"));
    }
    // RFC 3312 preconditions: tell IMS our local QoS is ready
    if a.attrs.iter().any(|x| x.starts_with("des:qos")) {
        l.push("a=curr:qos local sendrecv".to_string());
        l.push("a=curr:qos remote sendrecv".to_string());
        l.push("a=des:qos mandatory local sendrecv".to_string());
        l.push("a=des:qos optional remote sendrecv".to_string());
    }
    l.push("a=ptime:20".to_string());
    l.push("a=maxptime:240".to_string());
    l.push("a=sendrecv".to_string());
    l.push(String::new());
    Some(l.join("\r\n"))
}

pub fn extract_codecs(sdp: &str) -> HashMap<u8, (Codec, bool)> {
    let mut out = HashMap::new();
    let Some(a) = parse_audio_sdp(sdp) else { return out };
    for (&pt, m) in &a.rtpmap {
        let up = m.trim().to_ascii_uppercase();
        let clean = up.strip_suffix("/1").unwrap_or(&up);
        let codec = match clean {
            "AMR/8000" => Codec::AmrNb,
            "AMR-WB/16000" => Codec::AmrWb,
            _ => continue,
        };
        let aligned = a.fmtp.get(&pt).is_some_and(|f| f.contains("octet-align=1"));
        out.insert(pt, (codec, aligned));
    }
    out
}

/// Computes remote RTP target from the far side's SDP (`remote_sdp`) and the chosen
/// payload type in the negotiated answer (`chosen_sdp`).
pub fn extract_media_target(remote_sdp: &str, chosen_sdp: &str) -> Option<MediaTarget> {
    let remote = parse_audio_sdp(remote_sdp)?;
    let chosen = parse_audio_sdp(chosen_sdp)?;
    let codecs = extract_codecs(remote_sdp);
    // Pick the first payload type in `chosen` that maps to a supported AMR codec in `remote`
    let pt = chosen
        .pts
        .iter()
        .copied()
        .find(|p| codecs.contains_key(p))
        .or_else(|| remote.pts.iter().copied().find(|p| codecs.contains_key(p)))?;
    let (codec, octet_aligned) = *codecs.get(&pt)?;
    let addr = remote.conn?;
    let modes = remote
        .fmtp
        .get(&pt)
        .and_then(|fp| extract_mode_set(fp))
        .unwrap_or_default();
    let tel_want = format!("telephone-event/{}", codec.rate());
    let dtmf_pt = remote.pts.iter().copied().find(|p| {
        remote
            .rtpmap
            .get(p)
            .is_some_and(|v| v.eq_ignore_ascii_case(&tel_want))
    });
    Some(MediaTarget {
        addr,
        port: remote.port,
        pt,
        codec,
        octet_aligned,
        modes,
        dtmf_pt,
    })
}

fn extract_mode_set(fmtp: &str) -> Option<Vec<u8>> {
    let idx = fmtp.find("mode-set=")?;
    let rest = &fmtp[idx + 9..];
    let token = rest.split([';', ' ']).next()?;
    let modes: Vec<u8> = token.split(',').filter_map(|n| n.trim().parse().ok()).collect();
    if modes.is_empty() { None } else { Some(modes) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_emergency_numbers_with_formatting() {
        for n in ["110", "118", "119", "112", "911", " 1-1-9 ", "+81-110", "+81119"] {
            assert!(is_emergency(n), "{n} must be blocked");
        }
        for n in ["117", "111", "09012345678", "+819012345678", "0311001190"] {
            assert!(!is_emergency(n), "{n} must be allowed");
        }
    }

    #[test]
    fn parses_folded_headers_and_params() {
        let raw = b"SIP/2.0 401 X\r\nCSeq: 1 REGISTER\r\nWWW-Authenticate: Digest realm=\"r\",\r\n nonce=\"a==\", algorithm=AKAv1-MD5, qop=\"auth,auth-int\"\r\n\r\n";
        let msg = SipMessage::parse(raw).unwrap();
        assert_eq!(msg.status_code(), Some(401));
        assert_eq!(msg.cseq_num(), Some(1));
        let p = parse_params(msg.first_header("www-authenticate").unwrap());
        assert_eq!(p.get("realm").map(|s| s.as_str()), Some("r"));
        assert_eq!(p.get("nonce").map(|s| s.as_str()), Some("a=="));
        assert_eq!(p.get("algorithm").map(|s| s.as_str()), Some("AKAv1-MD5"));
        assert_eq!(p.get("qop").map(|s| s.as_str()), Some("auth,auth-int"));
    }

    #[test]
    fn chooses_highest_q_security_server() {
        let lines = vec![
            "ipsec-3gpp;q=0.1;alg=hmac-md5-96;spi-c=1;spi-s=2;port-c=3;port-s=4, \
             ipsec-3gpp; q=0.9; alg=hmac-sha-1-96; ealg=aes-cbc; spi-c=5;spi-s=6;port-c=7;port-s=8"
                .to_string(),
        ];
        let s = choose_security_server(&lines).unwrap();
        assert_eq!(s.spi_s, 6);
        assert_eq!(s.ealg, CipherAlg::AesCbc);
        assert_eq!(s.alg, IntegrityAlg::HmacSha196);
        assert!(choose_security_server(&["tls;q=1".to_string()]).is_none());
    }

    #[test]
    fn sdp_negotiation_and_media_target() {
        let offer = "v=0\r\nc=IN IP6 2001:db8::5\r\nm=audio 4000 RTP/AVP 102 98 96\r\n\
            a=rtpmap:102 AMR/8000\r\na=fmtp:102 mode-set=0,2,4,7\r\n\
            a=rtpmap:98 AMR-WB/16000/1\r\na=fmtp:98 octet-align=1; mode-set=0,1,2\r\n\
            a=rtpmap:96 telephone-event/16000\r\na=des:qos mandatory local sendrecv\r\n";
        let ans = sdp_answer("::1".parse().unwrap(), 50004, offer, 1).unwrap();
        assert!(ans.contains("m=audio 50004 RTP/AVP 98 96"));
        assert!(ans.contains("octet-align=1"));
        assert!(ans.contains("a=curr:qos local sendrecv"));
        let target = extract_media_target(offer, &ans).unwrap();
        assert_eq!(target.addr, "2001:db8::5".parse::<Ipv6Addr>().unwrap());
        assert_eq!(target.port, 4000);
        assert_eq!(target.pt, 98);
        assert_eq!(target.codec, Codec::AmrWb);
        assert!(target.octet_aligned);
        assert_eq!(target.modes, vec![0, 1, 2]);
        assert_eq!(target.dtmf_pt, Some(96));
    }

    #[test]
    fn caller_number_prefers_pai_and_hides_anonymous() {
        let mut h = HashMap::new();
        h.insert("from".into(), vec!["\"Anon\" <sip:anonymous@anonymous.invalid>;tag=1".into()]);
        h.insert("p-asserted-identity".into(), vec!["<sip:+819011112222@ims.test>, <tel:+819011112222>".into()]);
        assert_eq!(extract_caller_number(&h), "+819011112222");

        h.remove("p-asserted-identity");
        assert_eq!(extract_caller_number(&h), "");
    }
}
