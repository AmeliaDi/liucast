use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum SecretKey {
    TwitchStreamKey,
    YouTubeStreamKey,
    TikTokStreamKey,
    GenericStreamKey,
    OAuthAccessToken,
    OAuthRefreshToken,
    TwitchOAuthAccessToken,
    TwitchOAuthRefreshToken,
    YouTubeOAuthAccessToken,
    YouTubeOAuthRefreshToken,
    TikTokOAuthAccessToken,
    TikTokOAuthRefreshToken,
    TwitchOAuthSession,
    YouTubeOAuthSession,
    TikTokOAuthSession,
}

impl SecretKey {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TwitchStreamKey => "twitch-stream-key",
            Self::YouTubeStreamKey => "youtube-stream-key",
            Self::TikTokStreamKey => "tiktok-stream-key",
            Self::GenericStreamKey => "generic-stream-key",
            Self::OAuthAccessToken => "oauth-access-token",
            Self::OAuthRefreshToken => "oauth-refresh-token",
            Self::TwitchOAuthAccessToken => "twitch-oauth-access-token",
            Self::TwitchOAuthRefreshToken => "twitch-oauth-refresh-token",
            Self::YouTubeOAuthAccessToken => "youtube-oauth-access-token",
            Self::YouTubeOAuthRefreshToken => "youtube-oauth-refresh-token",
            Self::TikTokOAuthAccessToken => "tiktok-oauth-access-token",
            Self::TikTokOAuthRefreshToken => "tiktok-oauth-refresh-token",
            Self::TwitchOAuthSession => "twitch-oauth-session",
            Self::YouTubeOAuthSession => "youtube-oauth-session",
            Self::TikTokOAuthSession => "tiktok-oauth-session",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SecretError {
    Unavailable(String),
    Backend(String),
    InvalidSecret(String),
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(message) => write!(f, "secret store unavailable: {message}"),
            Self::Backend(message) => write!(f, "secret store error: {message}"),
            Self::InvalidSecret(message) => write!(f, "invalid secret: {message}"),
        }
    }
}

impl std::error::Error for SecretError {}

pub trait SecretStore {
    fn get(&self, key: SecretKey) -> Result<Option<String>, SecretError>;
    fn set(&self, key: SecretKey, value: &str) -> Result<(), SecretError>;
    fn delete(&self, key: SecretKey) -> Result<(), SecretError>;
}

impl<T: SecretStore + ?Sized> SecretStore for &T {
    fn get(&self, key: SecretKey) -> Result<Option<String>, SecretError> {
        (**self).get(key)
    }

    fn set(&self, key: SecretKey, value: &str) -> Result<(), SecretError> {
        (**self).set(key, value)
    }

    fn delete(&self, key: SecretKey) -> Result<(), SecretError> {
        (**self).delete(key)
    }
}

#[derive(Default)]
pub struct MemorySecretStore {
    values: Mutex<HashMap<SecretKey, String>>,
}

impl SecretStore for MemorySecretStore {
    fn get(&self, key: SecretKey) -> Result<Option<String>, SecretError> {
        Ok(self
            .values
            .lock()
            .map_err(|_| SecretError::Backend("memory store lock poisoned".into()))?
            .get(&key)
            .cloned())
    }

    fn set(&self, key: SecretKey, value: &str) -> Result<(), SecretError> {
        self.values
            .lock()
            .map_err(|_| SecretError::Backend("memory store lock poisoned".into()))?
            .insert(key, value.to_string());
        Ok(())
    }

    fn delete(&self, key: SecretKey) -> Result<(), SecretError> {
        self.values
            .lock()
            .map_err(|_| SecretError::Backend("memory store lock poisoned".into()))?
            .remove(&key);
        Ok(())
    }
}

pub struct SystemSecretStore {
    service: String,
}

impl SystemSecretStore {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    fn description(&self, key: SecretKey) -> String {
        format!("{}:{}", self.service, key.as_str())
    }
}

