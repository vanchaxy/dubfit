//! The secret store: API keys by name, kept out of settings, projects, logs
//! and git.
//!
//! * Windows: the Credential Manager, generic credentials named
//!   `DubFitter/<name>` ([`CredentialStore`], the only unsafe code of the
//!   crate).
//! * Elsewhere (development and tests): process memory ([`MemoryStore`]),
//!   which also reads `DUBFIT_AD_CLASSIFIER_KEY` for the ad classifier's
//!   key when nothing was set.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, RwLock};

/// The ad classifier's key.
pub const AD_CLASSIFIER: &str = "ad-classifier";
/// The environment variable read for [`AD_CLASSIFIER`] outside Windows
/// (and by the CLI when the store has no key).
pub const AD_CLASSIFIER_ENV: &str = "DUBFIT_AD_CLASSIFIER_KEY";

#[derive(Debug, thiserror::Error)]
#[error("secret store: {0}")]
pub struct SecretError(pub String);

/// Keys by name. Implementations never log values.
pub trait SecretStore: Send + Sync {
    fn get(&self, name: &str) -> Result<Option<String>, SecretError>;
    fn set(&self, name: &str, value: &str) -> Result<(), SecretError>;
    fn delete(&self, name: &str) -> Result<(), SecretError>;
    /// Where values are kept, in words (`Windows Credential Manager`,
    /// `memory`, `environment`).
    fn place(&self, name: &str) -> String;
}

/// Process memory, falling back to an environment variable per name.
#[derive(Default)]
pub struct MemoryStore {
    values: Mutex<HashMap<String, String>>,
    /// name → environment variable read when no value was set.
    env: HashMap<String, String>,
}

impl MemoryStore {
    /// No environment fallback (tests).
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads `DUBFIT_AD_CLASSIFIER_KEY` for the ad classifier's key.
    pub fn with_env() -> Self {
        Self {
            values: Mutex::default(),
            env: HashMap::from([(AD_CLASSIFIER.to_string(), AD_CLASSIFIER_ENV.to_string())]),
        }
    }

    fn values(&self) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
        self.values.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn env_value(&self, name: &str) -> Option<String> {
        let var = self.env.get(name)?;
        std::env::var(var).ok().filter(|v| !v.trim().is_empty())
    }
}

impl SecretStore for MemoryStore {
    fn get(&self, name: &str) -> Result<Option<String>, SecretError> {
        let v = self.values().get(name).cloned();
        Ok(v.or_else(|| self.env_value(name)))
    }

    fn set(&self, name: &str, value: &str) -> Result<(), SecretError> {
        self.values().insert(name.into(), value.into());
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<(), SecretError> {
        self.values().remove(name);
        Ok(())
    }

    fn place(&self, name: &str) -> String {
        let set = self.values().contains_key(name);
        match self.env.get(name) {
            Some(var) if !set && self.env_value(name).is_some() => format!("environment ({var})"),
            _ => "memory".into(),
        }
    }
}

/// The platform's store: the Credential Manager on Windows, else memory
/// with the environment fallback.
pub fn default_store() -> Arc<dyn SecretStore> {
    #[cfg(windows)]
    {
        Arc::new(CredentialStore)
    }
    #[cfg(not(windows))]
    {
        Arc::new(MemoryStore::with_env())
    }
}

fn global() -> &'static RwLock<Arc<dyn SecretStore>> {
    static G: OnceLock<RwLock<Arc<dyn SecretStore>>> = OnceLock::new();
    G.get_or_init(|| RwLock::new(default_store()))
}

