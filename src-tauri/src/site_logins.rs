//! Encrypted Site Logins vault using Windows DPAPI (`CryptProtectData` / `CryptUnprotectData`).
//!
//! Passwords are encrypted per-Windows-user on disk (`%APPDATA%/HDM/site_logins.dpapi`)
//! and never written in plaintext or emitted to the frontend.

use crate::engine::encode_basic_auth;
use crate::storage;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use url::Url;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SiteLoginRecord {
    pub id: String,
    /// Domain, wildcard (`*.example.com`), or URL prefix (`https://files.example.com/private`).
    pub pattern: String,
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SiteLoginPublic {
    pub id: String,
    pub pattern: String,
    pub username: String,
    pub has_password: bool,
}

impl From<&SiteLoginRecord> for SiteLoginPublic {
    fn from(r: &SiteLoginRecord) -> Self {
        Self {
            id: r.id.clone(),
            pattern: r.pattern.clone(),
            username: r.username.clone(),
            has_password: !r.password.is_empty(),
        }
    }
}

fn vault_path() -> PathBuf {
    storage::app_data_dir().join("site_logins.dpapi")
}

#[cfg(target_os = "windows")]
mod dpapi {
    use std::ptr;

    #[repr(C)]
    struct DataBlob {
        cb_data: u32,
        pb_data: *mut u8,
    }

    #[link(name = "crypt32")]
    extern "system" {
        fn CryptProtectData(
            pDataIn: *const DataBlob,
            szDataDescr: *const u16,
            pOptionalEntropy: *const DataBlob,
            pvReserved: *mut core::ffi::c_void,
            pPromptStruct: *mut core::ffi::c_void,
            dwFlags: u32,
            pDataOut: *mut DataBlob,
        ) -> i32;
        fn CryptUnprotectData(
            pDataIn: *const DataBlob,
            ppszDataDescr: *mut *mut u16,
            pOptionalEntropy: *const DataBlob,
            pvReserved: *mut core::ffi::c_void,
            pPromptStruct: *mut core::ffi::c_void,
            dwFlags: u32,
            pDataOut: *mut DataBlob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(hMem: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
    }

    const CRYPTPROTECT_UI_FORBIDDEN: u32 = 0x1;

    pub fn protect(plain: &[u8]) -> Result<Vec<u8>, String> {
        let mut input = DataBlob {
            cb_data: u32::try_from(plain.len()).map_err(|_| "Vault too large")?,
            pb_data: plain.as_ptr() as *mut u8,
        };
        let mut output = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptProtectData(
                &mut input,
                ptr::null(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err("DPAPI CryptProtectData failed".to_string());
        }
        let slice = unsafe { std::slice::from_raw_parts(output.pb_data, output.cb_data as usize) };
        let res = slice.to_vec();
        unsafe {
            LocalFree(output.pb_data as *mut core::ffi::c_void);
        }
        Ok(res)
    }

    pub fn unprotect(cipher: &[u8]) -> Result<Vec<u8>, String> {
        let mut input = DataBlob {
            cb_data: u32::try_from(cipher.len()).map_err(|_| "Vault corrupted")?,
            pb_data: cipher.as_ptr() as *mut u8,
        };
        let mut output = DataBlob {
            cb_data: 0,
            pb_data: ptr::null_mut(),
        };
        let ok = unsafe {
            CryptUnprotectData(
                &mut input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err("DPAPI CryptUnprotectData failed".to_string());
        }
        let slice = unsafe { std::slice::from_raw_parts(output.pb_data, output.cb_data as usize) };
        let res = slice.to_vec();
        unsafe {
            LocalFree(output.pb_data as *mut core::ffi::c_void);
        }
        Ok(res)
    }
}

#[cfg(not(target_os = "windows"))]
mod dpapi {
    pub fn protect(plain: &[u8]) -> Result<Vec<u8>, String> {
        Ok(plain.to_vec())
    }
    pub fn unprotect(cipher: &[u8]) -> Result<Vec<u8>, String> {
        Ok(cipher.to_vec())
    }
}

pub fn load_records() -> Vec<SiteLoginRecord> {
    let path = vault_path();
    let Ok(bytes) = fs::read(&path) else {
        return Vec::new();
    };
    let Ok(plain) = dpapi::unprotect(&bytes) else {
        return Vec::new();
    };
    serde_json::from_slice(&plain).unwrap_or_default()
}

pub fn save_records(records: &[SiteLoginRecord]) -> Result<(), String> {
    let dir = storage::app_data_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Failed creating app dir: {}", e))?;
    let json = serde_json::to_vec(records).map_err(|e| format!("Serialize error: {}", e))?;
    let cipher = dpapi::protect(&json)?;
    let path = vault_path();
    let tmp = path.with_extension("dpapi.tmp");
    fs::write(&tmp, &cipher).map_err(|e| format!("Write error: {}", e))?;
    fs::rename(&tmp, &path).map_err(|e| format!("Rename error: {}", e))
}

pub fn upsert_record(
    id: Option<String>,
    pattern: String,
    username: String,
    password: String,
) -> Result<Vec<SiteLoginPublic>, String> {
    let pat = pattern.trim().to_string();
    let user = username.trim().to_string();
    if pat.is_empty() || user.is_empty() {
        return Err("Site pattern and username are required".to_string());
    }
    let mut records = load_records();
    if let Some(target_id) = id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(rec) = records.iter_mut().find(|r| r.id == target_id) {
            rec.pattern = pat;
            rec.username = user;
            if !password.is_empty() {
                rec.password = password;
            }
        } else {
            records.push(SiteLoginRecord {
                id: target_id.to_string(),
                pattern: pat,
                username: user,
                password,
            });
        }
    } else {
        records.push(SiteLoginRecord {
            id: Uuid::new_v4().to_string(),
            pattern: pat,
            username: user,
            password,
        });
    }
    save_records(&records)?;
    Ok(records.iter().map(SiteLoginPublic::from).collect())
}

pub fn delete_record(id: &str) -> Result<Vec<SiteLoginPublic>, String> {
    let mut records = load_records();
    records.retain(|r| r.id != id);
    save_records(&records)?;
    Ok(records.iter().map(SiteLoginPublic::from).collect())
}

/// Matches a URL against saved site logins (most specific URL prefix / host wins).
pub fn match_basic_auth_for_url(records: &[SiteLoginRecord], raw_url: &str) -> Option<String> {
    let parsed = Url::parse(raw_url).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let host_no_www = host.strip_prefix("www.").unwrap_or(&host);
    let url_lower = raw_url.to_ascii_lowercase();

    let mut best: Option<(usize, &SiteLoginRecord)> = None;
    for rec in records {
        let p = rec.pattern.trim().to_ascii_lowercase();
        if p.is_empty() {
            continue;
        }
        let score = if p.starts_with("http://") || p.starts_with("https://") {
            if url_lower.starts_with(&p) {
                p.len() + 1000
            } else {
                continue;
            }
        } else if let Some(suffix) = p.strip_prefix("*.") {
            if host_no_www == suffix || host_no_www.ends_with(&format!(".{}", suffix)) {
                suffix.len()
            } else {
                continue;
            }
        } else {
            let clean = p.strip_prefix("www.").unwrap_or(&p);
            if host_no_www == clean {
                clean.len() + 500
            } else {
                continue;
            }
        };

        if best.map_or(true, |(bs, _)| score > bs) {
            best = Some((score, rec));
        }
    }

    best.map(|(_, rec)| encode_basic_auth(&rec.username, &rec.password))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dpapi_roundtrip_and_pattern_matching() {
        let payload = b"secret-vault-json-test";
        let enc = dpapi::protect(payload).expect("protect must succeed");
        #[cfg(target_os = "windows")]
        assert_ne!(enc.as_slice(), payload, "DPAPI must encrypt bytes");
        let dec = dpapi::unprotect(&enc).expect("unprotect must succeed");
        assert_eq!(dec.as_slice(), payload);

        let recs = vec![
            SiteLoginRecord {
                id: "1".into(),
                pattern: "*.example.org".into(),
                username: "wild".into(),
                password: "pw1".into(),
            },
            SiteLoginRecord {
                id: "2".into(),
                pattern: "https://dl.example.org/vip/".into(),
                username: "vip".into(),
                password: "pw2".into(),
            },
        ];
        // Specific URL prefix beats wildcard domain
        assert_eq!(
            match_basic_auth_for_url(&recs, "https://dl.example.org/vip/archive.zip"),
            Some(encode_basic_auth("vip", "pw2"))
        );
        // Subdomain falls back to wildcard
        assert_eq!(
            match_basic_auth_for_url(&recs, "https://cdn.example.org/file.zip"),
            Some(encode_basic_auth("wild", "pw1"))
        );
        // Unrelated host gets None
        assert_eq!(
            match_basic_auth_for_url(&recs, "https://other.net/file.zip"),
            None
        );
    }
}
