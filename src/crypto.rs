//! SHA-256, ECDSA signature checks and random bytes, all from Windows' own crypto
//! library (CNG), so Rewind ships no crypto code of its own.

use anyhow::{bail, Result};
use std::io::Read;
use windows::Win32::Security::Cryptography::*;

pub fn random(n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    unsafe {
        let _ = BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG);
    }
    b
}

pub fn sha256_reader(r: &mut dyn Read) -> Result<[u8; 32]> {
    unsafe {
        let mut h = BCRYPT_HASH_HANDLE::default();
        BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &mut h, None, None, 0).ok()?;
        let mut out = [0u8; 32];
        let res = (|| -> Result<()> {
            let mut buf = vec![0u8; 1 << 20];
            loop {
                let n = r.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                BCryptHashData(h, &buf[..n], 0).ok()?;
            }
            BCryptFinishHash(h, &mut out, 0).ok()?;
            Ok(())
        })();
        let _ = BCryptDestroyHash(h);
        res.map(|_| out)
    }
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    sha256_reader(&mut std::io::Cursor::new(data)).unwrap_or_default()
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Decrypt what was encrypted with AES block by block (ECB), with the usual padding at the end.
pub fn decrypt_aes(key: &[u8], data: &[u8]) -> Result<Vec<u8>> {
    unsafe {
        let mut k = BCRYPT_KEY_HANDLE::default();
        BCryptGenerateSymmetricKey(BCRYPT_AES_ECB_ALG_HANDLE, &mut k, None, key, 0).ok()?;
        let mut out = vec![0u8; data.len()];
        let mut n = 0u32;
        let r = BCryptDecrypt(k, Some(data), None, None, Some(&mut out), &mut n, BCRYPT_BLOCK_PADDING).ok();
        let _ = BCryptDestroyKey(k);
        r?;
        out.truncate(n as usize);
        Ok(out)
    }
}

/// Check an ECDSA P-256 signature (64 bytes, r then s) of a SHA-256 hash.
/// `public_xy` is the public key's X and Y (64 bytes).
pub fn verify_p256(public_xy: &[u8], hash: &[u8; 32], signature: &[u8]) -> Result<()> {
    if public_xy.len() != 64 || signature.len() != 64 {
        bail!("the signature has the wrong size");
    }
    // BCRYPT_ECCKEY_BLOB: magic "ECS1", key size, X, Y.
    let mut blob = Vec::with_capacity(72);
    blob.extend_from_slice(&0x3153_4345u32.to_le_bytes());
    blob.extend_from_slice(&32u32.to_le_bytes());
    blob.extend_from_slice(public_xy);
    unsafe {
        let mut key = BCRYPT_KEY_HANDLE::default();
        BCryptImportKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, None, BCRYPT_ECCPUBLIC_BLOB, &mut key, &blob, 0).ok()?;
        let st = BCryptVerifySignature(key, None, hash, signature, BCRYPT_FLAGS(0));
        let _ = BCryptDestroyKey(key);
        if st.is_err() {
            bail!("the signature doesn't match");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_value() {
        assert_eq!(hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn rejects_a_wrong_signature() {
        assert!(verify_p256(&crate::update::PUBLIC_KEY, &sha256(b"abc"), &[7u8; 64]).is_err());
        assert!(verify_p256(&crate::update::PUBLIC_KEY, &sha256(b"abc"), &[]).is_err());
    }
}
