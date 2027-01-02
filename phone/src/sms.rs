//! 3GPP TS 24.011 / TS 23.040 SMS over IMS (RP-DATA / RP-ACK / RP-ERROR + TPDU) codec.

/// Decoded MT-SMS received inside an RP-DATA (network -> MS) payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncomingSms {
    pub rp_mr: u8,
    pub smsc: String,
    pub sender: String,
    pub text: String,
    pub timestamp: String,
}

/// Parsed RPDU received from the IMS network via `SIP MESSAGE`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RpEvent {
    Deliver(IncomingSms),
    Ack { rp_mr: u8 },
    Error { rp_mr: u8, cause: u8 },
}

/// Extracts the SC address from a USIM `EF_SMSP` (0x6F42) record (TS 31.102 §4.2.12).
/// The last 28 bytes hold: params_ind(1), tp_da(12), sc_addr(12), pid(1), dcs(1), vp(1).
pub fn parse_smsp_smsc(record: &[u8]) -> Option<String> {
    if record.len() < 28 {
        return None;
    }
    let tail = &record[record.len() - 28..];
    let params_ind = tail[0];
    // Bit 1 (mask 0x02) == 0 means TP-SC Address is present.
    if (params_ind & 0x02) != 0 {
        return None;
    }
    let sc = &tail[13..25];
    let (addr, _) = decode_rp_addr(sc)?;
    if addr.is_empty() { None } else { Some(addr) }
}

/// Parses an RPDU sent from the network to the MS.
pub fn parse_rp_from_network(raw: &[u8]) -> Option<RpEvent> {
    let mti = *raw.first()? & 0x07;
    let rp_mr = *raw.get(1)?;
    match mti {
        // RP-DATA (network -> MS)
        0x01 => {
            let mut off = 2;
            let (smsc, n_oa) = decode_rp_addr(raw.get(off..)?)?;
            off += n_oa;
            let (_da, n_da) = decode_rp_addr(raw.get(off..)?)?;
            off += n_da;
            let ud_len = *raw.get(off)? as usize;
            off += 1;
            let tpdu = raw.get(off..off + ud_len)?;
            let (sender, text, timestamp) = decode_sms_deliver(tpdu)?;
            Some(RpEvent::Deliver(IncomingSms { rp_mr, smsc, sender, text, timestamp }))
        }
        // RP-ACK (network -> MS)
        0x03 => Some(RpEvent::Ack { rp_mr }),
        // RP-ERROR (network -> MS)
        0x05 => {
            let cause = match raw.get(2).copied() {
                Some(len) if len >= 1 => raw.get(3).copied().unwrap_or(0) & 0x7F,
                _ => 0,
            };
            Some(RpEvent::Error { rp_mr, cause })
        }
        _ => None,
    }
}

/// Encodes `RP-ACK` (MS -> network) for an incoming MT-SMS.
pub fn encode_rp_ack(rp_mr: u8) -> Vec<u8> {
    vec![0x02, rp_mr]
}

/// Encodes `RP-ERROR` (MS -> network) for an unreadable incoming MT-SMS.
pub fn encode_rp_error(rp_mr: u8, cause: u8) -> Vec<u8> {
    vec![0x04, rp_mr, 0x01, cause & 0x7F]
}

/// Encodes an MO-SMS `RP-DATA` (MS -> network) wrapping an `SMS-SUBMIT` TPDU.
/// Uses GSM 7-bit when all characters fit, otherwise UCS-2 (UTF-16BE).
pub fn encode_mo_rp_data(
    rp_mr: u8,
    tp_mr: u8,
    smsc: &str,
    dest: &str,
    text: &str,
) -> Result<Vec<u8>, &'static str> {
    let tpdu = encode_sms_submit(tp_mr, dest, text)?;
    if tpdu.len() > 232 {
        return Err("sms_too_long");
    }
    let mut out = Vec::with_capacity(4 + 12 + tpdu.len());
    out.push(0x00); // RP-DATA (MS -> network)
    out.push(rp_mr);
    out.push(0x00); // RP-Originator-Address (empty for MS -> network)
    let da = if smsc.is_empty() {
        vec![0x00]
    } else {
        encode_rp_addr(smsc)?
    };
    out.extend_from_slice(&da);
    out.push(tpdu.len() as u8);
    out.extend_from_slice(&tpdu);
    Ok(out)
}

