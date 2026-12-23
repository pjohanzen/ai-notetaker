//! HMAC-SHA256 signing and verification for outbound webhooks using `aws-lc-rs`.

use aws_lc_rs::{hmac, rand};

use crate::contracts::{AppError, AppResult};

const SIGNATURE_PREFIX: &str = "v1=";
const SIGNING_SECRET_BYTES: usize = 32;

/// Computes `v1=<lowercase-hex-hmac-sha256>` over `"{timestamp}.{body}"`.
pub fn sign(secret: &[u8], timestamp: i64, body: &[u8]) -> String {
    let tag = compute_tag(secret, timestamp, body);
    format!("{SIGNATURE_PREFIX}{}", hex_encode(tag.as_ref()))
}

/// Verifies a `v1=<hex>` signature over `"{timestamp}.{body}"` in constant time. The app only
/// signs; this is the receiver's check, kept to prove the format in tests.
#[cfg(test)]
pub fn verify(secret: &[u8], timestamp: i64, body: &[u8], signature: &str) -> bool {
    let Some(hex) = signature.strip_prefix(SIGNATURE_PREFIX) else {
        return false;
    };
    let Some(provided) = hex_decode_32(hex) else {
        return false;
    };
    let expected = compute_tag(secret, timestamp, body);
    aws_lc_rs::constant_time::verify_slices_are_equal(expected.as_ref(), &provided).is_ok()
}

/// Generates a fresh 32-byte signing secret encoded as 64 lowercase hex characters.
pub(crate) fn generate_signing_secret() -> AppResult<String> {
    let mut bytes = [0u8; SIGNING_SECRET_BYTES];
    rand::fill(&mut bytes)
        .map_err(|_| AppError::Keychain("Could not generate a webhook signing secret.".into()))?;
    Ok(hex_encode(&bytes))
}

fn compute_tag(secret: &[u8], timestamp: i64, body: &[u8]) -> hmac::Tag {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    let mut ctx = hmac::Context::with_key(&key);
    let ts = timestamp.to_string();
    ctx.update(ts.as_bytes());
    ctx.update(b".");
    ctx.update(body);
    ctx.sign()
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
fn hex_decode_32(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    let bytes = hex.as_bytes();
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        *slot = (hi << 4) | lo;
    }
    Some(out)
}

#[cfg(test)]
fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc4231_test_case_2_vector() {
        // RFC 4231 Section 4.3, Test Case 2 (HMAC-SHA-256).
        let key = hmac::Key::new(hmac::HMAC_SHA256, b"Jefe");
        let tag = hmac::sign(&key, b"what do ya want for nothing?");
        assert_eq!(
            hex_encode(tag.as_ref()),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn sign_and_verify_round_trip_and_tamper_failures() {
        let secret = b"test-signing-secret-value";
        let timestamp = 1_766_570_400;
        let body = br#"{"id":"d1","event":"meeting.enhanced"}"#;

        let signature = sign(secret, timestamp, body);
        assert!(signature.starts_with("v1="));
        assert_eq!(signature.len(), 3 + 64);
        assert!(
            signature[3..]
                .chars()
                .all(|c| matches!(c, '0'..='9' | 'a'..='f'))
        );

        // Valid round trip.
        assert!(verify(secret, timestamp, body, &signature));

        // Tampered body fails.
        assert!(!verify(
            secret,
            timestamp,
            br#"{"id":"d2","event":"meeting.enhanced"}"#,
            &signature
        ));

        // Tampered timestamp fails.
        assert!(!verify(secret, timestamp + 1, body, &signature));

        // Wrong secret fails.
        assert!(!verify(b"different-secret", timestamp, body, &signature));

        // Malformed signatures fail.
        assert!(!verify(secret, timestamp, body, &signature[3..]));
        assert!(!verify(secret, timestamp, body, "v1=not-hex"));
        assert!(!verify(secret, timestamp, body, "v2=0000"));
        assert!(!verify(secret, timestamp, body, ""));
    }

    #[test]
    fn generated_signing_secret_is_64_lowercase_hex_chars() {
        let a = generate_signing_secret().unwrap();
        let b = generate_signing_secret().unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f')));
        assert_ne!(a, b);
    }
}
