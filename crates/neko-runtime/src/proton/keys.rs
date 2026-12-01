#![allow(clippy::doc_markdown)]

//! Proton's key material: one seed, two public halves (research doc §6.8).
//!
//! # Why one seed and not two key pairs
//!
//! Proton signs its WireGuard configuration against an **Ed25519** public key it receives as
//! `ClientPublicKey`, and it derives the peer's X25519 key from that same key on its side. The
//! WireGuard private key the client writes is therefore not an independent X25519 secret: it is the
//! clamped first half of `SHA-512(seed)`, so a config built from a separately generated X25519 pair
//! is one Proton has no certificate for. The two halves are computed here, together, from one
//! 32-byte seed — the only place the relationship exists.
//!
//! # What is secret
//!
//! The seed and the derived private key are secrets; the Ed25519 public key is not (it is sent to the
//! API). [`ProtonKeys`] has no `Debug`, and its `describe` prints only lengths, because a struct dump
//! in a log is how a seed escapes a process.

use base64::Engine as _;
use ed25519_dalek::SigningKey;
use rand::RngCore as _;
use sha2::{Digest as _, Sha512};

/// The DER prefix of an Ed25519 `SubjectPublicKeyInfo`: `SEQUENCE`, the `id-Ed25519` OID and a
/// 32-byte BIT STRING header.
///
/// Written out rather than built with a DER crate: the certificate request carries exactly this one
/// shape, and a general encoder would add a dependency for twelve constant bytes.
const ED25519_SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

/// The key material one Proton account is built from.
#[derive(Clone)]
pub struct ProtonKeys {
    /// The 32-byte CSPRNG seed, base64 standard without padding. The one secret everything else is
    /// derived from.
    pub seed: String,
    /// The WireGuard private key, base64 standard — `clamp(SHA-512(seed)[0..32])`.
    pub wg_private: String,
    /// The Ed25519 public key as a PEM `PUBLIC KEY`, the API's `ClientPublicKey`.
    pub client_public_key: String,
}

impl ProtonKeys {
    /// A fresh seed from the OS-seeded thread RNG.
    #[must_use]
    pub fn generate() -> Self {
        let mut seed = [0u8; 32];
        rand::rng().fill_bytes(&mut seed);
        Self::from_seed(&seed)
    }

    /// Derive both halves from a 32-byte seed.
    #[must_use]
    pub fn from_seed(seed: &[u8; 32]) -> Self {
        let signing = SigningKey::from_bytes(seed);
        let public = signing.verifying_key().to_bytes();

        let mut spki = Vec::with_capacity(ED25519_SPKI_PREFIX.len() + public.len());
        spki.extend_from_slice(&ED25519_SPKI_PREFIX);
        spki.extend_from_slice(&public);
        let pem = format!(
            "-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n",
            base64::engine::general_purpose::STANDARD.encode(spki)
        );

        let digest = Sha512::digest(seed);
        let mut scalar = [0u8; 32];
        scalar.copy_from_slice(&digest[..32]);
        // The X25519 clamping every WireGuard implementation applies: clear the three low bits and
        // the top two, set the second-highest. Proton's own client does this to the same hash.
        scalar[0] &= 0xF8;
        scalar[31] &= 0x7F;
        scalar[31] |= 0x40;

        Self {
            seed: base64::engine::general_purpose::STANDARD.encode(seed),
            wg_private: base64::engine::general_purpose::STANDARD.encode(scalar),
            client_public_key: pem,
        }
    }

    /// The seed as decoded bytes, for a caller that has to rebuild the keys from the account file.
    ///
    /// # Errors
    ///
    /// The base64 reason when the stored seed is not 32 bytes.
    pub fn seed_bytes(seed: &str) -> Result<[u8; 32], String> {
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(seed.trim())
            .map_err(|error| format!("the Proton seed is not base64: {error}"))?;
        <[u8; 32]>::try_from(bytes.as_slice())
            .map_err(|_| format!("the Proton seed is {} bytes, not 32", bytes.len()))
    }

    /// A line safe for a log or a status window: what was derived, never the material.
    #[must_use]
    pub fn describe(&self) -> String {
        format!(
            "seed {} B · WireGuard private key {} B · Ed25519 SPKI {} B",
            ProtonKeys::seed_bytes(&self.seed).map_or(0, |seed| seed.len()),
            self.wg_private.len(),
            self.client_public_key.len()
        )
    }
}

impl std::fmt::Debug for ProtonKeys {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProtonKeys")
            .field("seed", &"<redacted>")
            .field("wg_private", &"<redacted>")
            .field("client_public_key", &"<public>")
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_halves_come_from_one_seed() {
        // RFC 8032 test 1's seed, and the public key it must produce.
        let keys = ProtonKeys::from_seed(&[0u8; 32]);
        assert_eq!(
            keys.client_public_key,
            "-----BEGIN PUBLIC KEY-----\n\
             MCowBQYDK2VwAyEAO2onvM62pC1io6jQKm8Nc2UyFXcd4kOmOsBIoYtZ2ik=\n\
             -----END PUBLIC KEY-----\n"
        );
        assert_eq!(ProtonKeys::seed_bytes(&keys.seed).expect("seed"), [0u8; 32]);
        // The WireGuard key is the clamped SHA-512 half, not the seed and not the Ed25519 key.
        let digest = Sha512::digest([0u8; 32]);
        let mut expected = [0u8; 32];
        expected.copy_from_slice(&digest[..32]);
        expected[0] &= 0xF8;
        expected[31] &= 0x7F;
        expected[31] |= 0x40;
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(&keys.wg_private)
                .expect("base64"),
            expected
        );
        assert_ne!(keys.wg_private, keys.seed);
    }

    #[test]
    fn a_seed_that_is_not_32_bytes_is_named() {
        let error = ProtonKeys::seed_bytes("AAAA").expect_err("short seed");
        assert!(error.contains("not 32"), "{error}");
    }
}
