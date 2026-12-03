//! Secrets in Windows Credential Manager (generic credentials, this user, this machine).
//! Nothing here logs or returns a secret except `get`; show users `mask` instead.

use anyhow::Result;

/// The Claude API key's Credential Manager target name.
pub const ANTHROPIC_KEY: &str = "Gizmo/anthropic-api-key";

/// A secret for display: a known prefix and the last four characters, e.g. `sk-ant-…a1b2`.
/// Short values show nothing but the ellipsis.
pub fn mask(v: &str) -> String {
    const PREFIX: &str = "sk-ant-";
    let v = v.trim();
    let chars: Vec<char> = v.chars().collect();
    if chars.len() < 8 {
        return "…".into();
    }
    let last: String = chars[chars.len() - 4..].iter().collect();
    let prefix = if v.starts_with(PREFIX) && chars.len() >= PREFIX.len() + 8 {
        PREFIX
    } else {
        ""
    };
    format!("{prefix}…{last}")
}

/// The secret stored under `name`, or None if there is none (or it can't be read).
pub fn get(name: &str) -> Option<String> {
    imp::get(name)
}

/// Store `value` under `name`, replacing any existing value.
pub fn set(name: &str, value: &str) -> Result<()> {
    imp::set(name, value)
}

/// Remove the secret stored under `name`. Removing one that isn't there is not an error.
pub fn delete(name: &str) -> Result<()> {
    imp::delete(name)
}

#[cfg(windows)]
mod imp {
    use anyhow::{bail, Result};
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NOT_FOUND};
    use windows_sys::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE,
        CRED_TYPE_GENERIC,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    pub fn get(name: &str) -> Option<String> {
        let target = wide(name);
        let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: `target` is NUL-terminated and outlives the call; on success `cred` points
        // to a buffer owned by the system that we copy from and then release with CredFree.
        unsafe {
            if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred) == 0 || cred.is_null() {
                let code = GetLastError();
                if code != ERROR_NOT_FOUND {
                    // The code only: never the value.
                    tracing::debug!("Credential Manager couldn't read {name} (error {code})");
                }
                return None;
            }
            let c = &*cred;
            if !c.CredentialBlobSize.is_multiple_of(2) {
                // Not UTF-16 text: something else wrote this credential.
                CredFree(cred as *const _);
                return None;
            }
            let bytes = if c.CredentialBlob.is_null() {
                &[][..]
            } else {
                std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize)
            };
            let units: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| u16::from_le_bytes(*b))
                .collect();
            let value = String::from_utf16(&units).ok();
            CredFree(cred as *const _);
            value.filter(|v| !v.is_empty())
        }
    }

    pub fn set(name: &str, value: &str) -> Result<()> {
        let mut target = wide(name);
        // UTF-16LE, no terminator: the encoding cmdkey and the Credential Manager UI use.
        let mut blob: Vec<u8> = value.encode_utf16().flat_map(u16::to_le_bytes).collect();
        // SAFETY: every pointer in `cred` refers to a local buffer that outlives the call;
        // CredWriteW copies what it needs.
        let ok = unsafe {
            let mut cred: CREDENTIALW = std::mem::zeroed();
            cred.Type = CRED_TYPE_GENERIC;
            cred.TargetName = target.as_mut_ptr();
            cred.CredentialBlobSize = blob.len() as u32;
            cred.CredentialBlob = blob.as_mut_ptr();
            cred.Persist = CRED_PERSIST_LOCAL_MACHINE;
            CredWriteW(&cred, 0)
        };
        blob.iter_mut().for_each(|b| *b = 0);
        if ok == 0 {
            // SAFETY: no preconditions.
            bail!(
                "Credential Manager refused to save {name} (error {})",
                unsafe { GetLastError() }
            );
        }
        Ok(())
    }

    pub fn delete(name: &str) -> Result<()> {
        let target = wide(name);
        // SAFETY: `target` is NUL-terminated and outlives the call.
        if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
            // SAFETY: no preconditions.
            let err = unsafe { GetLastError() };
            if err != ERROR_NOT_FOUND {
                bail!("Credential Manager refused to delete {name} (error {err})");
            }
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use anyhow::{bail, Result};

    pub fn get(_name: &str) -> Option<String> {
        None
    }

    pub fn set(name: &str, _value: &str) -> Result<()> {
        bail!("no credential store on this platform; can't save {name}")
    }

    pub fn delete(_name: &str) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_keeps_last_four() {
        assert_eq!(mask("sk-ant-abcdef1234"), "sk-ant-…1234");
        assert_eq!(mask("abc"), "…");
    }

    #[cfg(windows)]
    #[test]
    fn roundtrip() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let name = format!("Gizmo/test-{}-{nanos}", std::process::id());
        assert_eq!(get(&name), None);
        set(&name, "sk-ant-test-value-0001").unwrap();
        let got = get(&name);
        delete(&name).unwrap();
        assert!(
            got.as_deref() == Some("sk-ant-test-value-0001"),
            "value did not round-trip"
        );
        assert_eq!(get(&name), None);
        // Deleting a missing credential is not an error.
        delete(&name).unwrap();
    }
}