fn encode_sms_submit(tp_mr: u8, dest: &str, text: &str) -> Result<Vec<u8>, &'static str> {
    let da = encode_tp_addr(dest)?;
    let (dcs, udl, ud) = if let Some((packed, septets)) = encode_gsm7(text) {
        if septets > 160 {
            return Err("sms_too_long");
        }
        (0x00u8, septets as u8, packed)
    } else {
        let ucs2 = encode_ucs2(text);
        if ucs2.len() > 140 {
            return Err("sms_too_long");
        }
        (0x08u8, ucs2.len() as u8, ucs2)
    };
    let mut out = Vec::with_capacity(5 + da.len() + ud.len());
    out.push(0x01); // MTI = SMS-SUBMIT, no VPF, no SRR, no UDHI
    out.push(tp_mr);
    out.extend_from_slice(&da);
    out.push(0x00); // TP-PID
    out.push(dcs);
    out.push(udl);
    out.extend_from_slice(&ud);
    Ok(out)
}

fn decode_sms_deliver(tpdu: &[u8]) -> Option<(String, String, String)> {
    let fo = *tpdu.first()?;
    let udhi = (fo & 0x40) != 0;
    let mut off = 1;
    let (sender, n_oa) = decode_tp_addr(tpdu.get(off..)?)?;
    off += n_oa;
    let _pid = *tpdu.get(off)?;
    off += 1;
    let dcs = *tpdu.get(off)?;
    off += 1;
    let scts = tpdu.get(off..off + 7)?;
    let timestamp = decode_tp_scts(scts);
    off += 7;
    let udl = *tpdu.get(off)? as usize;
    off += 1;
    let ud = tpdu.get(off..)?;

    let alphabet = match dcs & 0xF0 {
        0xF0 => {
            if (dcs & 0x04) != 0 { 1 } else { 0 }
        }
        0xC0 | 0xD0 => 0,
        0xE0 => 2,
        _ => match (dcs >> 2) & 0x03 {
            0 => 0, // GSM 7-bit
            1 => 1, // 8-bit
            2 => 2, // UCS-2
            _ => 0,
        },
    };

    let text = match alphabet {
        0 => {
            let skip = if udhi && !ud.is_empty() {
                let hdr_bytes = 1 + ud[0] as usize;
                (hdr_bytes * 8).div_ceil(7)
            } else {
                0
            };
            decode_gsm7(ud, udl, skip)
        }
        1 => {
            let start = if udhi && !ud.is_empty() { (1 + ud[0] as usize).min(ud.len()) } else { 0 };
            let end = udl.min(ud.len());
            let slice = if start <= end { &ud[start..end] } else { &[] };
            String::from_utf8_lossy(slice).into_owned()
        }
        _ => {
            let start = if udhi && !ud.is_empty() { (1 + ud[0] as usize).min(ud.len()) } else { 0 };
            let end = udl.min(ud.len());
            let slice = if start <= end { &ud[start..end] } else { &[] };
            decode_ucs2(slice)
        }
    };

    Some((sender, text, timestamp))
}

fn clean_bcd_digits(num: &str) -> Result<(bool, String), &'static str> {
    let t = num.trim();
    let (intl, rest) = match t.strip_prefix('+') {
        Some(r) => (true, r),
        None => (false, t),
    };
    let digits: String = rest.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || digits.len() > 20 {
        return Err("invalid_number");
    }
    Ok((intl, digits))
}

fn encode_bcd(digits: &str) -> Vec<u8> {
    let bytes = digits.as_bytes();
    let mut out = Vec::with_capacity(bytes.len().div_ceil(2));
    for chunk in bytes.chunks(2) {
        let lo = chunk[0] - b'0';
        let hi = if chunk.len() == 2 { chunk[1] - b'0' } else { 0x0F };
        out.push(lo | (hi << 4));
    }
    out
}

fn decode_bcd(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let lo = b & 0x0F;
        if lo <= 9 {
            s.push((b'0' + lo) as char);
        } else if lo == 0x0F {
            break;
        }
        let hi = (b >> 4) & 0x0F;
        if hi <= 9 {
            s.push((b'0' + hi) as char);
        } else if hi == 0x0F {
            break;
        }
    }
    s
}

