//! The resolver's HTTP password, and the bcrypt hash its config requires (§D9).
//!
//! # Why there is a password at all, on a loopback-only service
//!
//! The resolver's HTTP interface is published on `127.0.0.1` and nowhere else
//! ([`crate::dns::spec`]), so it is not reachable from the network — but *loopback is not
//! authentication*. Every process on the machine can open a connection to it, and the interface can
//! rewrite the resolver's configuration, so an unauthenticated one is a service any local process can
//! take over. §D9 records the same reasoning, and the AdGuard Home configuration reference settles the
//! format: `password` is a **bcrypt hash**, and a plaintext value is not accepted.
//!
//! # Why the password is generated rather than pinned
//!
//! A constant hash in a source file is a constant password in every installation, published with the
//! source. The hash therefore cannot be a constant, which is what makes the `bcrypt` dependency real
//! rather than decorative — see the note beside it in the workspace manifest. The password is
//! generated once per installation, hashed for the config, and kept (with the hash) in the store so
//! the interface can be opened and the account can be shown to the user.
//!
//! # The cost, and why it is the crate's default
//!
//! `bcrypt::DEFAULT_COST` (12) rather than AdGuard Home's own 10. This is a one-off cost paid at
//! `dns setup`, on a path no query waits for, and the difference is roughly a factor of four in the
//! work an offline attacker has to do against a hash that is on disk. Nothing in this product verifies
//! a password per query, so the higher cost is free where it matters.

use neko_domain::{ErrorCode, PublicError};
use rand::Rng as _;

/// How many characters [`generate_password`] produces.
///
/// Thirty-two from a 56-character alphabet is about 186 bits, which is not a number anyone attacks —
/// the length is really about the interface it is typed into, and 32 is short enough to copy by hand
/// and long enough that no one will.
pub const PASSWORD_LEN: usize = 32;

/// The characters a generated password is drawn from.
///
/// Excludes `I`, `O`, `0`, `1` and `l`, because the one thing a user does with this value is read it
/// out of the interface and type it into a browser, and those five are the characters that makes
/// ambiguous. Excluding them costs about 0.2 bits per character and removes the only failure mode the
/// value has.
const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";

/// A fresh password for the resolver's HTTP account.
///
/// Uniform over [`ALPHABET`] by construction: the index is drawn from the whole range, so every
/// character is equally likely and the value carries no structure a reader could mistake for meaning.
#[must_use]
pub fn generate_password() -> String {
    let mut rng = rand::rng();
    (0..PASSWORD_LEN)
        .map(|_| char::from(ALPHABET[rng.random_range(0..ALPHABET.len())]))
        .collect()
}

/// The bcrypt hash the seed config carries for `password`.
///
/// # Errors
///
/// [`ErrorCode::Internal`] when the hash cannot be produced. There is no input this can be given that
/// makes it fail — bcrypt truncates at 72 bytes rather than refusing — so a failure here is the
/// random source, which is not something the caller can act on and not something to report as a user
/// error.
pub fn hash_password(password: &str) -> Result<String, PublicError> {
    bcrypt::hash(password, bcrypt::DEFAULT_COST).map_err(|error| {
        PublicError::new(
            ErrorCode::Internal,
            "cannot hash the resolver's UI password",
        )
        .detail(error.to_string())
    })
}

/// Whether `password` is the one `hash` was produced from.
///
/// Here for the tests and for `dns doctor`: the property that matters about a hash is that it
/// verifies the password it was made from and nothing else, and the only way to state that is to
/// check it. It is not used on any request path — nothing in this product authenticates a browser.
#[must_use]
pub fn verify_password(password: &str, hash: &str) -> bool {
    bcrypt::verify(password, hash).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn a_generated_password_is_the_length_it_says_and_uses_only_the_alphabet() {
        let password = generate_password();
        assert_eq!(password.chars().count(), PASSWORD_LEN);
        assert!(
            password.bytes().all(|byte| ALPHABET.contains(&byte)),
            "{password}"
        );
        // The five characters the alphabet exists to exclude, checked by name: a later edit that
        // "simplified" the alphabet back to `[A-Za-z0-9]` would reintroduce exactly the ambiguity it
        // was chosen to avoid, and nothing else in the test suite would notice.
        for ambiguous in ['I', 'O', '0', '1', 'l'] {
            assert!(!password.contains(ambiguous), "{password}");
        }
    }

    #[test]
    fn two_passwords_are_not_the_same_password() {
        // Not a randomness test — a check that the value is drawn per call rather than computed from
        // something stable. Thirty-two characters colliding is not a thing that happens by accident.
        let values: HashSet<String> = (0..8).map(|_| generate_password()).collect();
        assert_eq!(values.len(), 8);
    }

    #[test]
    fn a_hash_verifies_its_own_password_and_no_other() {
        let password = generate_password();
        let hash = hash_password(&password).expect("a hash");
        assert!(verify_password(&password, &hash));
        assert!(!verify_password("not-the-password", &hash));
        // And the hash is a bcrypt hash of the expected shape, which is what the config reader on the
        // other side actually parses.
        assert!(hash.starts_with("$2b$12$"), "{hash}");
    }

    #[test]
    fn hashing_the_same_password_twice_gives_different_hashes() {
        // bcrypt salts, so the config file does not leak whether two installations share a password —
        // and, more usefully here, a golden test cannot accidentally depend on the salt being fixed.
        let first = hash_password("hunter2").expect("a hash");
        let second = hash_password("hunter2").expect("a hash");
        assert_ne!(first, second);
        assert!(verify_password("hunter2", &first));
        assert!(verify_password("hunter2", &second));
    }

    #[test]
    fn a_corrupt_hash_is_not_a_match_rather_than_a_panic() {
        // `verify` is called from `dns doctor` against a value that came off disk, so a truncated or
        // hand-edited hash has to read as "does not verify" rather than as a crash in a diagnostic.
        assert!(!verify_password("hunter2", "not-a-bcrypt-hash"));
        assert!(!verify_password("hunter2", ""));
    }
}