impl SecretStore for SystemSecretStore {
    fn get(&self, key: SecretKey) -> Result<Option<String>, SecretError> {
        platform::get(&self.description(key))
    }

    fn set(&self, key: SecretKey, value: &str) -> Result<(), SecretError> {
        if value.as_bytes().contains(&0) {
            return Err(SecretError::InvalidSecret(
                "NUL bytes are not valid in a system credential".into(),
            ));
        }
        platform::set(&self.description(key), value.as_bytes())
    }

    fn delete(&self, key: SecretKey) -> Result<(), SecretError> {
        platform::delete(&self.description(key))
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;

    pub(super) fn get(description: &str) -> Result<Option<String>, SecretError> {
        linux_keyring::get(description)
    }

    pub(super) fn set(description: &str, value: &[u8]) -> Result<(), SecretError> {
        linux_keyring::set(description, value)
    }

    pub(super) fn delete(description: &str) -> Result<(), SecretError> {
        linux_keyring::delete(description)
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::*;

    pub(super) fn get(description: &str) -> Result<Option<String>, SecretError> {
        windows_credentials::get(description)
    }

    pub(super) fn set(description: &str, value: &[u8]) -> Result<(), SecretError> {
        windows_credentials::set(description, value)
    }

    pub(super) fn delete(description: &str) -> Result<(), SecretError> {
        windows_credentials::delete(description)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod platform {
    use super::*;

    pub(super) fn get(_description: &str) -> Result<Option<String>, SecretError> {
        Err(SecretError::Unavailable("no system keyring backend".into()))
    }

    pub(super) fn set(_description: &str, _value: &[u8]) -> Result<(), SecretError> {
        Err(SecretError::Unavailable("no system keyring backend".into()))
    }

    pub(super) fn delete(_description: &str) -> Result<(), SecretError> {
        Err(SecretError::Unavailable("no system keyring backend".into()))
    }
}

#[cfg(target_os = "linux")]
mod linux_keyring {
    //! Minimal Linux kernel-keyring backend. It uses the kernel key-management
    //! syscalls directly, so there is no libkeyutils or libdbus dependency.
    //!
    //! The user keyring (`@u`) is a system keyring shared by the user's
    //! sessions. It is not a replacement for a login-managed Secret Service
    //! collection, but it keeps secrets out of plaintext files.
    use std::ffi::{c_long, CString};

    use super::*;

    const KEY_SPEC_USER_KEYRING: c_long = -4;
    const KEYCTL_REVOKE: c_long = 3;
    const KEYCTL_SEARCH: c_long = 10;
    const KEYCTL_READ: c_long = 11;

    #[cfg(target_arch = "x86_64")]
    const SYS_ADD_KEY: c_long = 248;
    #[cfg(target_arch = "x86_64")]
    const SYS_KEYCTL: c_long = 250;
    #[cfg(target_arch = "aarch64")]
    const SYS_ADD_KEY: c_long = 217;
    #[cfg(target_arch = "aarch64")]
    const SYS_KEYCTL: c_long = 219;

    unsafe extern "C" {
        fn syscall(number: c_long, ...) -> c_long;
    }

    // TODO(opt-hw): each secret operation crosses the syscall ABI multiple
    // times; batch only non-sensitive metadata, never secret bytes.
    pub(super) fn set(description: &str, value: &[u8]) -> Result<(), SecretError> {
        let description = cstring(description)?;
        let key_type = CString::new("user").expect("static");
        // SAFETY: all pointers refer to live NUL-terminated strings and `value`
        // remains alive for the duration of the syscall.
        let result = unsafe {
            syscall(
                SYS_ADD_KEY,
                key_type.as_ptr(),
                description.as_ptr(),
                value.as_ptr(),
                value.len() as c_long,
                KEY_SPEC_USER_KEYRING,
            )
        };
        if result < 0 {
            return Err(last_error("add_key"));
        }
        Ok(())
    }

    // TODO(opt-hw): kernel keyring search/read are syscall-bound; cache key IDs
    // (not payloads) if profiling shows frequent credential lookups.
    pub(super) fn get(description: &str) -> Result<Option<String>, SecretError> {
        let Some(id) = search(description)? else {
            return Ok(None);
        };
        // SAFETY: a null buffer with length 0 is the documented way to query
        // the payload size.
        let size = unsafe {
            syscall(
                SYS_KEYCTL,
                KEYCTL_READ,
                id,
                std::ptr::null_mut::<u8>(),
                0_i64,
            )
        };
        if size < 0 {
            return Err(last_error("keyctl_read(size)"));
        }
        if size == 0 {
            return Ok(Some(String::new()));
        }
        let mut buffer = vec![0_u8; size as usize];
        // SAFETY: `buffer` is writable for its full length and `id` came from
        // the kernel search call.
        let read = unsafe {
            syscall(
                SYS_KEYCTL,
                KEYCTL_READ,
                id,
                buffer.as_mut_ptr(),
                buffer.len() as c_long,
            )
        };
        if read < 0 {
            return Err(last_error("keyctl_read"));
        }
        buffer.truncate(read as usize);
        String::from_utf8(buffer)
            .map(Some)
            .map_err(|error| SecretError::InvalidSecret(error.to_string()))
    }

    pub(super) fn delete(description: &str) -> Result<(), SecretError> {
        let Some(id) = search(description)? else {
            return Ok(());
        };
        // SAFETY: `id` is a key serial returned by the kernel.
        let result = unsafe { syscall(SYS_KEYCTL, KEYCTL_REVOKE, id) };
        if result < 0 {
            return Err(last_error("keyctl_revoke"));
        }
        Ok(())
    }

    fn search(description: &str) -> Result<Option<c_long>, SecretError> {
        let description = cstring(description)?;
        let key_type = CString::new("user").expect("static");
        // SAFETY: the keyring id and pointers are valid for the syscall.
        let result = unsafe {
            syscall(
                SYS_KEYCTL,
                KEYCTL_SEARCH,
                KEY_SPEC_USER_KEYRING,
                key_type.as_ptr(),
                description.as_ptr(),
                0_i64,
            )
        };
        if result < 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(126) {
                return Ok(None);
            }
            return Err(SecretError::Backend(format!("keyctl_search: {error}")));
        }
        Ok(Some(result))
    }

    fn cstring(value: &str) -> Result<CString, SecretError> {
        CString::new(value).map_err(|_| SecretError::InvalidSecret("NUL in key name".into()))
    }

    fn last_error(operation: &str) -> SecretError {
        SecretError::Backend(format!("{operation}: {}", std::io::Error::last_os_error()))
    }
}

#[cfg(target_os = "windows")]
mod windows_credentials {
    use std::ffi::c_void;

    use super::*;

    const CRED_TYPE_GENERIC: u32 = 1;
    const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;
    const ERROR_NOT_FOUND: u32 = 1168;

    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    // TODO(opt-hw): this repr(C) layout mirrors the Windows SDK ABI. Keep it in
    // one place and validate size/alignment in Windows CI before considering
    // any native optimization.
    #[repr(C)]
    struct CredentialW {
        flags: u32,
        kind: u32,
        target_name: *mut u16,
        comment: *mut u16,
        last_written: FileTime,
        credential_blob_size: u32,
        credential_blob: *mut u8,
        persist: u32,
        attribute_count: u32,
        attributes: *mut c_void,
        target_alias: *mut u16,
        user_name: *mut u16,
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn CredWriteW(credential: *const CredentialW, flags: u32) -> i32;
        fn CredReadW(
            target_name: *const u16,
            kind: u32,
            flags: u32,
            credential: *mut *mut CredentialW,
        ) -> i32;
        fn CredDeleteW(target_name: *const u16, kind: u32, flags: u32) -> i32;
        fn CredFree(buffer: *mut c_void);
    }

    // TODO(opt-hw): Credential Manager calls are OS/UI-latency bound; keep them
    // off the UI thread rather than replacing the FFI with assembly.
    pub(super) fn set(target: &str, value: &[u8]) -> Result<(), SecretError> {
        let target_name = wide(target);
        let mut user_name = wide("LiuCast");
        let credential = CredentialW {
            flags: 0,
            kind: CRED_TYPE_GENERIC,
            target_name: target_name.as_ptr() as *mut u16,
            comment: std::ptr::null_mut(),
            last_written: FileTime { low: 0, high: 0 },
            credential_blob_size: value.len() as u32,
            credential_blob: value.as_ptr() as *mut u8,
            persist: CRED_PERSIST_LOCAL_MACHINE,
            attribute_count: 0,
            attributes: std::ptr::null_mut(),
            target_alias: std::ptr::null_mut(),
            user_name: user_name.as_mut_ptr(),
        };
        // SAFETY: the credential and all referenced buffers stay alive for the
        // duration of the call.
        let ok = unsafe { CredWriteW(&credential, 0) };
        if ok == 0 {
            return Err(last_error("CredWriteW"));
        }
        Ok(())
    }

    // TODO(opt-hw): CredReadW allocates through the OS; reuse only the caller's
    // secure buffer strategy, not long-lived plaintext copies.
    pub(super) fn get(target: &str) -> Result<Option<String>, SecretError> {
        let target_name = wide(target);
        let mut credential: *mut CredentialW = std::ptr::null_mut();
        // SAFETY: the output pointer is valid and the target is NUL-terminated.
        let ok = unsafe { CredReadW(target_name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) };
        if ok == 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
                return Ok(None);
            }
            return Err(SecretError::Backend(format!("CredReadW: {error}")));
        }
        if credential.is_null() {
            return Ok(None);
        }
        // SAFETY: a successful CredReadW returns an owned credential.
        let credential_ref = unsafe { &*credential };
        let bytes = if credential_ref.credential_blob_size == 0 {
            &[]
        } else {
            // SAFETY: the blob pointer and size came from Credential Manager.
            unsafe {
                std::slice::from_raw_parts(
                    credential_ref.credential_blob,
                    credential_ref.credential_blob_size as usize,
                )
            }
        };
        let secret = String::from_utf8(bytes.to_vec())
            .map_err(|error| SecretError::InvalidSecret(error.to_string()));
        // SAFETY: the credential was allocated by CredReadW.
        unsafe { CredFree(credential.cast()) };
        secret.map(Some)
    }

    pub(super) fn delete(target: &str) -> Result<(), SecretError> {
        let target_name = wide(target);
        // SAFETY: the target is NUL-terminated.
        let ok = unsafe { CredDeleteW(target_name.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if ok == 0 {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
                return Ok(());
            }
            return Err(SecretError::Backend(format!("CredDeleteW: {error}")));
        }
        Ok(())
    }

    fn wide(value: &str) -> Vec<u16> {
        use std::os::windows::ffi::OsStrExt;
        std::ffi::OsStr::new(value)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn last_error(operation: &str) -> SecretError {
        SecretError::Backend(format!("{operation}: {}", std::io::Error::last_os_error()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_store_round_trips_and_deletes() {
        let store = MemorySecretStore::default();
        assert_eq!(store.get(SecretKey::TwitchStreamKey).unwrap(), None);
        store
            .set(SecretKey::TwitchStreamKey, "live_test_secret")
            .unwrap();
        assert_eq!(
            store.get(SecretKey::TwitchStreamKey).unwrap().as_deref(),
            Some("live_test_secret")
        );
        store.delete(SecretKey::TwitchStreamKey).unwrap();
        assert_eq!(store.get(SecretKey::TwitchStreamKey).unwrap(), None);
    }

    #[test]
    #[ignore = "requires an accessible, unlocked operating-system keyring"]
    fn system_store_has_a_backend_on_supported_targets() {
        let store = SystemSecretStore::new("org.liucast.LiuCast.test");
        let key = SecretKey::TwitchStreamKey;
        let _ = store.delete(key);
        store.set(key, "secret").unwrap();
        assert_eq!(store.get(key).unwrap().as_deref(), Some("secret"));
        store.delete(key).unwrap();
    }
}
