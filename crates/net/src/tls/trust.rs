#[cfg(target_os = "linux")]
use std::io::Read;

#[cfg(target_os = "linux")]
const MAX_BUNDLE_SIZE: usize = 16 * 1024 * 1024;
#[cfg(target_os = "linux")]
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

#[cfg(not(target_os = "linux"))]
pub(crate) fn load_system_roots() -> Result<Vec<Vec<u8>>, String> {
    // Windows system trust roots are not implemented. There is deliberately
    // no bundled-root or verification-disabled fallback.
    Err("system TLS roots are currently implemented only for Linux".into())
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
