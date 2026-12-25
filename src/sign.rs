//! Who signed a program, checked the way Windows itself does it (Authenticode).
//!
//! A copy of Rewind that carries such a signature only installs updates of the same
//! publisher. That comes on top of the update's own signature, see update.rs.

use anyhow::{anyhow, Result};
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::OnceLock;
use windows::core::{HRESULT, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Security::Cryptography::{CertGetNameStringW, CERT_NAME_SIMPLE_DISPLAY_TYPE};
use windows::Win32::Security::WinTrust::*;

/// The publisher's name, if the file is signed and Windows trusts the signature.
pub fn publisher(file: &Path) -> Result<String> {
    let r = match check(file, true) {
        // Whether the certificate was withdrawn can't be looked up right now, for example offline.
        Err(CERT_E_REVOCATION_FAILURE | CRYPT_E_REVOCATION_OFFLINE) => check(file, false),
        r => r,
    };
    r.map_err(|e| match e {
        TRUST_E_NOSIGNATURE | TRUST_E_SUBJECT_FORM_UNKNOWN | TRUST_E_PROVIDER_UNKNOWN => anyhow!("it has no signature"),
        TRUST_E_BAD_DIGEST => anyhow!("it was changed after it was signed"),
        CERT_E_REVOKED | CRYPT_E_REVOKED => anyhow!("its certificate was withdrawn"),
        CERT_E_EXPIRED => anyhow!("its certificate has expired"),
        CERT_E_UNTRUSTEDROOT | CERT_E_CHAINING => anyhow!("Windows doesn't know who issued its certificate"),
        e => anyhow!("Windows doesn't accept its signature ({:08x})", e.0),
    })
}

/// Who signed this copy of Rewind, or None when nobody did. Can take a second the first time.
pub fn mine() -> Option<&'static str> {
    MINE.get_or_init(|| std::env::current_exe().ok().and_then(|p| publisher(&p).ok())).as_deref()
}

/// The same, without waiting: None as long as nobody has asked for it.
pub fn known() -> Option<&'static str> {
    MINE.get()?.as_deref()
}

static MINE: OnceLock<Option<String>> = OnceLock::new();

fn check(file: &Path, withdrawn: bool) -> std::result::Result<String, HRESULT> {
    let path: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    let mut info = WINTRUST_FILE_INFO { cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32, pcwszFilePath: PCWSTR(path.as_ptr()), ..Default::default() };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: if withdrawn { WTD_REVOKE_WHOLECHAIN } else { WTD_REVOKE_NONE },
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: if withdrawn { WTD_REVOCATION_CHECK_CHAIN_EXCLUDE_ROOT } else { WTD_REVOCATION_CHECK_NONE } | WTD_DISABLE_MD2_MD4,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // This "window" means: never ask the user anything.
    let nobody = HWND(INVALID_HANDLE_VALUE.0);
    unsafe {
        let r = HRESULT(WinVerifyTrust(nobody, &mut action, &mut data as *mut _ as *mut c_void));
        let name = signer(data.hWVTStateData);
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(nobody, &mut action, &mut data as *mut _ as *mut c_void);
        // Test builds can trust one self-made certificate, so that signed updates can be tried
        // without changing what Windows trusts. Release builds don't have this.
        #[cfg(feature = "live-ui")]
        if r == CERT_E_UNTRUSTEDROOT && name.is_some() && name == std::env::var("REWIND_TEST_SIGNER").ok() {
            return Ok(name.unwrap_or_default());
        }
        if r.is_err() {
            return Err(r);
        }
        name.ok_or(TRUST_E_NOSIGNATURE)
    }
}

/// The name in the certificate a file was signed with, out of what the check left behind.
unsafe fn signer(state: HANDLE) -> Option<String> {
    let data = WTHelperProvDataFromStateData(state);
    if data.is_null() {
        return None;
    }
    let s = WTHelperGetProvSignerFromChain(data, 0, false, 0).as_ref()?;
    let cert = s.pasCertChain.as_ref().filter(|_| s.csCertChain > 0)?.pCert;
    if cert.is_null() {
        return None;
    }
    let mut name = [0u16; 256];
    let n = CertGetNameStringW(cert, CERT_NAME_SIMPLE_DISPLAY_TYPE, 0, None, Some(&mut name)) as usize;
    (n > 1).then(|| String::from_utf16_lossy(&name[..n - 1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_publishers() {
        // Windows' own programs: some have their signature inside, which is the kind this is about.
        let win = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let Some((file, name)) = ["explorer.exe", r"System32\ntoskrnl.exe", r"System32\smss.exe"].iter().map(|f| Path::new(&win).join(f)).find_map(|p| check(&p, false).ok().map(|n| (p, n))) else {
            eprintln!("no signed program found to try it with");
            return;
        };
        assert!(name.starts_with("Microsoft"), "{name}");
        // One changed byte, and it's refused.
        let copy = std::env::temp_dir().join(format!("rewind-signed-{}.exe", crate::util::qpc_hns()));
        let mut b = std::fs::read(&file).unwrap();
        std::fs::write(&copy, &b).unwrap();
        assert_eq!(check(&copy, false), Ok(name));
        let mid = b.len() / 2;
        b[mid] ^= 1;
        std::fs::write(&copy, &b).unwrap();
        assert!(publisher(&copy).unwrap_err().to_string().contains("changed after"));
        let _ = std::fs::remove_file(copy);
    }

    #[test]
    fn unsigned_is_nobody() {
        assert!(publisher(&std::env::current_exe().unwrap()).unwrap_err().to_string().contains("no signature"));
        assert!(publisher(Path::new(r"C:\there\is\nothing.exe")).is_err());
    }
}
