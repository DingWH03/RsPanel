//! TOTP (RFC 6238 / SHA1, 30s, 6 digits), recovery codes and secret envelope helpers.
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hmac::{Hmac, Mac};
use rand::RngCore;
use sha1::Sha1;
use sha2::{Digest, Sha256};

type HmacSha1 = Hmac<Sha1>;

pub const TOTP_PERIOD_SECS: i64 = 30;
pub const TOTP_DIGITS: usize = 6;

pub fn generate_secret_bytes() -> Vec<u8> {
    let mut secret = vec![0u8; 20];
    rand::thread_rng().fill_bytes(&mut secret);
    secret
}

const BASE32_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn base32_encode(data: &[u8]) -> String {
    let mut out = String::new();
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    for &b in data {
        buffer = (buffer << 8) | b as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(BASE32_ALPHABET[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(BASE32_ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

pub fn base32_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    for c in input.chars() {
        if c == '=' || c.is_whitespace() {
            continue;
        }
        let c = c.to_ascii_uppercase();
        let val = BASE32_ALPHABET.iter().position(|&b| b as char == c)? as u32;
        buffer = (buffer << 5) | val;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(((buffer >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

pub fn hotp(secret: &[u8], counter: u64, digits: usize) -> String {
    let mut mac = <HmacSha1 as Mac>::new_from_slice(secret).expect("hmac accepts any key");
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = (digest[19] & 0x0f) as usize;
    let bin = ((digest[offset] as u32 & 0x7f) << 24)
        | ((digest[offset + 1] as u32) << 16)
        | ((digest[offset + 2] as u32) << 8)
        | (digest[offset + 3] as u32);
    let modulo = 10u32.pow(digits as u32);
    format!("{:0width$}", bin % modulo, width = digits)
}

#[cfg(test)]
pub fn totp_code(secret: &[u8], time_secs: u64, digits: usize) -> String {
    hotp(secret, time_secs / TOTP_PERIOD_SECS as u64, digits)
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.bytes()
        .zip(b.bytes())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

/// Verify a 6-digit TOTP allowing ±1 step; returns the matched time step.
pub fn verify_totp(secret: &[u8], code: &str, now_ms: i64) -> Option<i64> {
    let code = code.trim();
    if code.len() != TOTP_DIGITS || !code.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let step = now_ms.div_euclid(1000) / TOTP_PERIOD_SECS;
    for delta in [-1i64, 0, 1] {
        let candidate_step = step + delta;
        if candidate_step < 0 {
            continue;
        }
        let expected = hotp(secret, candidate_step as u64, TOTP_DIGITS);
        if constant_time_eq(code, &expected) {
            return Some(candidate_step);
        }
    }
    None
}

pub fn normalize_recovery_code(input: &str) -> String {
    input
        .trim()
        .chars()
        .filter(|c| *c != '-' && !c.is_whitespace())
        .collect::<String>()
        .to_ascii_uppercase()
}

pub fn hash_recovery_code(input: &str) -> String {
    let normalized = normalize_recovery_code(input);
    let mut h = Sha256::new();
    h.update(normalized.as_bytes());
    hex::encode(h.finalize())
}

pub fn generate_recovery_codes() -> Vec<String> {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut rng = rand::thread_rng();
    let mut codes = Vec::with_capacity(8);
    for _ in 0..8 {
        let mut part = String::with_capacity(9);
        for i in 0..8 {
            if i == 4 {
                part.push('-');
            }
            let idx = (rng.next_u32() as usize) % ALPHABET.len();
            part.push(ALPHABET[idx] as char);
        }
        codes.push(part);
    }
    codes
}

pub fn encrypt_secret(
    master_key: &[u8],
    aad: &str,
    plaintext: &str,
) -> Result<(String, String), String> {
    let cipher = XChaCha20Poly1305::new_from_slice(master_key).map_err(|e| e.to_string())?;
    let mut nonce = [0u8; 24];
    rand::thread_rng().fill_bytes(&mut nonce);
    let ciphertext = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: plaintext.as_bytes(),
                aad: aad.as_bytes(),
            },
        )
        .map_err(|e| e.to_string())?;
    Ok((
        base64::engine::general_purpose::STANDARD.encode(ciphertext),
        base64::engine::general_purpose::STANDARD.encode(nonce),
    ))
}

pub fn decrypt_secret(
    master_key: &[u8],
    aad: &str,
    ciphertext_b64: &str,
    nonce_b64: &str,
) -> Result<String, String> {
    let cipher = XChaCha20Poly1305::new_from_slice(master_key).map_err(|e| e.to_string())?;
    let ciphertext = base64::engine::general_purpose::STANDARD
        .decode(ciphertext_b64)
        .map_err(|e| e.to_string())?;
    let nonce = base64::engine::general_purpose::STANDARD
        .decode(nonce_b64)
        .map_err(|e| e.to_string())?;
    if nonce.len() != 24 {
        return Err("invalid nonce length".into());
    }
    let plaintext = cipher
        .decrypt(
            XNonce::from_slice(&nonce),
            Payload {
                msg: &ciphertext,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|e| e.to_string())?;
    String::from_utf8(plaintext).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base32_roundtrip() {
        let data = b"12345678901234567890";
        let encoded = base32_encode(data);
        assert_eq!(encoded, "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ");
        assert_eq!(base32_decode(&encoded).unwrap(), data);
        assert!(base32_decode("not-base32!").is_none());
    }

    #[test]
    fn rfc6238_sha1_vector() {
        let secret = b"12345678901234567890";
        assert_eq!(totp_code(secret, 59, 8), "94287082");
        assert_eq!(totp_code(secret, 59, 6), "287082");
        assert_eq!(totp_code(secret, 1111111109, 8), "07081804");
        assert_eq!(verify_totp(secret, "287082", 59_000), Some(1));
        assert_eq!(verify_totp(secret, "287082", 31_000), Some(1));
        assert_eq!(verify_totp(secret, "000000", 59_000), None);
        assert_eq!(verify_totp(secret, "abc123", 59_000), None);
    }

    #[test]
    fn recovery_codes_normalize_and_hash() {
        let codes = generate_recovery_codes();
        assert_eq!(codes.len(), 8);
        for c in &codes {
            assert_eq!(c.len(), 9);
            assert_eq!(c.chars().nth(4), Some('-'));
            let h1 = hash_recovery_code(c);
            let h2 = hash_recovery_code(&c.to_lowercase().replace('-', " "));
            assert_eq!(h1, h2);
            assert_eq!(h1.len(), 64);
        }
    }

    #[test]
    fn secret_envelope_roundtrip_and_aad_binding() {
        let key = [7u8; 32];
        let (ct, nonce) = encrypt_secret(&key, "totp:abc", "JBSWY3DPEHPK3PXP").unwrap();
        assert_eq!(
            decrypt_secret(&key, "totp:abc", &ct, &nonce).unwrap(),
            "JBSWY3DPEHPK3PXP"
        );
        assert!(decrypt_secret(&key, "totp:other", &ct, &nonce).is_err());
        assert!(decrypt_secret(&[8u8; 32], "totp:abc", &ct, &nonce).is_err());
    }
}
