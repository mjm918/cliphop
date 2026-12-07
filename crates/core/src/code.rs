//! The session code and the keys that come from it.
//!
//! A session is found and unlocked with one 12-digit code. Both sides turn the
//! code into the same two secrets with a slow, memory-hard hash (Argon2id):
//!
//! - the host's network identity, so the joiner knows who to dial, and
//! - a proof key, so the joiner can show the host it really knows the code.
//!
//! The hash is slow on purpose: it makes guessing codes in bulk expensive.

use anyhow::{Result, anyhow, bail};
use argon2::{Algorithm, Argon2, Params, Version};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

pub const CODE_DIGITS: usize = 12;

const KDF_SALT: &[u8] = b"cliphop/session-keys/v1";
const KDF_MEMORY_KIB: u32 = 64 * 1024;
const KDF_PASSES: u32 = 3;
const PROOF_LABEL: &[u8] = b"cliphop/join-proof/v1";

/// A 12-digit session code.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionCode(String);

impl SessionCode {
    /// Makes a new random code.
    pub fn generate() -> Self {
        let n: u128 = rand::random();
        Self(format!("{:012}", n % 1_000_000_000_000))
    }

    /// Reads a code typed by a person. Spaces and dashes are ignored.
    pub fn parse(input: &str) -> Result<Self> {
        let digits: String = input
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .collect();
        if digits.len() != CODE_DIGITS || !digits.bytes().all(|b| b.is_ascii_digit()) {
            bail!("The code must be {CODE_DIGITS} digits.");
        }
        Ok(Self(digits))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The code in groups of four, for showing on screen.
    pub fn grouped(&self) -> String {
        format!("{} {} {}", &self.0[0..4], &self.0[4..8], &self.0[8..12])
    }
}

impl std::fmt::Debug for SessionCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionCode(…)")
    }
}

/// The two secrets that come from a code.
pub struct SessionKeys {
    /// Seed for the host's network identity.
    pub endpoint_secret: [u8; 32],
    /// Key for the join proof.
    pub auth_key: [u8; 32],
}

/// Turns a code into its keys. Slow (uses 64 MiB and takes a moment), so call
/// it off the async runtime.
pub fn derive_keys(code: &SessionCode) -> Result<SessionKeys> {
    let params = Params::new(KDF_MEMORY_KIB, KDF_PASSES, 1, Some(64))
        .map_err(|e| anyhow!("bad key settings: {e}"))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut out = [0u8; 64];
    argon
        .hash_password_into(code.as_str().as_bytes(), KDF_SALT, &mut out)
        .map_err(|e| anyhow!("could not derive keys: {e}"))?;
    let mut endpoint_secret = [0u8; 32];
    let mut auth_key = [0u8; 32];
    endpoint_secret.copy_from_slice(&out[..32]);
    auth_key.copy_from_slice(&out[32..]);
    Ok(SessionKeys {
        endpoint_secret,
        auth_key,
    })
}

/// The proof a joiner sends: a MAC over both network identities, keyed by the
/// code. It is tied to the joiner's own identity, so it is useless to anyone
/// else who sees it.
pub fn join_proof(auth_key: &[u8; 32], host_id: &[u8; 32], member_id: &[u8; 32]) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(auth_key).expect("hmac takes any key length");
    mac.update(PROOF_LABEL);
    mac.update(host_id);
    mac.update(member_id);
    mac.finalize().into_bytes().into()
}

/// Checks a proof without leaking timing.
pub fn check_proof(
    auth_key: &[u8; 32],
    host_id: &[u8; 32],
    member_id: &[u8; 32],
    proof: &[u8],
) -> bool {
    let expected = join_proof(auth_key, host_id, member_id);
    proof.len() == expected.len() && bool::from(expected.ct_eq(proof))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generate_is_twelve_digits() {
        for _ in 0..50 {
            let code = SessionCode::generate();
            assert_eq!(code.as_str().len(), CODE_DIGITS);
            assert!(code.as_str().bytes().all(|b| b.is_ascii_digit()));
        }
    }

    #[test]
    fn parse_accepts_spaces_and_dashes() {
        let a = SessionCode::parse("4829 1375 6021").unwrap();
        let b = SessionCode::parse("4829-1375-6021").unwrap();
        let c = SessionCode::parse("482913756021").unwrap();
        assert!(a == b && b == c);
        assert_eq!(a.grouped(), "4829 1375 6021");
    }

    #[test]
    fn parse_rejects_bad_codes() {
        assert!(SessionCode::parse("1234").is_err());
        assert!(SessionCode::parse("48291375602a").is_err());
        assert!(SessionCode::parse("4829137560211").is_err());
    }

    #[test]
    fn same_code_gives_same_keys_and_different_code_does_not() {
        let a = derive_keys(&SessionCode::parse("482913756021").unwrap()).unwrap();
        let b = derive_keys(&SessionCode::parse("482913756021").unwrap()).unwrap();
        let c = derive_keys(&SessionCode::parse("482913756022").unwrap()).unwrap();
        assert_eq!(a.endpoint_secret, b.endpoint_secret);
        assert_eq!(a.auth_key, b.auth_key);
        assert_ne!(a.endpoint_secret, c.endpoint_secret);
        assert_ne!(a.auth_key, c.auth_key);
        assert_ne!(a.endpoint_secret, a.auth_key);
    }

    #[test]
    fn proof_is_bound_to_both_identities() {
        let key = [7u8; 32];
        let host = [1u8; 32];
        let member = [2u8; 32];
        let other = [3u8; 32];
        let proof = join_proof(&key, &host, &member);
        assert!(check_proof(&key, &host, &member, &proof));
        assert!(!check_proof(&key, &host, &other, &proof));
        assert!(!check_proof(&key, &other, &member, &proof));
        assert!(!check_proof(&[8u8; 32], &host, &member, &proof));
        assert!(!check_proof(&key, &host, &member, &proof[..31]));
    }
}
