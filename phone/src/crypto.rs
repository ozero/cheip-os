use aes::cipher::{BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use aes::Aes128;
use md5::{Digest as _, Md5};
use sha1::Sha1;
use std::collections::HashMap;
use std::net::Ipv6Addr;

pub fn random_bytes(buf: &mut [u8]) {
    getrandom::getrandom(buf).expect("OS random unavailable");
}

pub fn random_hex(nbytes: usize) -> String {
    let mut b = vec![0u8; nbytes];
    random_bytes(&mut b);
    hex_encode(&b)
}

pub fn random_u32() -> u32 {
    let mut b = [0u8; 4];
    random_bytes(&mut b);
    u32::from_be_bytes(b)
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn hmac_sha1(key: &[u8], data: &[u8]) -> [u8; 20] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        let d = Sha1::digest(key);
        k[..20].copy_from_slice(&d);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let mut inner = Sha1::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha1::new();
    outer.update(opad);
    outer.update(inner_hash);
    let out = outer.finalize();
    let mut res = [0u8; 20];
    res.copy_from_slice(&out);
    res
}

fn hmac_md5(key: &[u8], data: &[u8]) -> [u8; 16] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        let d = Md5::digest(key);
        k[..16].copy_from_slice(&d);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let mut inner = Md5::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Md5::new();
    outer.update(opad);
    outer.update(inner_hash);
    let out = outer.finalize();
    let mut res = [0u8; 16];
    res.copy_from_slice(&out);
    res
}

fn aes_128_cbc_encrypt(key: &[u8; 16], iv: &[u8; 16], plain: &[u8]) -> Vec<u8> {
    assert_eq!(plain.len() % 16, 0);
    let cipher = Aes128::new(key.into());
    let mut out = Vec::with_capacity(plain.len());
    let mut prev = *iv;
    for chunk in plain.chunks_exact(16) {
        let mut block = [0u8; 16];
        for i in 0..16 {
            block[i] = chunk[i] ^ prev[i];
        }
        cipher.encrypt_block((&mut block).into());
        out.extend_from_slice(&block);
        prev = block;
    }
    out
}