/// Encodes an RP-level LV address (`len_bytes, ton_npi, bcd...`).
pub fn encode_rp_addr(num: &str) -> Result<Vec<u8>, &'static str> {
    let (intl, digits) = clean_bcd_digits(num)?;
    let bcd = encode_bcd(&digits);
    let mut out = Vec::with_capacity(2 + bcd.len());
    out.push((1 + bcd.len()) as u8);
    out.push(if intl { 0x91 } else { 0x81 });
    out.extend_from_slice(&bcd);
    Ok(out)
}

/// Decodes an RP-level LV address, returning `(number, bytes_consumed)`.
pub fn decode_rp_addr(b: &[u8]) -> Option<(String, usize)> {
    let len = *b.first()? as usize;
    if len == 0 {
        return Some((String::new(), 1));
    }
    if b.len() < 1 + len {
        return None;
    }
    let ton_npi = b[1];
    let digits = decode_bcd(&b[2..1 + len]);
    let intl = (ton_npi & 0x70) == 0x10;
    let addr = if intl && !digits.is_empty() { format!("+{digits}") } else { digits };
    Some((addr, 1 + len))
}

/// Encodes a TP-level address (`digit_count, ton_npi, bcd...`).
pub fn encode_tp_addr(num: &str) -> Result<Vec<u8>, &'static str> {
    let (intl, digits) = clean_bcd_digits(num)?;
    let bcd = encode_bcd(&digits);
    let mut out = Vec::with_capacity(2 + bcd.len());
    out.push(digits.len() as u8);
    out.push(if intl { 0x91 } else { 0x81 });
    out.extend_from_slice(&bcd);
    Ok(out)
}

/// Decodes a TP-level address (including alphanumeric sender IDs).
pub fn decode_tp_addr(b: &[u8]) -> Option<(String, usize)> {
    let addr_len = *b.first()? as usize;
    let ton_npi = *b.get(1)?;
    let byte_len = addr_len.div_ceil(2);
    if b.len() < 2 + byte_len {
        return None;
    }
    let raw = &b[2..2 + byte_len];
    let ton = ton_npi & 0x70;
    let addr = if ton == 0x50 {
        // Alphanumeric: addr_len is number of semi-octets (4-bit nibbles)
        let septets = (addr_len * 4) / 7;
        decode_gsm7(raw, septets, 0)
    } else {
        let mut d = decode_bcd(raw);
        if d.len() > addr_len {
            d.truncate(addr_len);
        }
        if ton == 0x10 && !d.is_empty() {
            format!("+{d}")
        } else {
            d
        }
    };
    Some((addr, 2 + byte_len))
}

fn decode_tp_scts(b: &[u8]) -> String {
    if b.len() < 7 {
        return String::new();
    }
    let swap = |x: u8| -> i32 { ((x & 0x0F) as i32) * 10 + ((x >> 4) as i32) };
    let yy = swap(b[0]);
    let mm = swap(b[1]);
    let dd = swap(b[2]);
    let hh = swap(b[3]);
    let mi = swap(b[4]);
    let ss = swap(b[5]);
    let tz_neg = (b[6] & 0x08) != 0;
    let tz_q = ((b[6] & 0x07) as i32) * 10 + ((b[6] >> 4) as i32);
    let tz_min = tz_q * 15;
    let sign = if tz_neg { '-' } else { '+' };
    format!(
        "20{yy:02}-{mm:02}-{dd:02}T{hh:02}:{mi:02}:{ss:02}{sign}{:02}:{:02}",
        tz_min / 60,
        tz_min % 60
    )
}

const GSM7_BASIC: &[char; 128] = &[
    '@', '£', '$', '¥', 'è', 'é', 'ù', 'ì', 'ò', 'Ç', '\n', 'Ø', 'ø', '\r', 'Å', 'å',
    'Δ', '_', 'Φ', 'Γ', 'Λ', 'Ω', 'Π', 'Ψ', 'Σ', 'Θ', 'Ξ', '\x1b', 'Æ', 'æ', 'ß', 'É',
    ' ', '!', '"', '#', '¤', '%', '&', '\'', '(', ')', '*', '+', ',', '-', '.', '/',
    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', ':', ';', '<', '=', '>', '?',
    '¡', 'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K', 'L', 'M', 'N', 'O',
    'P', 'Q', 'R', 'S', 'T', 'U', 'V', 'W', 'X', 'Y', 'Z', 'Ä', 'Ö', 'Ñ', 'Ü', '§',
    '¿', 'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o',
    'p', 'q', 'r', 's', 't', 'u', 'v', 'w', 'x', 'y', 'z', 'ä', 'ö', 'ñ', 'ü', 'à',
];