/// The process's secret store ([`default_store`] unless replaced).
pub fn store() -> Arc<dyn SecretStore> {
    global().read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Replaces the process's secret store (tests).
pub fn set_store(s: Arc<dyn SecretStore>) {
    *global().write().unwrap_or_else(|e| e.into_inner()) = s;
}

#[cfg(windows)]
pub use win::CredentialStore;

#[cfg(windows)]
mod win {
    #![allow(
        unsafe_code,
        reason = "Credential Manager calls (CredReadW / CredWriteW / CredDeleteW)"
    )]

    use super::{SecretError, SecretStore};
    use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
        CredReadW, CredWriteW,
    };

    /// Windows Credential Manager, generic credentials `DubFitter/<name>`.
    pub struct CredentialStore;

    fn target(name: &str) -> Vec<u16> {
        format!("DubFitter/{name}")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect()
    }

    fn last_error(what: &str) -> SecretError {
        // SAFETY: reads the calling thread's last-error code.
        let code = unsafe { GetLastError() };
        SecretError(format!("{what} failed (Windows error {code})"))
    }

    impl SecretStore for CredentialStore {
        fn get(&self, name: &str) -> Result<Option<String>, SecretError> {
            let t = target(name);
            let mut p: *mut CREDENTIALW = std::ptr::null_mut();
            // SAFETY: `t` is a NUL-terminated UTF-16 string that outlives
            // the call; `p` receives a buffer we free with `CredFree`.
            let ok = unsafe { CredReadW(t.as_ptr(), CRED_TYPE_GENERIC, 0, &mut p) };
            if ok == 0 {
                // SAFETY: as in `last_error`.
                if unsafe { GetLastError() } == ERROR_NOT_FOUND {
                    return Ok(None);
                }
                return Err(last_error("reading the credential"));
            }
            // SAFETY: `p` is a valid CREDENTIALW from CredReadW; its blob
            // has `CredentialBlobSize` bytes.
            let v = unsafe {
                let c = &*p;
                let n = c.CredentialBlobSize as usize;
                let bytes = if n == 0 || c.CredentialBlob.is_null() {
                    Vec::new()
                } else {
                    std::slice::from_raw_parts(c.CredentialBlob, n).to_vec()
                };
                CredFree(p as *const core::ffi::c_void);
                bytes
            };
            String::from_utf8(v)
                .map(Some)
                .map_err(|_| SecretError("the stored credential is not text".into()))
        }

        fn set(&self, name: &str, value: &str) -> Result<(), SecretError> {
            let mut t = target(name);
            let mut user: Vec<u16> = "DubFitter".encode_utf16().chain(Some(0)).collect();
            let mut blob = value.as_bytes().to_vec();
            let c = CREDENTIALW {
                Type: CRED_TYPE_GENERIC,
                TargetName: t.as_mut_ptr(),
                CredentialBlobSize: blob.len() as u32,
                CredentialBlob: blob.as_mut_ptr(),
                Persist: CRED_PERSIST_LOCAL_MACHINE,
                UserName: user.as_mut_ptr(),
                ..Default::default()
            };
            // SAFETY: every pointer in `c` points into buffers alive for
            // the call.
            let ok = unsafe { CredWriteW(&c, 0) };
            blob.iter_mut().for_each(|b| *b = 0);
            if ok == 0 {
                return Err(last_error("saving the credential"));
            }
            Ok(())
        }

        fn delete(&self, name: &str) -> Result<(), SecretError> {
            let t = target(name);
            // SAFETY: `t` is a NUL-terminated UTF-16 string alive for the call.
            let ok = unsafe { CredDeleteW(t.as_ptr(), CRED_TYPE_GENERIC, 0) };
            // SAFETY: as in `last_error`.
            if ok == 0 && unsafe { GetLastError() } != ERROR_NOT_FOUND {
                return Err(last_error("removing the credential"));
            }
            Ok(())
        }

        fn place(&self, _name: &str) -> String {
            "Windows Credential Manager".into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_and_env_stores() {
        let m = MemoryStore::new();
        assert_eq!(m.get(AD_CLASSIFIER).unwrap(), None);
        m.set(AD_CLASSIFIER, "test-value-1").unwrap();
        assert_eq!(
            m.get(AD_CLASSIFIER).unwrap().as_deref(),
            Some("test-value-1")
        );
        assert_eq!(m.place(AD_CLASSIFIER), "memory");
        m.delete(AD_CLASSIFIER).unwrap();
        assert_eq!(m.get(AD_CLASSIFIER).unwrap(), None);
        // The environment fallback, under a name of its own so the test
        // does not depend on the process environment.
        let var = "DUBFIT_SECRETS_TEST_ONLY";
        let e = MemoryStore {
            values: Mutex::default(),
            env: HashMap::from([("x".to_string(), var.to_string())]),
        };
        assert_eq!(e.get("x").unwrap(), None);
        // `set_var` is unsafe in edition 2024: use a variable that is
        // already set instead.
        let path_store = MemoryStore {
            values: Mutex::default(),
            env: HashMap::from([("p".to_string(), "PATH".to_string())]),
        };
        assert!(path_store.get("p").unwrap().is_some());
        assert_eq!(path_store.place("p"), "environment (PATH)");
        path_store.set("p", "v").unwrap();
        assert_eq!(path_store.get("p").unwrap().as_deref(), Some("v"));
        assert_eq!(path_store.place("p"), "memory");
    }
}
