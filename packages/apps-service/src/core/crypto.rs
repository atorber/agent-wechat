//! Pure-Rust AES-256-GCM encryption for secrets stored in `apps.db`.
//!
//! Desktop mode injects a random 32-byte master key from the OS keyring over
//! stdin (`--bootstrap-stdin`). When no key is configured (for example when the
//! keyring is locked), encryption operations fail closed with an unavailable
//! error instead of falling back to plaintext storage.

use crate::core::error::ApiError;
use aes_gcm::{
    aead::{Aead, KeyInit},
    Aes256Gcm, Nonce,
};
use anyhow::{bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use rand::RngCore;
use zeroize::Zeroizing;

const KEY_BYTES: usize = 32;
const NONCE_BYTES: usize = 12;
const ENVELOPE_VERSION: &str = "v1";
const UNAVAILABLE_MSG: &str =
    "Encryption master key is unavailable; unlock the system keyring and restart";

/// Encrypts and decrypts secret values (such as BYOK API keys) at rest.
#[derive(Clone, Default)]
pub struct MasterCipher {
    key: Option<Zeroizing<[u8; KEY_BYTES]>>,
}

impl MasterCipher {
    /// Parses a 64-character hex string into a 32-byte AES-256-GCM master key.
    pub fn from_hex(hex: &str) -> Result<Self> {
        let trimmed = hex.trim();
        if trimmed.len() != KEY_BYTES * 2 {
            bail!("Master key must be exactly 64 hex characters");
        }
        let mut key = Zeroizing::new([0u8; KEY_BYTES]);
        for (i, slot) in key.iter_mut().enumerate() {
            let byte = u8::from_str_radix(&trimmed[i * 2..i * 2 + 2], 16)
                .context("Master key must contain valid hex digits")?;
            *slot = byte;
        }
        Ok(Self { key: Some(key) })
    }

    /// Returns a cipher with no master key configured.
    pub fn disabled() -> Self {
        Self { key: None }
    }

    /// Whether a master key is loaded and ready for encrypt/decrypt calls.
    pub fn is_enabled(&self) -> bool {
        self.key.is_some()
    }

    /// Encrypts `plaintext` as `v1:<base64-nonce>:<base64-ciphertext>`.
    pub fn encrypt(&self, plaintext: &str) -> Result<String, ApiError> {
        let key = self
            .key
            .as_ref()
            .ok_or_else(|| ApiError::unavailable(UNAVAILABLE_MSG))?;
        let cipher = Aes256Gcm::new_from_slice(key.as_ref())
            .map_err(|_| ApiError::internal("failed to initialize encryption cipher"))?;
        let mut nonce_bytes = [0u8; NONCE_BYTES];
        rand::thread_rng().fill_bytes(&mut nonce_bytes);
        let nonce = Nonce::from_slice(&nonce_bytes);
        let ciphertext = cipher
            .encrypt(nonce, plaintext.as_bytes())
            .map_err(|_| ApiError::internal("failed to encrypt secret"))?;
        Ok(format!(
            "{ENVELOPE_VERSION}:{}:{}",
            BASE64.encode(nonce_bytes),
            BASE64.encode(ciphertext)
        ))
    }

    /// Decrypts a `v1:<base64-nonce>:<base64-ciphertext>` envelope.
    pub fn decrypt(&self, encoded: &str) -> Result<String, ApiError> {
        let key = self
            .key
            .as_ref()
            .ok_or_else(|| ApiError::unavailable(UNAVAILABLE_MSG))?;
        let mut parts = encoded.split(':');
        let version = parts.next().unwrap_or_default();
        let nonce_b64 = parts.next().unwrap_or_default();
        let ciphertext_b64 = parts.next().unwrap_or_default();
        if version != ENVELOPE_VERSION
            || nonce_b64.is_empty()
            || ciphertext_b64.is_empty()
            || parts.next().is_some()
        {
            return Err(ApiError::internal("invalid encrypted secret format"));
        }
        let nonce_bytes = BASE64
            .decode(nonce_b64)
            .map_err(|_| ApiError::internal("invalid encrypted secret nonce"))?;
        if nonce_bytes.len() != NONCE_BYTES {
            return Err(ApiError::internal("invalid encrypted secret nonce length"));
        }
        let ciphertext = BASE64
            .decode(ciphertext_b64)
            .map_err(|_| ApiError::internal("invalid encrypted secret ciphertext"))?;
        let cipher = Aes256Gcm::new_from_slice(key.as_ref())
            .map_err(|_| ApiError::internal("failed to initialize encryption cipher"))?;
        let plaintext = cipher
            .decrypt(Nonce::from_slice(&nonce_bytes), ciphertext.as_slice())
            .map_err(|_| ApiError::internal("failed to decrypt secret"))?;
        String::from_utf8(plaintext)
            .map_err(|_| ApiError::internal("decrypted secret is not valid UTF-8"))
    }
}

/// Returns a display-safe masked hint for a secret without exposing its value.
pub fn mask_secret(secret: &str) -> String {
    let trimmed = secret.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return "••••".to_string();
    }
    let prefix: String = match chars.iter().take(6).position(|&c| c == '-') {
        Some(idx) if idx > 0 && idx <= 3 => chars[..=idx].iter().collect(),
        _ => String::new(),
    };
    let suffix: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}••••{suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY_A: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";
    const KEY_B: &str = "ffeeddccbbaa99887766554433221100ffeeddccbbaa99887766554433221100";

    #[test]
    fn roundtrip_and_random_nonces() {
        let cipher = MasterCipher::from_hex(KEY_A).unwrap();
        assert!(cipher.is_enabled());
        let first = cipher.encrypt("sk-test-secret-123456").unwrap();
        let second = cipher.encrypt("sk-test-secret-123456").unwrap();
        assert!(first.starts_with("v1:"));
        assert_ne!(first, second);
        assert_eq!(cipher.decrypt(&first).unwrap(), "sk-test-secret-123456");
        assert_eq!(cipher.decrypt(&second).unwrap(), "sk-test-secret-123456");
    }

    #[test]
    fn rejects_wrong_key_tampering_and_bad_format() {
        let cipher_a = MasterCipher::from_hex(KEY_A).unwrap();
        let cipher_b = MasterCipher::from_hex(KEY_B).unwrap();
        let encoded = cipher_a.encrypt("secret-value").unwrap();
        assert!(matches!(
            cipher_b.decrypt(&encoded),
            Err(ApiError::Internal(_))
        ));
        let mut tampered = encoded.clone();
        tampered.pop();
        tampered.push(if encoded.ends_with('A') { 'B' } else { 'A' });
        assert!(matches!(
            cipher_a.decrypt(&tampered),
            Err(ApiError::Internal(_))
        ));
        assert!(matches!(
            cipher_a.decrypt("v2:abc:def"),
            Err(ApiError::Internal(_))
        ));
        assert!(matches!(
            cipher_a.decrypt("not-an-envelope"),
            Err(ApiError::Internal(_))
        ));
    }

    #[test]
    fn disabled_cipher_fails_closed() {
        let cipher = MasterCipher::disabled();
        assert!(!cipher.is_enabled());
        assert!(matches!(
            cipher.encrypt("secret"),
            Err(ApiError::Unavailable(_))
        ));
        assert!(matches!(
            cipher.decrypt("v1:AAAAAAAAAAAAAAAA:AAAA"),
            Err(ApiError::Unavailable(_))
        ));
    }

    #[test]
    fn validates_hex_key_input() {
        assert!(MasterCipher::from_hex("abcd").is_err());
        assert!(MasterCipher::from_hex(&"z".repeat(64)).is_err());
        assert!(MasterCipher::from_hex(&format!("  {KEY_A}  ")).is_ok());
    }

    #[test]
    fn masks_secrets_safely() {
        assert_eq!(mask_secret("sk-1234567890abcdef"), "sk-••••cdef");
        assert_eq!(mask_secret("api-key-987654321"), "api-••••4321");
        assert_eq!(mask_secret("1234567890abcdef"), "••••cdef");
        assert_eq!(mask_secret("short"), "••••");
        assert_eq!(mask_secret("12345678"), "••••");
        assert_eq!(mask_secret(""), "••••");
    }
}
