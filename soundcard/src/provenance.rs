//! SONAIRE by BenniX — Cryptographic Brand Provenance, Streaming SHA-256 & Authenticity Seal.
//! Embeds a deterministic SHA-256 BenniX authorship fingerprint into the compiled binary,
//! verifies runtime UI provenance integrity, and cryptographically verifies OTA update binaries.

use std::io::Read;
use std::path::Path;

use serde::Serialize;

pub const PRODUCT_NAME: &str = "SONAIRE";
pub const PRODUCT_FULL_NAME: &str = "SONAIRE by BenniX";
pub const EDITION: &str = "Edition 4.5";
pub const AUTHOR: &str = "BenniX";
pub const PUBLISHER: &str = "BenniX Acoustic Labs";
pub const COPYRIGHT: &str = "© 2026 BenniX Acoustic Labs. All Rights Reserved. Crafted & Signed by BenniX.";
const PROVENANCE_DOMAIN: &[u8] = b"BENNIX-ACOUSTIC-LABS::SONAIRE::AUTHENTIC-SIGNATURE::2026";
const UI_SIGNATURE_ANCHOR: &str = "SONAIRE · BY BENNIX";

#[derive(Debug, Clone, Serialize)]
pub struct ProvenanceInfo {
    pub product: &'static str,
    pub full_name: &'static str,
    pub edition: &'static str,
    pub version: &'static str,
    pub author: &'static str,
    pub publisher: &'static str,
    pub copyright: &'static str,
    pub seal_code: String,
    pub fingerprint: String,
    pub verified: bool,
}

/// Streaming FIPS 180-4 SHA-256 (zero external deps, O(1) memory for 250+ MB OTA installers).
pub struct Sha256 {
    h: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_bytes: u64,
}

impl Sha256 {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];

    pub fn new() -> Self {
        Self {
            h: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_bytes: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn compress(&mut self, chunk: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = self.h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch).wrapping_add(Self::K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }

        self.h[0] = self.h[0].wrapping_add(a);
        self.h[1] = self.h[1].wrapping_add(b);
        self.h[2] = self.h[2].wrapping_add(c);
        self.h[3] = self.h[3].wrapping_add(d);
        self.h[4] = self.h[4].wrapping_add(e);
        self.h[5] = self.h[5].wrapping_add(f);
        self.h[6] = self.h[6].wrapping_add(g);
        self.h[7] = self.h[7].wrapping_add(hh);
    }

    pub fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_bytes.wrapping_mul(8);
        self.update(&[0x80]);
        let pad_zeros = if self.buf_len <= 56 {
            56 - self.buf_len
        } else {
            120 - self.buf_len
        };
        let zeros = [0u8; 64];
        let mut rem = pad_zeros;
        while rem > 0 {
            let take = rem.min(64);
            self.update(&zeros[..take]);
            rem -= take;
        }
        self.update(&bit_len.to_be_bytes());

        let mut out = [0u8; 32];
        for (i, word) in self.h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize()
}

pub fn hex_upper(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{:02X}", b);
    }
    s
}

pub fn sha256_file_hex(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex_upper(&hasher.finalize()))
}

pub fn provenance_info(ui_html: &str) -> ProvenanceInfo {
    let version = env!("CARGO_PKG_VERSION");
    let mut payload = Vec::with_capacity(256);
    payload.extend_from_slice(PROVENANCE_DOMAIN);
    payload.extend_from_slice(PRODUCT_FULL_NAME.as_bytes());
    payload.extend_from_slice(AUTHOR.as_bytes());
    payload.extend_from_slice(PUBLISHER.as_bytes());
    payload.extend_from_slice(version.as_bytes());
    payload.extend_from_slice(UI_SIGNATURE_ANCHOR.as_bytes());

    let digest = sha256_bytes(&payload);
    let hex = hex_upper(&digest);
    let seal_code = format!("BNX-{}-{}", &hex[0..4], &hex[4..8]);
    let fingerprint = format!(
        "{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..16],
        &hex[16..24],
        &hex[24..32]
    );
    let verified = ui_html.contains(UI_SIGNATURE_ANCHOR)
        && ui_html.contains("BenniX Acoustic Labs")
        && ui_html.contains("SONAIRE");

    ProvenanceInfo {
        product: PRODUCT_NAME,
        full_name: PRODUCT_FULL_NAME,
        edition: EDITION,
        version,
        author: AUTHOR,
        publisher: PUBLISHER,
        copyright: COPYRIGHT,
        seal_code,
        fingerprint,
        verified,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_abc_vector() {
        let h = hex_upper(&sha256_bytes(b"abc"));
        assert_eq!(
            h,
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
        );
    }

    #[test]
    fn streaming_sha256_matches_single_shot() {
        let big: Vec<u8> = (0..200_000).map(|i| (i % 251) as u8).collect();
        let single = hex_upper(&sha256_bytes(&big));
        let mut st = Sha256::new();
        for ch in big.chunks(137) {
            st.update(ch);
        }
        assert_eq!(single, hex_upper(&st.finalize()));
    }

    #[test]
    fn provenance_verifies_authentic_anchor() {
        let ok = provenance_info("SONAIRE · BY BENNIX · BenniX Acoustic Labs");
        assert!(ok.verified);
        assert!(ok.seal_code.starts_with("BNX-"));
        let tampered = provenance_info("stripped clone");
        assert!(!tampered.verified);
    }
}