fn aes_128_cbc_decrypt(key: &[u8; 16], iv: &[u8; 16], ct: &[u8]) -> Option<Vec<u8>> {
    if ct.len() % 16 != 0 {
        return None;
    }
    let cipher = Aes128::new(key.into());
    let mut out = Vec::with_capacity(ct.len());
    let mut prev = *iv;
    for chunk in ct.chunks_exact(16) {
        let mut block = [0u8; 16];
        block.copy_from_slice(chunk);
        cipher.decrypt_block((&mut block).into());
        for i in 0..16 {
            block[i] ^= prev[i];
        }
        out.extend_from_slice(&block);
        prev.copy_from_slice(chunk);
    }
    Some(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IntegrityAlg {
    HmacSha196,
    HmacMd596,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CipherAlg {
    AesCbc,
    Null,
}

/// Userspace IPsec ESP (RFC 4303) in transport mode carrying UDP (next header 17).
#[derive(Clone)]
pub struct Esp {
    alg: IntegrityAlg,
    ealg: CipherAlg,
    auth_key: Vec<u8>,
    ck: [u8; 16],
    seq: HashMap<u32, u32>,
}

impl Esp {
    pub fn new(alg: IntegrityAlg, ealg: CipherAlg, ck: &[u8], ik: &[u8]) -> Option<Self> {
        if ck.len() < 16 || ik.len() < 16 {
            return None;
        }
        let mut auth_key = ik[..16].to_vec();
        if alg == IntegrityAlg::HmacSha196 {
            // 3GPP TS 33.203: IK (16 bytes) zero-padded to 20 bytes for HMAC-SHA-1-96
            auth_key.extend_from_slice(&[0u8; 4]);
        }
        let mut ck16 = [0u8; 16];
        ck16.copy_from_slice(&ck[..16]);
        Some(Self { alg, ealg, auth_key, ck: ck16, seq: HashMap::new() })
    }

    fn icv12(&self, data: &[u8]) -> [u8; 12] {
        let mut out = [0u8; 12];
        match self.alg {
            IntegrityAlg::HmacSha196 => out.copy_from_slice(&hmac_sha1(&self.auth_key, data)[..12]),
            IntegrityAlg::HmacMd596 => out.copy_from_slice(&hmac_md5(&self.auth_key, data)[..12]),
        }
        out
    }

    pub fn seal(&mut self, spi: u32, inner_udp: &[u8]) -> Vec<u8> {
        let seq = {
            let e = self.seq.entry(spi).or_insert(0);
            *e = e.wrapping_add(1);
            *e
        };
        let block = match self.ealg {
            CipherAlg::AesCbc => 16usize,
            CipherAlg::Null => 4usize,
        };
        let pad_len = (block - ((inner_udp.len() + 2) % block)) % block;
        let mut payload = Vec::with_capacity(inner_udp.len() + pad_len + 2);
        payload.extend_from_slice(inner_udp);
        for b in 1..=(pad_len as u8) {
            payload.push(b);
        }
        payload.push(pad_len as u8);
        payload.push(17); // UDP next header

        let body = match self.ealg {
            CipherAlg::AesCbc => {
                let mut iv = [0u8; 16];
                random_bytes(&mut iv);
                let ct = aes_128_cbc_encrypt(&self.ck, &iv, &payload);
                let mut v = Vec::with_capacity(16 + ct.len());
                v.extend_from_slice(&iv);
                v.extend_from_slice(&ct);
                v
            }
            CipherAlg::Null => payload,
        };

        let mut pkt = Vec::with_capacity(8 + body.len() + 12);
        pkt.extend_from_slice(&spi.to_be_bytes());
        pkt.extend_from_slice(&seq.to_be_bytes());
        pkt.extend_from_slice(&body);
        let icv = self.icv12(&pkt);
        pkt.extend_from_slice(&icv);
        pkt
    }

    /// Returns `(spi, inner_payload, next_header)` if integrity and padding are valid.
    pub fn open(&self, pkt: &[u8]) -> Option<(u32, Vec<u8>, u8)> {
        if pkt.len() < 8 + 2 + 12 {
            return None;
        }
        let (body, icv) = pkt.split_at(pkt.len() - 12);
        if !ct_eq(&self.icv12(body), icv) {
            return None;
        }
        let spi = u32::from_be_bytes(body[0..4].try_into().ok()?);
        let enc = &body[8..];
        let plain = match self.ealg {
            CipherAlg::AesCbc => {
                if enc.len() < 32 {
                    return None;
                }
                let iv: [u8; 16] = enc[0..16].try_into().ok()?;
                aes_128_cbc_decrypt(&self.ck, &iv, &enc[16..])?
            }
            CipherAlg::Null => enc.to_vec(),
        };
        if plain.len() < 2 {
            return None;
        }
        let pad_len = plain[plain.len() - 2] as usize;
        let next_hdr = plain[plain.len() - 1];
        if pad_len + 2 > plain.len() {
            return None;
        }
        let inner_len = plain.len() - 2 - pad_len;
        Some((spi, plain[..inner_len].to_vec(), next_hdr))
    }
}

/// IPv6 UDP checksum (RFC 2460). Returns 0xFFFF instead of 0x0000 per RFC.
pub fn ipv6_udp_checksum(src: Ipv6Addr, dst: Ipv6Addr, udp: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let add_slice = |s: &[u8], acc: &mut u32| {
        let mut i = 0;
        while i + 1 < s.len() {
            *acc += u16::from_be_bytes([s[i], s[i + 1]]) as u32;
            i += 2;
        }
        if i < s.len() {
            *acc += (s[i] as u32) << 8;
        }
    };
    add_slice(&src.octets(), &mut sum);
    add_slice(&dst.octets(), &mut sum);
    let len_be = (udp.len() as u32).to_be_bytes();
    add_slice(&len_be, &mut sum);
    sum += 17u32; // next header UDP
    add_slice(udp, &mut sum);
    while (sum >> 16) != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    let res = !(sum as u16);
    if res == 0 { 0xFFFF } else { res }
}

/// Builds a complete UDP datagram (header with checksum + payload) ready for ESP.
pub fn build_udp_v6(src: Ipv6Addr, dst: Ipv6Addr, src_port: u16, dst_port: u16, payload: &[u8]) -> Vec<u8> {
    let len = (8 + payload.len()) as u16;
    let mut u = Vec::with_capacity(8 + payload.len());
    u.extend_from_slice(&src_port.to_be_bytes());
    u.extend_from_slice(&dst_port.to_be_bytes());
    u.extend_from_slice(&len.to_be_bytes());
    u.extend_from_slice(&[0u8, 0u8]);
    u.extend_from_slice(payload);
    let csum = ipv6_udp_checksum(src, dst, &u);
    u[6..8].copy_from_slice(&csum.to_be_bytes());
    u
}

/// HTTP/SIP Digest MD5 response (RFC 2617 / RFC 3310 AKAv1-MD5).
pub fn digest_md5(
    user: &str,
    realm: &str,
    secret: &[u8],
    uri: &str,
    nonce: &str,
    qop: Option<&str>,
    cnonce: &str,
    method: &str,
) -> String {
    let mut a1_in = Vec::with_capacity(user.len() + realm.len() + secret.len() + 2);
    a1_in.extend_from_slice(user.as_bytes());
    a1_in.push(b':');
    a1_in.extend_from_slice(realm.as_bytes());
    a1_in.push(b':');
    a1_in.extend_from_slice(secret);
    let a1 = hex_encode(&Md5::digest(&a1_in));
    let a2 = hex_encode(&Md5::digest(format!("{method}:{uri}").as_bytes()));
    let resp_in = match qop {
        Some(q) => format!("{a1}:{nonce}:00000001:{cnonce}:{q}:{a2}"),
        None => format!("{a1}:{nonce}:{a2}"),
    };
    hex_encode(&Md5::digest(resp_in.as_bytes()))
}

#[derive(Debug, PartialEq, Eq)]
pub enum AkaAnswer {
    Ok { res: Vec<u8>, ck: Vec<u8>, ik: Vec<u8> },
    Sync { auts: Vec<u8> },
}

/// Parses USIM/ISIM AUTHENTICATE response (TS 31.102 / TS 31.103).
pub fn parse_aka_answer(d: &[u8]) -> Option<AkaAnswer> {
    if d.len() < 2 {
        return None;
    }
    let mut parts: Vec<Vec<u8>> = Vec::new();
    let mut i = 1;
    while i < d.len() {
        let len = d[i] as usize;
        if i + 1 + len > d.len() {
            return None;
        }
        parts.push(d[i + 1..i + 1 + len].to_vec());
        i += 1 + len;
    }
    match d[0] {
        0xDB if parts.len() >= 3 => Some(AkaAnswer::Ok {
            res: parts[0].clone(),
            ck: parts[1].clone(),
            ik: parts[2].clone(),
        }),
        0xDC if !parts.is_empty() => Some(AkaAnswer::Sync { auts: parts[0].clone() }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digest_matches_rfc2617_vector() {
        let got = digest_md5(
            "Mufasa",
            "testrealm@host.com",
            b"Circle Of Life",
            "/dir/index.html",
            "dcd98b7102dd2f0e8b11d0f600bfb0c093",
            Some("auth"),
            "0a4f113b",
            "GET",
        );
        assert_eq!(got, "6629fae49393a05397450978507c4ef1");
    }

    #[test]
    fn esp_roundtrip_and_tamper_detection() {
        for alg in [IntegrityAlg::HmacSha196, IntegrityAlg::HmacMd596] {
            for ealg in [CipherAlg::AesCbc, CipherAlg::Null] {
                let mut esp = Esp::new(alg, ealg, &[b'c'; 16], &[b'i'; 16]).unwrap();
                for n in 0..40 {
                    let msg = vec![b'z'; n];
                    let sealed = esp.seal(77, &msg);
                    let opened = esp.open(&sealed).expect("valid ESP must open");
                    assert_eq!(opened, (77, msg, 17));
                }
                let mut bad = esp.seal(77, b"hello");
                bad[12] ^= 1;
                assert!(esp.open(&bad).is_none(), "tampered ESP must be rejected");
            }
        }
    }

    #[test]
    fn ipv6_udp_checksum_verifies_to_ffff() {
        let src: Ipv6Addr = "::1".parse().unwrap();
        let dst: Ipv6Addr = "::2".parse().unwrap();
        let u = build_udp_v6(src, dst, 1, 2, b"abc");
        assert_eq!(ipv6_udp_checksum(src, dst, &u), 0xFFFF);
    }

    #[test]
    fn aka_answer_parses_ok_and_resync() {
        let ok = parse_aka_answer(&[0xDB, 2, 0xAA, 0xBB, 1, 0xCC, 1, 0xDD, 8, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(
            ok,
            Some(AkaAnswer::Ok { res: vec![0xAA, 0xBB], ck: vec![0xCC], ik: vec![0xDD] })
        );
        let mut sync = vec![0xDC, 14];
        sync.extend_from_slice(&[b'a'; 14]);
        assert_eq!(parse_aka_answer(&sync), Some(AkaAnswer::Sync { auts: vec![b'a'; 14] }));
    }
}
