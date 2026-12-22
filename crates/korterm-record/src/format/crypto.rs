//! Optional password-based encryption of a recording's bytes, byte-for-byte compatible with
//! korecord's own `crypto.py`: `salt(16) || nonce(12) || AES-256-GCM(plaintext)`, the key
//! derived from the password via scrypt (`n = 2**14`, `r = 8`, `p = 1`, 32-byte key). Each file
//! carries its own salt and nonce, so the password alone is always enough to decrypt it, and a
//! file korterm wrote can be opened by `korec` (and the other way around) without anything
//! extra to keep track of.
//!
//! Threat model, copied from korecord's own: this defends a *copy* of the data directory
//! (a backup, a synced folder, an old disk) against someone who gets hold of it separately from
//! korecord's `config.json` — not a local attacker who already has filesystem access to both.

use aes_gcm::aead::Aead;
use aes_gcm::{Aes256Gcm, KeyInit};
use rand::Rng;
use scrypt::Params;

pub const SALT_SIZE: usize = 16;
pub const NONCE_SIZE: usize = 12;
const KEY_SIZE: usize = 32;
const HEADER_SIZE: usize = SALT_SIZE + NONCE_SIZE;

// `korecord/crypto.py`'s own scrypt parameters, its "interactive" recommendation: slow/memory-
// hard enough to resist brute-forcing, not so slow it is a real bottleneck paid once per file.
const SCRYPT_LOG_N: u8 = 14; // n = 2**14
const SCRYPT_R: u32 = 8;
const SCRYPT_P: u32 = 1;

#[derive(Debug)]
pub enum Error {
    /// Wrong password, or the file is corrupted or tampered with — the authentication tag did
    /// not verify. Kept distinct from other errors so callers can say which it was.
    WrongPasswordOrCorrupt,
    /// Shorter than a salt and a nonce together: not a file this ever wrote.
    Truncated,
    /// The scrypt parameters themselves were rejected (can only happen with a programming
    /// error in the constants above, not from any input this takes).
    BadParams,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::WrongPasswordOrCorrupt => {
                write!(
                    f,
                    "wrong password, or the file is corrupted or tampered with"
                )
            }
            Error::Truncated => {
                write!(f, "encrypted data is truncated (shorter than a salt+nonce)")
            }
            Error::BadParams => write!(f, "internal error: bad scrypt parameters"),
        }
    }
}

impl std::error::Error for Error {}

fn derive_key(
    password: &str,
    salt: &[u8; SALT_SIZE],
) -> Result<zeroize::Zeroizing<[u8; KEY_SIZE]>, Error> {
    let params = Params::new(SCRYPT_LOG_N, SCRYPT_R, SCRYPT_P).map_err(|_| Error::BadParams)?;
    let mut key = zeroize::Zeroizing::new([0u8; KEY_SIZE]);
    scrypt::scrypt(password.as_bytes(), salt, &params, &mut *key).map_err(|_| Error::BadParams)?;
    Ok(key)
}

/// Returns `salt || nonce || ciphertext`. A fresh random salt and nonce every call, so
/// decrypting only ever needs the password.
pub fn encrypt(data: &[u8], password: &str) -> Result<Vec<u8>, Error> {
    let mut salt = [0u8; SALT_SIZE];
    let mut nonce = [0u8; NONCE_SIZE];
    rand::rng().fill_bytes(&mut salt);
    rand::rng().fill_bytes(&mut nonce);
    let key = derive_key(password, &salt)?;
    let cipher = Aes256Gcm::new_from_slice(&*key).map_err(|_| Error::BadParams)?;
    let ciphertext = cipher
        .encrypt(&nonce.into(), data)
        .map_err(|_| Error::BadParams)?;
    let mut out = Vec::with_capacity(HEADER_SIZE + ciphertext.len());
    out.extend_from_slice(&salt);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

pub fn decrypt(blob: &[u8], password: &str) -> Result<Vec<u8>, Error> {
    if blob.len() < HEADER_SIZE {
        return Err(Error::Truncated);
    }
    let salt: [u8; SALT_SIZE] = blob[..SALT_SIZE].try_into().unwrap();
    let nonce: [u8; NONCE_SIZE] = blob[SALT_SIZE..HEADER_SIZE].try_into().unwrap();
    let ciphertext = &blob[HEADER_SIZE..];
    let key = derive_key(password, &salt)?;
    let cipher = Aes256Gcm::new_from_slice(&*key).map_err(|_| Error::BadParams)?;
    cipher
        .decrypt(&nonce.into(), ciphertext)
        .map_err(|_| Error::WrongPasswordOrCorrupt)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from_hex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    /// A fixed vector produced by korecord's own `crypto.py` (`cryptography`'s `Scrypt` and
    /// `AESGCM`, the same password/salt/nonce/plaintext as here) — if this still matches,
    /// korterm's recordings and korecord's are interchangeable.
    #[test]
    fn matches_korecords_own_cryptography_library_byte_for_byte() {
        let password = "hunter2";
        let salt: [u8; SALT_SIZE] = from_hex("000102030405060708090a0b0c0d0e0f")
            .try_into()
            .unwrap();
        let plaintext =
            from_hex("54686520717569636b2062726f776e20666f78206a756d7073206f76657220746865206c617a7920646f67203132333435363738393020e29c93");
        let expected_key =
            from_hex("c82fc216ae0ee83285a3ef4cf4dd5d754fe7d0bd00bcf9cc64be33ce199b4c0d");
        assert_eq!(
            expected_key.len(),
            KEY_SIZE,
            "the vector itself must be 32 bytes"
        );
        assert_eq!(
            derive_key(password, &salt).unwrap().as_slice(),
            expected_key
        );

        let full_blob = from_hex(
            "000102030405060708090a0b0c0d0e0f6465666768696a6b6c6d6e6f58bef76727440c7b6b3e362ea167f8f0be1f5e5826b6e2fbea52bf0961566cd19a1d8210ed27980c31e9f0c4f9c63cad87c84ac3c3f07cdcc2414b9be123d4c44db234deefe444f72dfe",
        );
        assert_eq!(decrypt(&full_blob, password).unwrap(), plaintext);
    }

    #[test]
    fn a_round_trip_with_the_right_password_recovers_the_data() {
        let blob = encrypt(b"some recorded output\r\n", "correct horse").unwrap();
        assert_eq!(
            decrypt(&blob, "correct horse").unwrap(),
            b"some recorded output\r\n"
        );
    }

    #[test]
    fn two_encryptions_of_the_same_data_never_reuse_salt_or_nonce() {
        let a = encrypt(b"x", "p").unwrap();
        let b = encrypt(b"x", "p").unwrap();
        assert_ne!(a[..SALT_SIZE + NONCE_SIZE], b[..SALT_SIZE + NONCE_SIZE]);
        assert_ne!(a, b);
    }

    #[test]
    fn the_wrong_password_is_rejected_not_garbage() {
        let blob = encrypt(b"secret", "right").unwrap();
        assert!(matches!(
            decrypt(&blob, "wrong"),
            Err(Error::WrongPasswordOrCorrupt)
        ));
    }

    #[test]
    fn a_truncated_blob_is_rejected() {
        assert!(matches!(decrypt(b"short", "p"), Err(Error::Truncated)));
    }

    #[test]
    fn tampering_is_detected() {
        let mut blob = encrypt(b"secret data", "p").unwrap();
        let last = blob.len() - 1;
        blob[last] ^= 1;
        assert!(matches!(
            decrypt(&blob, "p"),
            Err(Error::WrongPasswordOrCorrupt)
        ));
    }
}
