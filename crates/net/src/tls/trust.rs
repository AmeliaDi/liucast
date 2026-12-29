#[cfg(target_os = "linux")]
use std::io::Read;
#[cfg(any(target_os = "linux", target_os = "windows"))]
const MAX_BUNDLE_SIZE: usize = 16 * 1024 * 1024;
#[cfg(any(target_os = "linux", target_os = "windows"))]
const MAX_ROOTS: usize = 1024;

#[cfg(target_os = "linux")]
pub(crate) fn load_system_roots() -> Result<Vec<Vec<u8>>, String> {
    // Deliberately do not honor SSL_CERT_FILE or similar environment overrides:
    // production verification must not turn an environment variable into an
    // implicit trust-root injection mechanism.
    const PATHS: &[&str] = &[
        "/etc/ssl/certs/ca-certificates.crt",
        "/etc/pki/tls/certs/ca-bundle.crt",
        "/etc/ssl/ca-bundle.pem",
        "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",
        "/etc/ssl/cert.pem",
    ];
    let mut roots = Vec::new();
    let mut found_bundle = false;
    for path in PATHS {
        let Ok(file) = std::fs::File::open(path) else {
            continue;
        };
        found_bundle = true;
        let mut bytes = Vec::new();
        file.take((MAX_BUNDLE_SIZE + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|error| format!("failed to read system trust bundle {path}: {error}"))?;
        if bytes.len() > MAX_BUNDLE_SIZE {
            return Err(format!("system trust bundle {path} exceeds 16 MiB"));
        }
        for root in parse_pem_certificates(&bytes)? {
            if !roots.contains(&root) {
                roots.push(root);
                if roots.len() > MAX_ROOTS {
                    return Err("system trust bundle contains too many roots".into());
                }
            }
        }
    }
    if !found_bundle {
        return Err("no Linux system trust bundle was found".into());
    }
    if roots.is_empty() {
        return Err("Linux system trust bundles contained no X.509 certificates".into());
    }
    Ok(roots)
}

#[cfg(target_os = "windows")]
pub(crate) fn load_system_roots() -> Result<Vec<Vec<u8>>, String> {
    // Read the Windows ROOT certificate store through Crypt32. Like the Linux
    // path, this never consults SSL_CERT_FILE-style overrides and never falls
    // back to an empty or verification-disabled trust list.
    windows_roots::load()
}

#[cfg(target_os = "windows")]
mod windows_roots {
    use std::ffi::c_void;
    use std::ptr;

    use super::{MAX_BUNDLE_SIZE, MAX_ROOTS};

    const CERT_STORE_PROV_SYSTEM_W: *const u8 = 10 as *const u8;
    const X509_ASN_ENCODING: u32 = 0x0000_0001;
    const PKCS_7_ASN_ENCODING: u32 = 0x0001_0000;
    const CERT_SYSTEM_STORE_CURRENT_USER: u32 = 1 << 16;
    const CERT_SYSTEM_STORE_LOCAL_MACHINE: u32 = 2 << 16;
    const CERT_STORE_READONLY_FLAG: u32 = 0x0000_8000;
    const CERT_STORE_OPEN_EXISTING_FLAG: u32 = 0x0000_4000;
    const MAX_CERTIFICATE_SIZE: usize = 65_536;

    #[repr(C)]
    struct CertContext {
        dw_cert_encoding_type: u32,
        pb_cert_encoded: *mut u8,
        cb_cert_encoded: u32,
        p_cert_info: *mut c_void,
        h_cert_store: *mut c_void,
    }

    #[link(name = "crypt32")]
    unsafe extern "system" {
        fn CertOpenStore(
            store_provider: *const u8,
            dw_encoding_type: u32,
            h_crypt_prov: *mut c_void,
            dw_flags: u32,
            pv_para: *const u16,
        ) -> *mut c_void;
        fn CertEnumCertificatesInStore(
            h_cert_store: *mut c_void,
            p_prev_cert_context: *const CertContext,
        ) -> *const CertContext;
        fn CertFreeCertificateContext(p_cert_context: *const CertContext) -> i32;
        fn CertCloseStore(h_cert_store: *mut c_void, dw_flags: u32) -> i32;
    }

    struct StoreHandle(*mut c_void);

    impl Drop for StoreHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: this handle was returned by a successful CertOpenStore
                // and is owned exclusively by this wrapper.
                unsafe {
                    let _ = CertCloseStore(self.0, 0);
                }
            }
        }
    }

    const ROOT_NAME: [u16; 5] = [b'R' as u16, b'O' as u16, b'O' as u16, b'T' as u16, 0];

    fn open_store(location: u32) -> Option<StoreHandle> {
        // SAFETY: the provider constant and NUL-terminated "ROOT" UTF-16 string
        // are static; the returned handle is checked for null before use.
        let handle = unsafe {
            CertOpenStore(
                CERT_STORE_PROV_SYSTEM_W,
                X509_ASN_ENCODING | PKCS_7_ASN_ENCODING,
                ptr::null_mut(),
                location | CERT_STORE_READONLY_FLAG | CERT_STORE_OPEN_EXISTING_FLAG,
                ROOT_NAME.as_ptr(),
            )
        };
        if handle.is_null() {
            None
        } else {
            Some(StoreHandle(handle))
        }
    }

    fn collect(store: &StoreHandle, roots: &mut Vec<Vec<u8>>) -> Result<(), String> {
        let mut current: *const CertContext = ptr::null();
        loop {
            // SAFETY: the store handle is live. Enum frees the previous context
            // itself, so `current` is never freed by the caller while looping.
            let next = unsafe { CertEnumCertificatesInStore(store.0, current) };
            if next.is_null() {
                return Ok(());
            }
            current = next;
            // SAFETY: the API returned a non-null, valid CertContext.
            let context = unsafe { &*next };
            let len = context.cb_cert_encoded as usize;
            if context.pb_cert_encoded.is_null()
                || len == 0
                || len > MAX_CERTIFICATE_SIZE
                || len > MAX_BUNDLE_SIZE
            {
                // Skip malformed entries rather than trusting a truncated copy.
                continue;
            }
            // SAFETY: the ASN.1 DER bytes are owned by the certificate context
            // and valid for its lifetime.
            let der = unsafe { std::slice::from_raw_parts(context.pb_cert_encoded, len) };
            if roots.iter().any(|existing| existing.as_slice() == der) {
                continue;
            }
            roots.push(der.to_vec());
            if roots.len() > MAX_ROOTS {
                // SAFETY: the enumeration returned this context; free it on early exit.
                unsafe {
                    let _ = CertFreeCertificateContext(next);
                }
                return Err("Windows ROOT store contains too many roots".into());
            }
        }
    }

    pub(super) fn load() -> Result<Vec<Vec<u8>>, String> {
        let mut roots = Vec::new();
        let mut opened = false;
        for location in [
            CERT_SYSTEM_STORE_LOCAL_MACHINE,
            CERT_SYSTEM_STORE_CURRENT_USER,
        ] {
            if let Some(store) = open_store(location) {
                opened = true;
                collect(&store, &mut roots)?;
            }
        }
        if !opened {
            return Err("no Windows ROOT certificate store could be opened".into());
        }
        if roots.is_empty() {
            return Err("Windows ROOT store contained no X.509 certificates".into());
        }
        Ok(roots)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub(crate) fn load_system_roots() -> Result<Vec<Vec<u8>>, String> {
    // Other platforms have no system trust-root loader. There is deliberately
    // no bundled-root or verification-disabled fallback.
    Err("system TLS roots are implemented only for Linux and Windows".into())
}

#[cfg(target_os = "linux")]
fn parse_pem_certificates(data: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    let text = std::str::from_utf8(data).map_err(|_| "trust bundle is not UTF-8".to_string())?;
    let mut certificates = Vec::new();
    for section in text.split("-----BEGIN CERTIFICATE-----").skip(1) {
        let end = section
            .find("-----END CERTIFICATE-----")
            .ok_or_else(|| "unterminated PEM certificate".to_string())?;
        let encoded: String = section[..end]
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect();
        if encoded.len() > 88_000 {
            return Err("PEM certificate exceeds the size limit".into());
        }
        let der = decode_base64(&encoded)?;
        if der.len() > 65_536 {
            return Err("DER certificate exceeds 64 KiB".into());
        }
        certificates.push(der);
    }
    Ok(certificates)
}

#[cfg(target_os = "linux")]
fn decode_base64(text: &str) -> Result<Vec<u8>, String> {
    if text.is_empty() || !text.len().is_multiple_of(4) || !text.is_ascii() {
        return Err("invalid PEM base64 length".into());
    }
    let bytes = text.as_bytes();
    let padding = if bytes.ends_with(b"==") {
        2
    } else if bytes.ends_with(b"=") {
        1
    } else {
        0
    };
    let mut output = Vec::with_capacity(text.len() / 4 * 3 - padding);
    for (index, chunk) in bytes.as_chunks::<4>().0.iter().enumerate() {
        let last = index + 1 == bytes.len() / 4;
        let mut values = [0_u8; 4];
        for position in 0..4 {
            let byte = chunk[position];
            values[position] = match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' if last && position >= 4 - padding => 0,
                _ => return Err("invalid PEM base64 character or padding".into()),
            };
        }
        output.push(values[0] << 2 | values[1] >> 4);
        if padding < 2 {
            output.push(values[1] << 4 | values[2] >> 2);
        }
        if padding == 0 {
            output.push(values[2] << 6 | values[3]);
        }
        if last
            && ((padding == 1 && values[2] & 0x03 != 0) || (padding == 2 && values[1] & 0x0f != 0))
        {
            return Err("non-canonical PEM base64 trailing bits".into());
        }
    }
    Ok(output)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn pem_decoder_is_strict() {
        assert_eq!(decode_base64("YWJj").unwrap(), b"abc");
        assert_eq!(decode_base64("YWI=").unwrap(), b"ab");
        assert_eq!(decode_base64("YQ==").unwrap(), b"a");
        assert!(decode_base64("YQ=").is_err());
        assert!(decode_base64("YQ=A").is_err());
        assert!(decode_base64("YR==").is_err());
        assert!(decode_base64("").is_err());
    }

    #[test]
    fn system_roots_are_available_for_linux_validation_tests() {
        let roots = load_system_roots().unwrap();
        assert!(!roots.is_empty());
        assert!(roots
            .iter()
            .all(|root| !root.is_empty() && root.len() <= 65_536));
    }
}

#[cfg(all(test, target_os = "windows"))]
mod windows_tests {
    use super::*;

    #[test]
    fn system_roots_are_available_for_windows_validation_tests() {
        let roots = load_system_roots().unwrap();
        assert!(!roots.is_empty());
        assert!(roots
            .iter()
            .all(|root| !root.is_empty() && root.len() <= 65_536));
        let first = &roots[0];
        let duplicates = roots.iter().filter(|root| *root == first).count();
        assert_eq!(duplicates, 1);
    }
}