fn gsm7_ext_decode(code: u8) -> char {
    match code {
        0x0A => '\x0c',
        0x14 => '^',
        0x28 => '{',
        0x29 => '}',
        0x2F => '\\',
        0x3C => '[',
        0x3D => '~',
        0x3E => ']',
        0x40 => '|',
        0x65 => '€',
        _ => ' ',
    }
}

fn gsm7_ext_encode(c: char) -> Option<u8> {
    Some(match c {
        '^' => 0x14,
        '{' => 0x28,
        '}' => 0x29,
        '\\' => 0x2F,
        '[' => 0x3C,
        '~' => 0x3D,
        ']' => 0x3E,
        '|' => 0x40,
        '€' => 0x65,
        _ => return None,
    })
}

/// Unpacks GSM 7-bit packed septets, skipping `skip_septets` (for UDH).
pub fn decode_gsm7(packed: &[u8], total_septets: usize, skip_septets: usize) -> String {
    let mut out = String::new();
    let mut esc = false;
    let total_bits = packed.len() * 8;
    for i in skip_septets..total_septets {
        let bit_pos = i * 7;
        if bit_pos + 7 > total_bits {
            break;
        }
        let byte_idx = bit_pos / 8;
        let bit_off = bit_pos % 8;
        let mut val = packed[byte_idx] >> bit_off;
        if bit_off > 1 && byte_idx + 1 < packed.len() {
            val |= packed[byte_idx + 1] << (8 - bit_off);
        }
        val &= 0x7F;
        if esc {
            out.push(gsm7_ext_decode(val));
            esc = false;
        } else if val == 0x1B {
            esc = true;
        } else {
            out.push(GSM7_BASIC[val as usize]);
        }
    }
    out
}

/// Packs text as GSM 7-bit if every character fits; returns `(packed_bytes, septet_count)`.
pub fn encode_gsm7(text: &str) -> Option<(Vec<u8>, usize)> {
    let mut septets = Vec::with_capacity(text.len());
    for c in text.chars() {
        if let Some(pos) = GSM7_BASIC.iter().position(|&g| g == c && g != '\x1b') {
            septets.push(pos as u8);
        } else if let Some(ext) = gsm7_ext_encode(c) {
            septets.push(0x1B);
            septets.push(ext);
        } else {
            return None;
        }
    }
    let count = septets.len();
    let mut packed = vec![0u8; (count * 7).div_ceil(8)];
    for (i, &s) in septets.iter().enumerate() {
        let bit_pos = i * 7;
        let byte_idx = bit_pos / 8;
        let bit_off = bit_pos % 8;
        packed[byte_idx] |= s << bit_off;
        if bit_off > 1 && byte_idx + 1 < packed.len() {
            packed[byte_idx + 1] |= s >> (8 - bit_off);
        }
    }
    Some((packed, count))
}

