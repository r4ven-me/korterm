//! zstd compression plus optional encryption, applied to one archive member's bytes at a time —
//! matches korecord's own `compress.py` order exactly: compress first, then encrypt (encrypting
//! first would make compression pointless, since encrypted bytes are already high-entropy).

use std::io::Read;

use super::crypto;

/// Level 19, the same as korecord's own default (`zstd.ZstdCompressor(level=19, ...)`).
const LEVEL: i32 = 19;

/// Most a member is ever let decompress to. A real session's output, even hours of it, lands
/// far below this; past it, decompressing stops rather than letting a hostile or corrupted
/// member (unencrypted ones have no integrity check before this point) claim unbounded memory.
const MAX_DECOMPRESSED: u64 = super::MAX_INPUT; // 64 MiB

#[derive(Debug)]
pub enum Error {
    Zstd(std::io::Error),
    Crypto(crypto::Error),
    /// Decompressed past `MAX_DECOMPRESSED` without finishing.
    TooLarge,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Zstd(e) => write!(f, "{e}"),
            Error::Crypto(e) => write!(f, "{e}"),
            Error::TooLarge => write!(f, "decompressed past the size this ever expects"),
        }
    }
}

impl std::error::Error for Error {}

impl From<crypto::Error> for Error {
    fn from(e: crypto::Error) -> Self {
        Error::Crypto(e)
    }
}

/// Packs `data`, compressed (if `compress`) and then encrypted (if `password` is given).
pub fn pack_bytes(data: &[u8], compress: bool, password: Option<&str>) -> Result<Vec<u8>, Error> {
    if data.len() as u64 > MAX_DECOMPRESSED {
        return Err(Error::TooLarge);
    }
    let compressed = if compress {
        zstd::stream::encode_all(data, LEVEL).map_err(Error::Zstd)?
    } else {
        data.to_vec()
    };
    match password {
        Some(password) => Ok(crypto::encrypt(&compressed, password)?),
        None => Ok(compressed),
    }
}

/// Unpacks `blob`, decrypted (if `password` is given) and then decompressed (if `compressed`) —
/// the exact reverse order of `pack_bytes`.
pub fn unpack_bytes(
    blob: &[u8],
    compressed: bool,
    password: Option<&str>,
) -> Result<Vec<u8>, Error> {
    unpack_bytes_capped(blob, compressed, password, MAX_DECOMPRESSED)
}

fn unpack_bytes_capped(
    blob: &[u8],
    compressed: bool,
    password: Option<&str>,
    max: u64,
) -> Result<Vec<u8>, Error> {
    if blob.len() as u64 > max {
        return Err(Error::TooLarge);
    }
    let plain = match password {
        Some(password) => crypto::decrypt(blob, password)?,
        None => blob.to_vec(),
    };
    if plain.len() as u64 > max {
        return Err(Error::TooLarge);
    }
    if !compressed {
        return Ok(plain);
    }
    let decoder = zstd::stream::read::Decoder::new(plain.as_slice()).map_err(Error::Zstd)?;
    let mut out = Vec::new();
    let read = std::io::copy(&mut decoder.take(max + 1), &mut out).map_err(Error::Zstd)?;
    if read > max {
        return Err(Error::TooLarge);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uncompressed_and_encrypted_input_also_obey_the_cap() {
        assert!(matches!(
            unpack_bytes_capped(b"12345", false, None, 4),
            Err(Error::TooLarge)
        ));
        assert_eq!(
            unpack_bytes_capped(b"1234", false, None, 4).unwrap(),
            b"1234"
        );
        let encrypted = pack_bytes(b"secret", false, Some("p")).unwrap();
        assert!(matches!(
            unpack_bytes_capped(&encrypted, false, Some("p"), 4),
            Err(Error::TooLarge)
        ));
    }

    #[test]
    fn round_trips_plain_compressed_encrypted_and_both() {
        let data = b"recorded output\r\n".repeat(50);
        for (compress, password) in [
            (false, None),
            (true, None),
            (false, Some("p")),
            (true, Some("p")),
        ] {
            let packed = pack_bytes(&data, compress, password).unwrap();
            if compress || password.is_some() {
                assert_ne!(packed, data, "{compress:?} {password:?}");
            }
            let unpacked = unpack_bytes(&packed, compress, password).unwrap();
            assert_eq!(unpacked, data, "{compress:?} {password:?}");
        }
    }

    #[test]
    fn compression_actually_shrinks_repetitive_data() {
        let data = b"x".repeat(100_000);
        let packed = pack_bytes(&data, true, None).unwrap();
        assert!(packed.len() < data.len() / 10);
    }

    #[test]
    fn decompressing_past_the_cap_is_refused_not_silently_truncated() {
        let data = b"x".repeat(1000);
        let packed = pack_bytes(&data, true, None).unwrap();
        assert!(matches!(
            unpack_bytes_capped(&packed, true, None, 999),
            Err(Error::TooLarge)
        ));
        assert_eq!(
            unpack_bytes_capped(&packed, true, None, 1000).unwrap(),
            data
        );
    }
}
