//! Files that only the Windows account of the user can read.
//!
//! Windows keeps the key (DPAPI, `CryptProtectData`), so there is no password, and nothing
//! to lose. On another PC, or for another user of this one, such a file is only noise.

use std::io;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

use crate::core::password::wipe;

/// How such a file begins. The number is that of the format.
const MAGIC: &[u8] = b"RDCP1\0";

/// What Windows has allocated for its answer. It is overwritten when it goes.
struct Answer(CRYPT_INTEGER_BLOB);

impl Answer {
    fn bytes(&mut self) -> &mut [u8] {
        if self.0.pbData.is_null() {
            return &mut [];
        }
        // SAFETY: Windows has allocated and written so many bytes, and only this value
        // knows them.
        unsafe { std::slice::from_raw_parts_mut(self.0.pbData, self.0.cbData as usize) }
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        wipe(self.bytes());
        // SAFETY: Windows allocated it with `LocalAlloc`, and nobody else frees it.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.0.pbData.cast())));
        }
    }
}

/// How Windows sees bytes that it only reads.
fn blob(bytes: &[u8]) -> io::Result<CRYPT_INTEGER_BLOB> {
    let too_large = |_| io::Error::from(io::ErrorKind::InvalidInput);
    Ok(CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into().map_err(too_large)?,
        pbData: bytes.as_ptr().cast_mut(),
    })
}

pub fn is_sealed(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

/// The content of a file that only this user can read.
pub fn seal(plain: &[u8]) -> io::Result<Vec<u8>> {
    let mut answer = Answer(CRYPT_INTEGER_BLOB::default());
    // SAFETY: the input outlives the call, which only reads it. The output is freed by
    // `Answer`.
    unsafe {
        let (input, output) = (blob(plain)?, &raw mut answer.0);
        let flags = CRYPTPROTECT_UI_FORBIDDEN;
        CryptProtectData(&input, PCWSTR::null(), None, None, None, flags, output)?;
    }
    let secret = answer.bytes();
    let mut sealed = Vec::with_capacity(MAGIC.len() + secret.len());
    sealed.extend_from_slice(MAGIC);
    sealed.extend_from_slice(secret);
    Ok(sealed)
}

/// What `seal` got. A file without its mark is older than that, and returned as it is.
/// Whoever gets the bytes has to wipe them.
pub fn open(bytes: Vec<u8>) -> io::Result<Vec<u8>> {
    let Some(secret) = bytes.strip_prefix(MAGIC) else {
        return Ok(bytes);
    };
    let mut answer = Answer(CRYPT_INTEGER_BLOB::default());
    // SAFETY: as in `seal`.
    unsafe {
        let (input, output) = (blob(secret)?, &raw mut answer.0);
        let flags = CRYPTPROTECT_UI_FORBIDDEN;
        CryptUnprotectData(&input, None, None, None, None, flags, output)?;
    }
    Ok(answer.bytes().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &[u8] = b"nobody else may read this line";

    fn has(bytes: &[u8], part: &[u8]) -> bool {
        bytes.windows(part.len()).any(|window| window == part)
    }

    #[test]
    fn only_a_sealed_file_hides_what_is_in_it() {
        let sealed = seal(SECRET).unwrap();
        assert!(is_sealed(&sealed) && sealed.starts_with(b"RDCP1\0"));
        assert!(!has(&sealed, b"nobody") && !has(&sealed, b"line"));
        assert_ne!(seal(SECRET).unwrap(), sealed, "each one is another one");
        assert_eq!(open(sealed).unwrap(), SECRET);
        assert_eq!(open(seal(b"").unwrap()).unwrap(), b"");
        let large: Vec<u8> = (0..3_000_000).map(|index| (index % 251) as u8).collect();
        assert!(open(seal(&large).unwrap()).unwrap() == large);
    }

    #[test]
    fn a_file_from_before_is_read_as_it_is() {
        for plain in [&b"{ \"pins\": [] }"[..], b"", b"RDCP", b"\x89PNG\r\n"] {
            assert!(!is_sealed(plain));
            assert_eq!(open(plain.to_vec()).unwrap(), plain);
        }
    }

    #[test]
    fn a_damaged_file_never_says_anything_else() {
        let sealed = seal(SECRET).unwrap();
        for index in MAGIC.len()..sealed.len() {
            let mut damaged = sealed.clone();
            damaged[index] ^= 0x40;
            // Windows does not care about a few bytes at the beginning, such as the name of
            // the program that has sealed it.
            match open(damaged) {
                Ok(plain) => assert_eq!(plain, SECRET, "at {index}"),
                Err(_) => continue,
            }
            assert!(index < sealed.len() / 2, "at {index}");
        }
        assert!(open(sealed[..sealed.len() - 5].to_vec()).is_err());
        assert!(open(MAGIC.to_vec()).is_err());
    }
}