pub fn decode_ucs2(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

pub fn encode_ucs2(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() * 2);
    for u in text.encode_utf16() {
        out.extend_from_slice(&u.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gsm7_roundtrip_ascii_and_ext() {
        for s in ["hello", "Test 123!", "€10 [ok]\nbye"] {
            let (p, n) = encode_gsm7(s).expect("gsm7");
            assert_eq!(decode_gsm7(&p, n, 0), s);
        }
        assert!(encode_gsm7("こんにちは").is_none());
    }

    #[test]
    fn mo_and_mt_japanese_ucs2_roundtrip() {
        let rp = encode_mo_rp_data(0x07, 0x11, "+819044440000", "09012345678", "テストSMS").unwrap();
        assert_eq!(rp[0], 0x00);
        assert_eq!(rp[1], 0x07);
        assert_eq!(rp[2], 0x00);
        let (smsc, n) = decode_rp_addr(&rp[3..]).unwrap();
        assert_eq!(smsc, "+819044440000");
        let ud_len = rp[3 + n] as usize;
        let tpdu = &rp[3 + n + 1..3 + n + 1 + ud_len];
        assert_eq!(tpdu[0], 0x01); // SMS-SUBMIT
        let (da, nd) = decode_tp_addr(&tpdu[2..]).unwrap();
        assert_eq!(da, "09012345678");
        assert_eq!(tpdu[2 + nd + 1], 0x08); // UCS-2
        let udl = tpdu[2 + nd + 2] as usize;
        assert_eq!(decode_ucs2(&tpdu[2 + nd + 3..2 + nd + 3 + udl]), "テストSMS");
    }

    #[test]
    fn parse_mt_rp_data_gsm7_and_udh_ucs2() {
        // Build MT RP-DATA (GSM-7)
        let (ud, udl) = encode_gsm7("Hello!").unwrap();
        let mut tpdu = vec![0x04]; // SMS-DELIVER
        tpdu.extend_from_slice(&encode_tp_addr("+819011112222").unwrap());
        tpdu.push(0x00); // PID
        tpdu.push(0x00); // DCS GSM-7
        tpdu.extend_from_slice(&[0x72, 0x10, 0x10, 0x61, 0x05, 0x00, 0x63]); // 2027-01-01T16:50:00+09:00
        tpdu.push(udl as u8);
        tpdu.extend_from_slice(&ud);

        let mut rp = vec![0x01, 0x2A];
        rp.extend_from_slice(&encode_rp_addr("+819044440000").unwrap());
        rp.push(0x00);
        rp.push(tpdu.len() as u8);
        rp.extend_from_slice(&tpdu);

        let RpEvent::Deliver(m) = parse_rp_from_network(&rp).unwrap() else {
            panic!("expected Deliver");
        };
        assert_eq!(m.rp_mr, 0x2A);
        assert_eq!(m.smsc, "+819044440000");
        assert_eq!(m.sender, "+819011112222");
        assert_eq!(m.text, "Hello!");
        assert_eq!(m.timestamp, "2027-01-01T16:50:00+09:00");
        assert_eq!(encode_rp_ack(m.rp_mr), vec![0x02, 0x2A]);

        // Build MT RP-DATA (UCS-2 with UDH)
        let body = encode_ucs2("あ");
        let mut ud2 = vec![0x05, 0x00, 0x03, 0x42, 0x01, 0x01];
        ud2.extend_from_slice(&body);
        let mut tpdu2 = vec![0x44]; // SMS-DELIVER + UDHI
        tpdu2.extend_from_slice(&encode_tp_addr("+819011112222").unwrap());
        tpdu2.push(0x00);
        tpdu2.push(0x08); // UCS-2
        tpdu2.extend_from_slice(&[0x72, 0x10, 0x10, 0x61, 0x05, 0x00, 0x63]);
        tpdu2.push(ud2.len() as u8);
        tpdu2.extend_from_slice(&ud2);

        let mut rp2 = vec![0x01, 0x05, 0x00, 0x00, tpdu2.len() as u8];
        rp2.extend_from_slice(&tpdu2);
        let RpEvent::Deliver(m2) = parse_rp_from_network(&rp2).unwrap() else {
            panic!("expected Deliver");
        };
        assert_eq!(m2.text, "あ");
    }

    #[test]
    fn parse_rp_ack_and_error() {
        assert_eq!(parse_rp_from_network(&[0x03, 0x09]), Some(RpEvent::Ack { rp_mr: 0x09 }));
        assert_eq!(
            parse_rp_from_network(&[0x05, 0x0B, 0x01, 0x29]),
            Some(RpEvent::Error { rp_mr: 0x0B, cause: 0x29 })
        );
    }

    #[test]
    fn parse_smsp_record() {
        let mut rec = vec![0xFF; 53];
        let tail = 53 - 28;
        rec[tail] = 0b1111_1101; // bit 1 = 0 -> SC address present
        let sc = encode_rp_addr("+819044440000").unwrap();
        rec[tail + 13..tail + 13 + sc.len()].copy_from_slice(&sc);
        assert_eq!(parse_smsp_smsc(&rec).as_deref(), Some("+819044440000"));
        rec[tail] = 0xFF;
        assert_eq!(parse_smsp_smsc(&rec), None);
    }

    #[test]
    fn decode_alphanumeric_sender() {
        // 7-char "KDDI" = 4 chars * 7 bits = 28 bits = 7 semi-octets (0x07), TON=0x50
        let (packed, _) = encode_gsm7("KDDI").unwrap();
        let mut b = vec![7, 0xD0]; // TON=101 (0x50), NPI=0000
        b.extend_from_slice(&packed);
        assert_eq!(decode_tp_addr(&b).unwrap().0, "KDDI");
    }
}
